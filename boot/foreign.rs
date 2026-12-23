//! Programs made for other systems, run as they are.
//!
//! Each gets its own page tables. Many Linux programs insist on addresses below
//! 1 GiB, where the kernel sees physical memory. So the kernel changes to its
//! own tables as soon as a call, a fault or an interrupt leads out of such a
//! program, and reaches its memory page by page. Memory appears when it is first
//! used. loader.rs reads the file formats. linux.rs and win32.rs answer calls.
use crate::{
    frames::{self, Frame, Run},
    path::Path,
    process,
};
use core::{
    arch::asm,
    ptr::{addr_of_mut, copy_nonoverlapping},
};

pub const PAGE: usize = 4096;
/// Rights to memory. The numbers are those of Linux and macOS.
pub const READ: usize = 1;
pub const WRITE: usize = 2;
pub const EXECUTE: usize = 4;

/// Entries of the program itself. Others lead to the kernel's own tables.
const OWNED: u64 = 1 << 9;
const NX: u64 = 1 << 63;
const WHERE: u64 = 0x000f_ffff_ffff_f000;
/// A program may use memory between these addresses, and from HIGH to END.
pub const LOWEST: usize = 0x10000;
const LOW: usize = 1 << 30;
const HIGH: usize = 1 << 32;
pub const END: usize = 0x7fff_ffff_f000;
/// First place for memory that a program asks for without an address.
const MAPPINGS: usize = 1 << 40;
/// Frames that the rest of the system keeps.
const SPARE: usize = 4096;
const AREAS: usize = 192;
pub const HANDLES: usize = 16;

#[derive(Clone, Copy)]
struct Area {
    start: usize,
    end: usize,
    rights: usize,
}

#[derive(Clone, Copy, PartialEq)]
#[repr(u8)]
pub enum System {
    Linux,
    Mac,
    Windows,
}

/// Everything about one program except its pages. Zero is a valid start.
pub struct State {
    root: usize,
    pub system: System,
    areas: [Area; AREAS],
    count: usize,
    next: usize,
    /// First byte after the program, where its heap begins, and the heap's end.
    pub heap: (usize, usize),
    /// Bases of the two segment registers that point to thread data.
    pub bases: (usize, usize),
    /// Waits for keys, or until this tick.
    pub reading: bool,
    pub wake: u64,
    pub files: [crate::handles::Open; HANDLES],
    pub folder: Path,
    pub program: Path,
    /// Line being typed. It is ready to be read once it is complete.
    pub line: [u8; 512],
    pub typed: usize,
    pub taken: usize,
    pub complete: bool,
    /// Inside a terminal control sequence that is not shown.
    pub escape: u8,
    /// First call that is not supported, and the last Windows error.
    pub missing: usize,
    pub error: usize,
    /// Reusable Windows heap blocks by size.
    pub freed: [usize; 48],
    pub image: usize,
    pub slots: [usize; 64],
}

pub enum Outcome {
    Done(usize),
    /// Repeat the call once the program wakes.
    Again,
    Exit(usize),
}

pub struct Program {
    root: Frame,
    state: Run,
    pub entry: usize,
    pub stack: usize,
}

/// Where the firmware put the kernel. Programs cannot live there.
fn kernel_image() -> (usize, usize) {
    let base: usize;
    unsafe {
        asm!("lea {}, [rip + __ImageBase]", out(reg) base, options(nostack));
        let header = base.wrapping_add((*(base.wrapping_add(60) as *const u32)) as usize);
        (base, base.wrapping_add(*(header.wrapping_add(80) as *const u32) as usize))
    }
}

/// May a program use this page? Below 1 GiB the kernel's own image is taboo.
fn usable(address: usize) -> bool {
    let region = address & !0x1f_ffff;
    let (first, last) = kernel_image();
    (HIGH..END).contains(&address)
        || (LOWEST..LOW).contains(&address) && (region >= last || region.wrapping_add(0x20_0000) <= first)
}

fn flags(rights: usize) -> u64 {
    OWNED
        | if rights & READ != 0 { 5 } else { 0 }
        | if rights & WRITE != 0 { 2 } else { 0 }
        | if rights & EXECUTE != 0 { 0 } else { NX }
}

impl Program {
    pub unsafe fn new(system: System) -> Option<Self> {
        let mut program = Self { root: Frame::take()?, state: Run::take(core::mem::size_of::<State>())?, entry: 0, stack: 0 };
        let root = program.root.address();
        let state = program.state();
        (state.root, state.system, state.next) = (root, system, MAPPINGS);
        // The first GiB needs its own directory. The next three are shared.
        let shared = process::supervisor();
        let pointers = frame()?;
        *(root as *mut u64) = pointers as u64 | OWNED | 7;
        copy_nonoverlapping(shared.add(1), (pointers as *mut u64).add(1), 3);
        let low = frame()?;
        *(pointers as *mut u64) = low as u64 | OWNED | 7;
        copy_nonoverlapping((*shared & WHERE) as *const u64, low as *mut u64, 512);
        Some(program)
    }

    pub fn root(&self) -> usize {
        self.root.address()
    }

    pub fn state(&mut self) -> &mut State {
        // The buffer is large enough, belongs to this program and started as
        // zeros, which are valid for every field.
        unsafe { &mut *self.state.bytes().as_mut_ptr().cast() }
    }
}

impl Drop for Program {
    fn drop(&mut self) {
        unsafe { release(self.root.address(), 3) }
    }
}

/// Return every table and page below a table.
unsafe fn release(table: usize, level: usize) {
    for index in 0..512 {
        let entry = *(table as *const u64).add(index);
        if entry & OWNED != 0 {
            let below = (entry & WHERE) as usize;
            if level != 0 {
                release(below, level.wrapping_sub(1));
            }
            frames::release(below);
        }
    }
}

unsafe fn frame() -> Option<usize> {
    if frames::free() <= SPARE { None } else { frames::take_raw() }
}

impl State {
    // --- Pages -----------------------------------------------------------

    /// Table entry of a page. The error is the size of the gap around it.
    unsafe fn entry(&self, address: usize, create: bool) -> Result<*mut u64, usize> {
        let mut table = self.root;
        for shift in [39u32, 30, 21] {
            let slot = (table as *mut u64).add(address >> shift & 511);
            if *slot & OWNED == 0 {
                let fresh = if create && usable(address) { frame() } else { None };
                *slot = fresh.ok_or(1usize << shift)? as u64 | OWNED | 7;
            }
            table = (*slot & WHERE) as usize;
        }
        Ok((table as *mut u64).add(address >> 12 & 511))
    }

    /// Where the kernel finds a byte of the program, if it has these rights.
    pub unsafe fn page(&mut self, address: usize, need: usize) -> Option<usize> {
        let area = self.areas.get(self.before(address.wrapping_add(1)).checked_sub(1)?)?;
        if address >= area.end || area.rights & need != need {
            return None;
        }
        let entry = self.entry(address, true).ok()?;
        if *entry & OWNED == 0 {
            *entry = frame()? as u64 | flags(area.rights);
        }
        Some((*entry & WHERE) as usize | address & (PAGE - 1))
    }

    /// Supply the page that the program just missed.
    pub unsafe fn fault(&mut self, address: usize, error: usize) -> Option<()> {
        let need = if error & 16 != 0 { EXECUTE } else if error & 2 != 0 { WRITE } else { READ };
        self.page(address, need).map(|_| ())
    }

    unsafe fn sweep(&mut self, start: usize, end: usize, mut visit: impl FnMut(&mut u64)) {
        let mut at = start;
        while at < end {
            match self.entry(at, false) {
                Ok(entry) => {
                    if *entry & OWNED != 0 {
                        visit(&mut *entry);
                    }
                    at = at.wrapping_add(PAGE);
                }
                Err(gap) => at = (at | gap.wrapping_sub(1)).wrapping_add(1),
            }
        }
    }

    // --- Areas, sorted by address ----------------------------------------

    /// Number of areas that start before an address.
    fn before(&self, address: usize) -> usize {
        self.areas.get(..self.count).unwrap_or_default().partition_point(|area| area.start < address)
    }

    fn insert(&mut self, at: usize, area: Area) -> Option<()> {
        if self.count >= AREAS {
            return None;
        }
        for index in (at..self.count).rev() {
            let moved = *self.areas.get(index)?;
            *self.areas.get_mut(index.wrapping_add(1))? = moved;
        }
        self.count = self.count.wrapping_add(1);
        *self.areas.get_mut(at)? = area;
        Some(())
    }

    /// Give whole pages to the program. They read as zeros.
    pub fn add(&mut self, start: usize, end: usize, rights: usize) -> Option<()> {
        let valid = start < end && (start | end) % PAGE == 0
            && (start >= HIGH && end <= END || start >= LOWEST && end <= LOW);
        let at = self.before(end);
        let last = at.checked_sub(1).and_then(|i| self.areas.get_mut(i));
        if !valid || rights & (WRITE | EXECUTE) == WRITE | EXECUTE || last.as_ref().is_some_and(|area| area.end > start) {
            return None;
        }
        if let Some(area) = last.filter(|area| area.end == start && area.rights == rights) {
            area.end = end;
            return Some(());
        }
        self.insert(at, Area { start, end, rights })
    }

    /// Split the area around an address, so that one begins there.
    fn cut(&mut self, address: usize) -> Option<()> {
        let at = self.before(address);
        let Some(area) = at.checked_sub(1).and_then(|i| self.areas.get_mut(i)).filter(|a| a.end > address) else { return Some(()) };
        let rest = Area { start: address, ..*area };
        area.end = address;
        if self.insert(at, rest).is_none() {
            if let Some(area) = at.checked_sub(1).and_then(|i| self.areas.get_mut(i)) {
                area.end = rest.end;
            }
            return None;
        }
        Some(())
    }

    pub unsafe fn remove(&mut self, start: usize, end: usize) -> Option<()> {
        self.cut(start)?;
        self.cut(end)?;
        let (first, last) = (self.before(start), self.before(end));
        for index in last..self.count {
            let moved = *self.areas.get(index)?;
            *self.areas.get_mut(index.wrapping_sub(last).wrapping_add(first))? = moved;
        }
        self.count = self.count.wrapping_sub(last.wrapping_sub(first));
        self.clear(start, end);
        Some(())
    }

    /// Drop the contents of a range. It reads as zeros again.
    pub unsafe fn clear(&mut self, start: usize, end: usize) {
        self.sweep(start, end, |entry| {
            frames::release((*entry & WHERE) as usize);
            *entry = 0;
        });
    }

    pub unsafe fn protect(&mut self, start: usize, end: usize, rights: usize) -> Option<()> {
        if rights & (WRITE | EXECUTE) == WRITE | EXECUTE {
            return None;
        }
        self.cut(start)?;
        self.cut(end)?;
        let range = self.before(start)..self.before(end);
        for area in self.areas.get_mut(range)? {
            area.rights = rights;
        }
        self.sweep(start, end, |entry| *entry = *entry & WHERE | flags(rights));
        Some(())
    }

    /// Unused addresses for this many bytes, with a gap behind them.
    pub fn place(&mut self, bytes: usize) -> usize {
        let start = self.next;
        self.next = start.wrapping_add(bytes).wrapping_add(0x1_ffff) & !0xffff;
        start
    }

    // --- Copies ----------------------------------------------------------

    /// Visit the kernel's view of a range piece by piece.
    unsafe fn pieces(&mut self, at: usize, size: usize, need: usize, mut visit: impl FnMut(*mut u8, usize, usize) -> Option<()>) -> Option<()> {
        let mut done = 0usize;
        while done < size {
            let address = at.checked_add(done)?;
            let part = PAGE.wrapping_sub(address % PAGE).min(size.wrapping_sub(done));
            visit(self.page(address, need)? as *mut u8, done, part)?;
            done = done.wrapping_add(part);
        }
        Some(())
    }

    pub unsafe fn read(&mut self, from: usize, out: &mut [u8]) -> Option<()> {
        let target = out.as_mut_ptr();
        self.pieces(from, out.len(), READ, |page, done, part| {
            copy_nonoverlapping(page, target.add(done), part);
            Some(())
        })
    }

    pub unsafe fn write(&mut self, to: usize, data: &[u8]) -> Option<()> {
        self.store(to, data, WRITE)
    }

    /// The loader also fills pages that the program may only read.
    pub unsafe fn store(&mut self, to: usize, data: &[u8], need: usize) -> Option<()> {
        let source = data.as_ptr();
        self.pieces(to, data.len(), need, |page, done, part| {
            copy_nonoverlapping(source.add(done), page, part);
            Some(())
        })
    }

    /// Let a reader fill memory of the program directly.
    pub unsafe fn fill(&mut self, to: usize, size: usize, need: usize, mut reader: impl FnMut(usize, &mut [u8]) -> Option<()>) -> Option<()> {
        self.pieces(to, size, need, |page, done, part| reader(done, core::slice::from_raw_parts_mut(page, part)))
    }

    pub unsafe fn word(&mut self, at: usize) -> Option<usize> {
        let mut bytes = [0; 8];
        self.read(at, &mut bytes)?;
        Some(usize::from_le_bytes(bytes))
    }

    /// Text up to a zero.
    pub unsafe fn text<'a>(&mut self, at: usize, out: &'a mut [u8; 512]) -> Option<&'a [u8]> {
        for (index, slot) in out.iter_mut().enumerate() {
            let mut byte = [0; 1];
            self.read(at.wrapping_add(index), &mut byte)?;
            *slot = byte[0];
            if byte[0] == 0 {
                return out.get(..index);
            }
        }
        None
    }
}

/// Bytes of an address or number at a place in a table.
pub fn number(data: &[u8], at: usize, size: usize) -> usize {
    let bytes = data.get(at..).unwrap_or_default();
    let mut value = 0;
    for (index, &byte) in bytes.iter().take(size.min(8)).enumerate() {
        value |= usize::from(byte) << (index * 8);
    }
    value
}

/// Answer one call. The registers are r15 to r8, rbp, rdi, rsi, rcx, rbx, rax
/// and rdx, in the order in which the scheduler saves them.
pub unsafe fn answer(state: &mut State, registers: &mut [usize; 15], stack: usize, status: &mut usize) -> Outcome {
    let [.., r10, r9, r8, _, rdi, rsi, _, _, rax, rdx] = *registers;
    let outcome = match state.system {
        System::Windows => crate::win32::call(state, rax, [r10, rdx, r8, r9], stack),
        System::Linux => crate::linux::call(state, rax, [rdi, rsi, rdx, r10, r8, r9]),
        System::Mac => match crate::linux::mac(state, rax, [rdi, rsi, rdx, r10, r8, r9]) {
            // A set carry flag marks an error there.
            Outcome::Done(value) => {
                let failed = value > usize::MAX - 4096;
                *status = *status & !1 | failed as usize;
                Outcome::Done(if failed { value.wrapping_neg() } else { value })
            }
            other => other,
        },
    };
    if let Outcome::Done(value) = outcome {
        registers[13] = value;
    }
    outcome
}

core::arch::global_asm!(r#"
.text
ms5_syscall:
    # The processor saved only RIP and the flags. Build the frame of a trap on
    # the stack for calls and let the scheduler sort out who is asking.
    mov [rip + {user}], rsp
    lea rsp, [rip + {stack} + 0x11000]
    push 0x2b
    push qword ptr [rip + {user}]
    push r11
    push 0x33
    push rcx
    push rdx
    xor edx, edx
    bts rdx, 62
    jmp ms5_save
"#, user = sym USER_STACK, stack = sym crate::task::CALL_STACK);
static mut USER_STACK: usize = 0;
extern "win64" {
    fn ms5_syscall();
}

/// Turn on the fast call instruction that Linux and macOS programs use.
pub unsafe fn enable() {
    let entry = ms5_syscall as *const () as usize;
    for (register, value) in [(0xc000_0081u32, 8usize << 32), (0xc000_0082, entry), (0xc000_0084, 0x4_7700)] {
        asm!("wrmsr", in("ecx") register, in("eax") value as u32, in("edx") (value >> 32) as u32, options(nostack));
    }
    asm!("mov ecx, 0xc0000080", "rdmsr", "or eax, 1", "wrmsr", out("eax") _, out("ecx") _, out("edx") _, options(nostack));
    let _ = addr_of_mut!(USER_STACK);
}

//! Programs made for other systems, run as they are.
//!
//! Each gets its own page tables. Many Linux programs insist on addresses below
//! 1 GiB, where the kernel sees physical memory. So the kernel changes to its
//! own tables as soon as a call, a fault or an interrupt leads out of such a
//! program, and reaches its memory page by page. Memory appears when it is first
//! used. loader.rs reads the file formats. linux.rs and win32.rs answer calls.
use crate::{
    frames::{self, Run},
    path::Path,
    process,
    signal::Handler,
};
use core::{
    arch::asm,
    ops::{Deref, DerefMut},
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
const AREAS: usize = 2048;
pub const HANDLES: usize = 64;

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

/// What the threads of a program share. Their memory is described by areas, and
/// its pages by tables. Zero is a valid start for every field but the first.
pub struct State {
    /// The memory that holds this. The last thread returns it.
    own: Option<Run>,
    threads: usize,
    root: usize,
    pub system: System,
    /// Number of the program, and of the one that started it.
    pub group: usize,
    pub parent: usize,
    areas: [Area; AREAS],
    count: usize,
    next: usize,
    /// Pages in use.
    pub pages: usize,
    /// First byte after the program, where its heap begins, and the heap's end.
    pub heap: (usize, usize),
    /// Handles lead to entries of the table in handles.rs, counted from one.
    pub files: [u8; HANDLES],
    /// Handles that end when another program takes the place of this one.
    pub closing: u64,
    pub folder: Path,
    pub program: Path,
    pub handlers: [Handler; 64],
    /// Signals that any thread may take.
    pub signals: u64,
    /// First call that is not supported, and the last Windows error.
    pub missing: usize,
    pub error: usize,
    /// Reusable Windows heap blocks by size.
    pub freed: [usize; 48],
    pub image: usize,
    pub slots: [usize; 64],
    /// Clocks that send a signal when their time has come.
    pub timers: [Timer; TIMERS],
    /// Signals that such a clock sent and nobody took yet.
    pub timed: u64,
    /// Tick of the system at which the program started.
    pub born: u64,
    /// Where its arguments stand in its own memory, and how many bytes they are.
    pub said: (usize, usize),
    /// The programs that Ctrl+C and Ctrl+Z reach together have one number
    /// here. Shells of Linux give each of their commands one.
    pub job: usize,
    /// The programs of one login. Nothing here depends on it.
    pub session: usize,
    /// The signal that halted the program, or zero while it runs.
    pub halted: u8,
    /// What its parent has not heard yet: one that it halted, two that it goes on.
    pub news: u8,
    /// The number under which the shell of the system keeps a command
    /// aside. The programs of the command in front have zero.
    pub aside: u8,
}

/// A clock of a program. It counts in ticks of the system.
#[derive(Clone, Copy)]
pub struct Timer {
    pub used: bool,
    /// Nobody is told. The program only asks how much time is left.
    pub silent: bool,
    pub signal: u8,
    /// The thread to tell, or zero for any thread of the program.
    pub thread: usize,
    /// What the program wants to get with the signal.
    pub value: usize,
    /// Tick of the next signal, or zero while the clock rests.
    pub due: u64,
    /// Ticks between signals, or zero for a single one.
    pub every: u64,
    /// The clock that the program named: the time of day, or time that only runs on.
    pub clock: usize,
}
/// The first one is the alarm clock that every program has.
pub const TIMERS: usize = 9;
pub const NO_TIMER: Timer = Timer { used: false, silent: false, signal: 0, thread: 0, value: 0, due: 0, every: 0, clock: 0 };

/// What a thread sleeps for. A signal or the tick in `wake` ends every wait.
#[derive(Clone, Copy, PartialEq)]
pub enum Wait {
    Nothing,
    Time,
    Keys,
    /// Contents of a pipe, or room in it.
    Take(u8),
    Give(u8),
    /// News of this child, or of any if the number is zero, or of any in a
    /// job. The last number says whether halting and going on count as news.
    Child(usize, usize, u8),
    /// Another thread wakes those that wait at an address.
    Word(usize),
    /// A pipe or counter has changed since this number, or a key if wanted.
    Change(u32, bool),
}

pub enum Outcome {
    Done(usize),
    /// Repeat the call once the thread wakes.
    Again(Wait),
    /// Run a new thread or program next to this one. Its call returns zero.
    New(Program),
    /// Another program takes the place of this one.
    Replace(Program),
    /// The thread, or the whole program, has ended.
    Exit(usize),
    End(usize),
    /// A signal handler is done. Its frame holds the registers.
    Back,
}

/// One thread of a program.
pub struct Program {
    state: *mut State,
    pub id: usize,
    /// First instruction and stack. Zero means the ones of the maker.
    pub entry: usize,
    pub stack: usize,
    /// Bases of the two segment registers that point to thread data.
    pub bases: (usize, usize),
    pub wait: Wait,
    pub wake: u64,
    /// Another thread ended the wait.
    pub woken: bool,
    /// The processor will repeat a call that had to wait.
    pub repeating: bool,
    /// Place that becomes zero when the thread ends.
    pub clear: usize,
    /// Signals that have to wait, and those that only this thread may take.
    pub mask: u64,
    pub pending: u64,
    /// Mask to return to after the next signal handler.
    pub before: Option<u64>,
    /// Start and size of a stack for signal handlers.
    pub spare: (usize, usize),
    /// Signals that the thread sleeps for without a handler.
    pub awaited: u64,
    /// Cycles of the processor that the thread had so far.
    pub spent: u64,
}

impl Deref for Program {
    type Target = State;
    fn deref(&self) -> &State {
        // It exists as long as one thread does. Kernel calls do not overlap.
        unsafe { &*self.state }
    }
}

impl DerefMut for Program {
    fn deref_mut(&mut self) -> &mut State {
        unsafe { &mut *self.state }
    }
}

/// Number of the shell, and of the first program that it starts.
pub const SHELL: usize = 1;
const FIRST: usize = 100;
static mut NUMBER: usize = FIRST;

/// The next free number for a program or thread. The shell starts from the first.
pub unsafe fn number_next(restart: bool) -> usize {
    if restart {
        NUMBER = FIRST;
    }
    let number = NUMBER;
    NUMBER = number.wrapping_add(1);
    number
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
        let mut own = Run::take(core::mem::size_of::<State>())?;
        let state: *mut State = own.bytes().as_mut_ptr().cast();
        let root = frame()?;
        // The buffer is large enough and started as zeros.
        addr_of_mut!((*state).own).write(Some(own));
        let mut program = Self::thread_of(state);
        (program.root, program.system, program.next, program.born) = (root, system, MAPPINGS, crate::task::ticks());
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

    unsafe fn thread_of(state: *mut State) -> Self {
        (*state).threads = (*state).threads.wrapping_add(1);
        Self {
            state, id: 0, entry: 0, stack: 0, bases: (0, 0), wait: Wait::Nothing, wake: 0, woken: false, repeating: false,
            clear: 0, mask: 0, pending: 0, before: None, spare: (0, 0), awaited: 0, spent: 0,
        }
    }

    /// Another thread of the same program.
    pub unsafe fn thread(&self) -> Self {
        let mut new = Self::thread_of(self.state);
        (new.id, new.bases, new.mask) = (number_next(false), self.bases, self.mask);
        new
    }

    /// A second program with the same contents and open files.
    pub unsafe fn copy(&self) -> Option<Self> {
        let mut new = Self::new(self.system)?;
        copy(self.root, new.root, 3)?;
        let (own, root) = (addr_of_mut!((*new.state).own).read(), new.root);
        copy_nonoverlapping(self.state, new.state, 1);
        addr_of_mut!((*new.state).own).write(own);
        (new.id, new.bases, new.mask, new.spare) = (number_next(false), self.bases, self.mask, self.spare);
        (new.root, new.threads, new.signals, new.group, new.parent) = (root, 1, 0, new.id, self.group);
        // The clocks of a program stay with it, and its life begins now.
        (new.timers, new.timed, new.born) = ([NO_TIMER; TIMERS], 0, crate::task::ticks());
        (new.halted, new.news) = (0, 0);
        new.share();
        Some(new)
    }

    pub fn root(&self) -> usize {
        self.root
    }

    pub fn alone(&self) -> bool {
        self.threads <= 1
    }
}

impl Drop for Program {
    fn drop(&mut self) {
        self.threads = self.threads.wrapping_sub(1);
        if self.threads != 0 {
            return;
        }
        unsafe {
            self.close_all();
            release(self.root, 3);
            frames::release(self.root);
            // The state lies in the memory that ends here.
            drop(addr_of_mut!((*self.state).own).read());
        }
    }
}

/// Copy every page that belongs to a program, and the tables above them.
unsafe fn copy(from: usize, to: usize, level: usize) -> Option<()> {
    for index in 0..512 {
        let entry = *(from as *const u64).add(index);
        if entry & OWNED == 0 {
            continue;
        }
        let slot = (to as *mut u64).add(index);
        if *slot & OWNED == 0 {
            *slot = frame()? as u64 | entry & !WHERE;
        }
        let (old, new) = ((entry & WHERE) as usize, (*slot & WHERE) as usize);
        if level == 0 {
            copy_nonoverlapping(old as *const u8, new as *mut u8, PAGE);
        } else {
            copy(old, new, level.wrapping_sub(1))?;
        }
    }
    Some(())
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
        let area = self.area(address)?;
        if area.rights & need != need {
            return None;
        }
        let entry = self.entry(address, true).ok()?;
        if *entry & OWNED == 0 {
            *entry = frame()? as u64 | flags(area.rights);
            self.pages = self.pages.wrapping_add(1);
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

    fn area(&self, address: usize) -> Option<Area> {
        self.areas.get(self.before(address.wrapping_add(1)).checked_sub(1)?).filter(|area| address < area.end).copied()
    }

    /// Rights to the memory at an address, if there is any.
    pub fn rights(&self, address: usize) -> Option<usize> {
        self.area(address).map(|area| area.rights)
    }

    /// Visit all memory: start, end and rights.
    pub fn memory(&self, visit: &mut dyn FnMut(usize, usize, usize)) {
        for area in self.areas.iter().take(self.count) {
            visit(area.start, area.end, area.rights);
        }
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

    /// The processor remembers where pages are. After a page left or lost a
    /// right, it has to look again. Otherwise the program could go on using a
    /// page that it gave back, and that someone else may own by then.
    unsafe fn forget(&self) {
        let current: usize;
        asm!("mov {}, cr3", out(reg) current, options(nostack, nomem, preserves_flags));
        if current & !(PAGE - 1) == self.root {
            asm!("mov cr3, {}", in(reg) current, options(nostack, preserves_flags));
        }
    }

    /// Drop the contents of a range. It reads as zeros again.
    pub unsafe fn clear(&mut self, start: usize, end: usize) {
        let mut dropped = 0usize;
        self.sweep(start, end, |entry| {
            frames::release((*entry & WHERE) as usize);
            *entry = 0;
            dropped = dropped.wrapping_add(1);
        });
        self.pages = self.pages.wrapping_sub(dropped);
        if dropped != 0 {
            self.forget();
        }
    }

    /// Move the contents of a range to new addresses without copying them.
    pub unsafe fn shift(&mut self, start: usize, end: usize, to: usize) -> Option<()> {
        let mut at = start;
        while at < end {
            match self.entry(at, false) {
                Ok(old) => {
                    if *old & OWNED != 0 {
                        let new = self.entry(to.wrapping_add(at.wrapping_sub(start)), true).ok()?;
                        *new = core::mem::take(&mut *old);
                    }
                    at = at.wrapping_add(PAGE);
                }
                Err(gap) => at = (at | gap.wrapping_sub(1)).wrapping_add(1),
            }
        }
        self.forget();
        Some(())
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
        self.forget();
        Some(())
    }

    /// Unused addresses for this many bytes. They follow the ones before, so
    /// that many small pieces of memory grow into one area.
    pub fn place(&mut self, bytes: usize, unit: usize) -> usize {
        let round = |at: usize| at.wrapping_add(unit.wrapping_sub(1)) & !unit.wrapping_sub(1);
        let mut start = round(self.next);
        // The program may have taken a place of its own choice there.
        while let Some(area) = self.before(start.wrapping_add(bytes)).checked_sub(1).and_then(|i| self.areas.get(i)).filter(|area| area.end > start) {
            start = round(area.end);
        }
        self.next = start.wrapping_add(bytes).wrapping_add(PAGE - 1) & !(PAGE - 1);
        start
    }

    // --- Copies ----------------------------------------------------------

    /// Visit the kernel's view of a range piece by piece.
    pub unsafe fn pieces(&mut self, at: usize, size: usize, need: usize, mut visit: impl FnMut(*mut u8, usize, usize) -> Option<()>) -> Option<()> {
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

    /// Copy text with the zero at its end. Returns the number of bytes.
    pub unsafe fn copy_text(&mut self, at: usize, out: &mut [u8]) -> Option<usize> {
        let mut used = 0usize;
        loop {
            let address = at.checked_add(used)?;
            let page = core::slice::from_raw_parts(self.page(address, READ)? as *const u8, PAGE.wrapping_sub(address % PAGE));
            for &byte in page {
                *out.get_mut(used)? = byte;
                used = used.wrapping_add(1);
                if byte == 0 {
                    return Some(used);
                }
            }
        }
    }

    /// A short text up to a zero.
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
pub unsafe fn answer(program: &mut Program, registers: &mut [usize; 15], stack: usize, status: &mut usize) -> Outcome {
    let [.., r10, r9, r8, _, rdi, rsi, _, _, rax, rdx] = *registers;
    let outcome = match program.system {
        System::Windows => crate::win32::call(program, rax, [r10, rdx, r8, r9], stack),
        System::Linux => crate::linux::call(program, rax, [rdi, rsi, rdx, r10, r8, r9]),
        System::Mac => match crate::linux::mac(program, rax, [rdi, rsi, rdx, r10, r8, r9]) {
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
    program.repeating = matches!(outcome, Outcome::Again(_));
    if !program.repeating {
        (program.wake, program.woken) = (0, false);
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

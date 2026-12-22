//! Bootstrap address space for the 4 GiB VirtualBox profile.
//! Only the boot CPU runs. Unused conventional memory feeds the runtime allocator.
use core::{
    arch::{asm, x86_64::__cpuid},
    ptr::{addr_of_mut, read_unaligned},
};

const PAGE: usize = 4096;
const LIMIT: usize = 1 << 32;
const NX: u64 = 1 << 63;
const RW: u64 = 3;

#[repr(align(4096))]
pub(crate) struct Stack([u8; 17 * PAGE]);
pub(crate) static mut STACK: Stack = Stack([0; 17 * PAGE]);

struct Frames<'a> {
    entries: core::slice::ChunksExact<'a, u8>,
    next: usize,
    end: usize,
}

impl Frames<'_> {
    // UEFI descriptors need not be sorted. Skip runtime, low and high memory.
    unsafe fn next_page(&mut self) -> Option<usize> {
        while self.next >= self.end {
            let entry = self.entries.next()?;
            let p = entry.as_ptr();
            if read_unaligned(p.cast::<u32>()) != 7 {
                continue;
            }
            let start = read_unaligned(p.add(8).cast::<usize>());
            let pages = read_unaligned(p.add(24).cast::<usize>());
            let attr = read_unaligned(p.add(32).cast::<u64>());
            if start >= LIMIT || start % PAGE != 0 || attr & (1 << 63) != 0 {
                continue;
            }
            let Some(end) = pages.checked_mul(PAGE).and_then(|n| start.checked_add(n)) else {
                continue;
            };
            self.next = start.max(0x100000);
            self.end = end.min(LIMIT);
        }
        let frame = self.next;
        self.next = frame.checked_add(PAGE)?;
        Some(frame)
    }

    unsafe fn table(&mut self) -> Option<&'static mut [u64; 512]> {
        let frame = self.next_page()?;
        let table = &mut *(frame as *mut [u64; 512]);
        table.fill(0);
        Some(table)
    }
}

fn link(table: &mut [u64; 512]) -> u64 {
    table.as_mut_ptr() as u64 | RW
}

// The builder checks that LLD emits one executable section at RVA 0x1000.
// Read its virtual length from the loaded PE header before replacing CR3.
unsafe fn text_range() -> Option<core::ops::Range<usize>> {
    let image: usize;
    asm!("lea {}, [rip + __ImageBase]", out(reg) image, options(nostack));
    let base = image as *const u8;
    let pe = read_unaligned(base.add(60).cast::<u32>()) as usize;
    if pe > 3500 {
        return None;
    }
    let optional = read_unaligned(base.add(pe + 20).cast::<u16>()) as usize;
    if optional != 240 {
        return None;
    }
    let section = base.add(pe + 24 + optional);
    let size = read_unaligned(section.add(8).cast::<u32>()) as usize;
    let rva = read_unaligned(section.add(12).cast::<u32>()) as usize;
    if rva != PAGE || size == 0 || size > 0x100000 {
        return None;
    }
    let start = image.checked_add(rva)?;
    let end = start.checked_add(size)?;
    if end > LIMIT {
        return None;
    }
    Some(start..end)
}

pub unsafe fn enter(map: &[u8], stride: usize) -> Option<()> {
    if stride < 40
        || __cpuid(0x80000000).eax < 0x80000001
        || __cpuid(0x80000001).edx & (1 << 20) == 0
    {
        return None;
    }
    let mut frames = Frames {
        entries: map.chunks_exact(stride),
        next: 0,
        end: 0,
    };
    let text = text_range()?;
    let guard = addr_of_mut!(STACK.0) as usize;
    let top = guard.checked_add(17 * PAGE)?;
    if top > LIMIT {
        return None;
    }
    let zero = frames.table()?.as_ptr() as usize;
    let root = frames.table()?;
    let pdpt = frames.table()?;
    root[0] = link(pdpt) | 4;
    let mut address = 0usize;
    for directory in &mut pdpt[..4] {
        let pd = frames.table()?;
        *directory = link(pd);
        for region in pd {
            let pt = frames.table()?;
            *region = link(pt);
            for leaf in pt {
                *leaf = if address == 0 || address == guard {
                    0
                } else if address == zero {
                    address as u64 | 1 | NX
                } else if text.contains(&address) {
                    address as u64 | 1
                } else {
                    address as u64 | RW | NX
                };
                address = address.checked_add(PAGE)?;
            }
        }
    }
    // The first four directories remain supervisor-only. A separate branch
    // maps the shell above 4 GiB. The page below its stack stays absent.
    let pd = frames.table()?;
    let pt = frames.table()?;
    pdpt[4] = link(pd) | 4;
    pd[0] = link(pt) | 4;
    let code = frames.table()?;
    let constants = frames.table()?;
    let stack = frames.table()?;
    let tls = frames.table()?;
    let source = crate::task::IMAGE.as_ptr().add(4);
    core::ptr::copy_nonoverlapping(source, code.as_mut_ptr().cast::<u8>(), PAGE);
    core::ptr::copy_nonoverlapping(source.add(PAGE), constants.as_mut_ptr().cast::<u8>(), PAGE);
    pt[1] = code.as_ptr() as u64 | 5;
    pt[2] = constants.as_ptr() as u64 | 5 | NX;
    pt[4] = stack.as_ptr() as u64 | 7 | NX;
    pt[crate::process::TLS_PAGE] = tls.as_ptr() as u64 | 7 | NX;
    crate::process::configure(pdpt.as_ptr(), zero);
    // Exercise a real partial allocation before admitting the rest of RAM.
    let partial = crate::process::START_FRAMES - 1;
    for _ in 0..partial {
        crate::frames::admit(frames.next_page()?)?;
    }
    if crate::process::Space::load(None, &[]).is_some() || crate::frames::free() != partial {
        return None;
    }
    while let Some(addr) = frames.next_page() {
        crate::frames::admit(addr)?;
    }
    if crate::frames::free() < crate::process::SLOTS * crate::process::START_FRAMES {
        return None;
    }
    crate::schedule::configure(
        root.as_ptr() as usize,
        stack.as_ptr() as usize,
        tls.as_ptr() as usize,
    );
    // Enable NX and supervisor write protection. Clear PGE to evict any
    // inherited global translations. Clear FSGSBASE so only the kernel sets FS_BASE.
    asm!(
        "mov ecx, 0xc0000080", "rdmsr", "or eax, 0x800", "and eax, -2", "wrmsr",
        "mov rax, cr0", "or rax, 0x10000", "mov cr0, rax",
        "mov rax, cr4", "and rax, -129", "btr rax, 16", "mov cr4, rax",
        "mov cr3, r8", "mov rsp, r9", "sub rsp, 32",
        "call {start}", "ud2",
        start = sym crate::kernel::start,
        in("r8") root.as_ptr(), in("r9") top, options(noreturn)
    )
}

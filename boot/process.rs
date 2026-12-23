//! One private address space per child. Allocation and release are serialized
//! by the interrupt gates on the boot CPU. Never release the active CR3.
use crate::{
    frames::Frame,
    fs::Root,
    task::{self, BASE},
};
use core::{
    arch::asm,
    ptr::{copy_nonoverlapping, write_volatile},
};

const NX: usize = 1 << 63;
pub const SLOTS: usize = 4;
pub const START_FRAMES: usize = 8 + task::CODE_PAGES - 1;
pub const TLS_PAGE: usize = 24;
const HEAP_START: usize = 6;
const HEAP_PAGES: usize = 16;
const _: () = assert!(HEAP_START + HEAP_PAGES < TLS_PAGE && TLS_PAGE < 511);
static mut SUPERVISOR: *const u64 = core::ptr::null();

// A single permanently reserved frame. Both the kernel identity mapping and
// all child aliases are read-only and non-executable.
static mut ZERO: usize = 0;

pub unsafe fn configure(pdpt: *const u64, zero: usize) {
    ZERO = zero;
    SUPERVISOR = pdpt;
}

/// Four supervisor-only directories shared by every address space.
pub unsafe fn supervisor() -> *const u64 {
    SUPERVISOR
}

enum Page {
    Absent,
    Reserved,
    SharedZero,
    Private(Frame),
}

pub struct Space {
    pages: [Frame; 8],
    extra: [Option<Frame>; task::CODE_PAGES - 1],
    heap: [Page; HEAP_PAGES],
    pub entry: usize,
}

impl Space {
    pub fn root(&self) -> usize {
        self.pages[0].address()
    }

    // An early return drops the unpublished space and clears partial reads.
    pub unsafe fn load(program: Option<(&mut Root, usize)>, args: &[u8]) -> Option<Self> {
        if args.len() > 112 {
            return None;
        }
        let mut space = Self {
            pages: [
                Frame::take()?,
                Frame::take()?,
                Frame::take()?,
                Frame::take()?,
                Frame::take()?,
                Frame::take()?,
                Frame::take()?,
                Frame::take()?,
            ],
            heap: [const { Page::Absent }; HEAP_PAGES],
            extra: [const { None }; task::CODE_PAGES - 1],
            entry: 0,
        };
        let [root, pdpt, pd, pt, code, constants, stack, tls] =
            space.pages.each_ref().map(Frame::address);
        space.entry = if let Some((volume, slot)) = program {
            *(pt as *mut usize).add(1) = code | 5;
            *(pt as *mut usize).add(2) = constants | 5 | NX;
            if crate::disk::reads_file(slot) {
                let name = args.split(|&c| c == b' ').next().unwrap_or_default();
                if let Some(text) = volume.read(name) {
                    let dest = (stack as *mut u8).add(128);
                    *dest = text.len() as u8;
                    copy_nonoverlapping(text.as_ptr(), dest.add(1), text.len());
                }
            }
            volume.disk.load_app(
                slot,
                &mut *(code as *mut [u8; 4096]),
                &mut *(constants as *mut [u8; 4096]),
                &mut *(tls as *mut [u8; 4096]),
            )?
        } else {
            let mut initial = [code, constants].into_iter();
            let mut extra = space.extra.iter_mut();
            task::map_shell(&mut *(pt as *mut [u64; 512]), || {
                if let Some(frame) = initial.next() {
                    return Some(frame);
                }
                Some(extra.next()?.insert(Frame::take()?).address())
            })?;
            task::SHELL_ENTRY
        };
        *(stack as *mut u8) = args.len() as u8;
        copy_nonoverlapping(args.as_ptr(), (stack as *mut u8).add(1), args.len());
        *(root as *mut usize) = pdpt | 7;
        copy_nonoverlapping(SUPERVISOR, pdpt as *mut u64, 4);
        *(pdpt as *mut usize).add(4) = pd | 7;
        *(pd as *mut usize) = pt | 7;
        *(pt as *mut usize).add(4) = stack | 7 | NX;
        *(pt as *mut usize).add(TLS_PAGE) = tls | 7 | NX;
        Some(space)
    }

    // Only the current child can modify its own heap. Revoke translations
    // before dropping the former owner of a private page.
    unsafe fn replace(&mut self, index: usize, next: Page) -> Option<usize> {
        let slot = self.heap.get_mut(index)?;
        let offset = HEAP_START + index;
        let address = BASE + offset * 4096;
        let leaf = (self.pages[3].address() as *mut usize).add(offset);
        let entry = match &next {
            Page::Absent | Page::Reserved => 0,
            Page::SharedZero => ZERO | 5 | NX,
            Page::Private(frame) => frame.address() | 7 | NX,
        };
        write_volatile(leaf, entry);
        asm!("invlpg [{}]",in(reg) address,options(nostack,preserves_flags));
        *slot = next;
        Some(address)
    }

    pub unsafe fn page(&mut self, index: usize, op: usize) -> Option<usize> {
        let state = self.heap.get(index)?;
        match (op, state) {
            (16, Page::Absent) => self.replace(index, Page::Reserved),
            (17, Page::Absent) => None,
            (17, _) => self.replace(index, Page::Absent),
            (19, Page::Absent) => Some(0),
            (19, Page::Reserved) => Some(1),
            (19, Page::SharedZero) => Some(2),
            (19, Page::Private(_)) => Some(3),
            _ => None,
        }
    }

    // Retry only ordinary ring-3 data accesses matching the software state.
    // Fetches, guard pages and other protection faults remain fatal to the task.
    pub unsafe fn resolve(&mut self, address: usize, error: usize) -> Option<()> {
        let index = address.checked_sub(BASE + HEAP_START * 4096)? / 4096;
        let next = match (error, self.heap.get(index)?) {
            (4, Page::Reserved) => Page::SharedZero,
            (6, Page::Reserved) | (7, Page::SharedZero) => Page::Private(Frame::take()?),
            _ => return None,
        };
        self.replace(index, next)?;
        Some(())
    }
}

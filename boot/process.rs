//! One private address space per child. Allocation and release are serialized
//! by the interrupt gates on the boot CPU. Never release the active CR3.
use crate::{
    frames::Frame,
    fs::Root,
    task::{BASE, IMAGE},
};
use core::{
    arch::asm,
    ptr::{copy_nonoverlapping, write_volatile},
};

const NX: usize = 1 << 63;
pub const SLOTS: usize = 4;
const HEAP_START: usize = 6;
const HEAP_PAGES: usize = 16;
static mut SUPERVISOR: *const u64 = core::ptr::null();

pub unsafe fn configure(pdpt: *const u64) {
    SUPERVISOR = pdpt;
}

pub struct Space {
    pages: [Frame; 7],
    heap: [Option<Frame>; HEAP_PAGES],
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
            ],
            heap: [const { None }; HEAP_PAGES],
            entry: 0,
        };
        let [root, pdpt, pd, pt, code, constants, stack] =
            space.pages.each_ref().map(Frame::address);
        space.entry = if let Some((volume, slot)) = program {
            if crate::disk::reads_file(slot) {
                let name = args.split(|&c| c == b' ').next().unwrap_or_default();
                if let Some(text) = volume.read(name) {
                    let dest = (stack as *mut u8).add(128);
                    *dest = text.len() as u8;
                    copy_nonoverlapping(text.as_ptr(), dest.add(1), text.len());
                }
            }
            volume.load_app(
                slot,
                &mut *(code as *mut [u8; 4096]),
                &mut *(constants as *mut [u8; 4096]),
            )?
        } else {
            copy_nonoverlapping(IMAGE.as_ptr().add(4), code as *mut u8, 4096);
            copy_nonoverlapping(IMAGE.as_ptr().add(4100), constants as *mut u8, 4096);
            BASE | u32::from_le_bytes([IMAGE[0], IMAGE[1], IMAGE[2], IMAGE[3]]) as usize
        };
        *(stack as *mut u8) = args.len() as u8;
        copy_nonoverlapping(args.as_ptr(), (stack as *mut u8).add(1), args.len());
        *(root as *mut usize) = pdpt | 7;
        copy_nonoverlapping(SUPERVISOR, pdpt as *mut u64, 4);
        *(pdpt as *mut usize).add(4) = pd | 7;
        *(pd as *mut usize) = pt | 7;
        *(pt as *mut usize).add(1) = code | 5;
        *(pt as *mut usize).add(2) = constants | 5 | NX;
        *(pt as *mut usize).add(4) = stack | 7 | NX;
        Some(space)
    }
    // Only the currently executing child can change its own leaf entries.
    pub unsafe fn page(&mut self, index: usize, map: bool) -> Option<usize> {
        let slot = self.heap.get_mut(index)?;
        let offset = HEAP_START + index;
        let address = BASE + offset * 4096;
        let leaf = (self.pages[3].address() as *mut usize).add(offset);
        if map {
            if slot.is_some() {
                return None;
            }
            let frame = Frame::take()?;
            write_volatile(leaf, frame.address() | 7 | NX);
            *slot = Some(frame);
        } else {
            if slot.is_none() {
                return None;
            }
            write_volatile(leaf, 0);
        }
        asm!("invlpg [{}]",in(reg) address, options(nostack,preserves_flags));
        if !map {
            *slot = None;
        }
        Some(address)
    }
}

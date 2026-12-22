//! One private address space per child. Allocation and release are serialized
//! by the interrupt gates on the boot CPU. Never release the active CR3.
use crate::{
    fs::Root,
    task::{BASE, IMAGE},
};
use core::ptr::{addr_of_mut, copy_nonoverlapping, write_bytes};

const NX: usize = 1 << 63;
pub const SLOTS: usize = 4;
static mut FREE: [Option<[usize; 7]>; SLOTS] = [None; SLOTS];
static mut SUPERVISOR: *const u64 = core::ptr::null();

pub unsafe fn reserve(pages: [[usize; 7]; SLOTS], pdpt: *const u64) {
    FREE = pages.map(Some);
    SUPERVISOR = pdpt;
}

pub struct Space {
    index: usize,
    pages: [usize; 7],
    pub entry: usize,
}

impl Space {
    pub fn root(&self) -> usize {
        self.pages[0]
    }

    // An early return drops the unpublished space and clears partial reads.
    pub unsafe fn load(
        index: usize,
        program: Option<(&mut Root, usize)>,
        args: &[u8],
    ) -> Option<Self> {
        if args.len() > 112 {
            return None;
        }
        let mut space = Self {
            index,
            pages: (*addr_of_mut!(FREE)).get_mut(index)?.take()?,
            entry: 0,
        };
        let [root, pdpt, pd, pt, code, constants, stack] = space.pages;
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
}

impl Drop for Space {
    fn drop(&mut self) {
        unsafe {
            for &address in &self.pages {
                write_bytes(address as *mut u8, 0, 4096);
            }
            let Some(slot) = (*addr_of_mut!(FREE)).get_mut(self.index) else {
                crate::halt();
            };
            *slot = Some(self.pages);
        }
    }
}

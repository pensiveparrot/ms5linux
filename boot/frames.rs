//! One free bit per 4 KiB frame below 4 GiB. The boot CPU owns the bitmap.
//! All calls and drops run with maskable interrupts disabled.
use core::ptr::{addr_of_mut, write_bytes};

const PAGE: usize = 4096;
const WORDS: usize = (1 << 32) / PAGE / 64;
static mut AVAILABLE: [u64; WORDS] = [0; WORDS];
static mut FIRST: usize = WORDS;
static mut FREE: usize = 0;
static mut TOTAL: usize = 0;

// Called only for unused conventional pages or frames owned by the caller.
pub unsafe fn admit(address: usize) -> Option<()> {
    if address < 0x100000 || address % PAGE != 0 {
        return None;
    }
    let index = address / PAGE;
    let word = (*addr_of_mut!(AVAILABLE)).get_mut(index / 64)?;
    let mask = 1u64 << (index % 64);
    if *word & mask != 0 {
        return None;
    }
    FREE = FREE.checked_add(1)?;
    TOTAL = TOTAL.max(FREE);
    *word |= mask;
    FIRST = FIRST.min(index / 64);
    Some(())
}

pub unsafe fn free() -> usize {
    FREE
}

/// Largest number of frames ever available at once, for usage reports.
pub unsafe fn total() -> usize {
    TOTAL
}

// Non-copyable owner. Partial Space construction drops acquired frames.
pub struct Frame(usize);

impl Frame {
    pub unsafe fn take() -> Option<Self> {
        while FIRST < WORDS {
            let word = (*addr_of_mut!(AVAILABLE)).get_mut(FIRST)?;
            if *word == 0 {
                FIRST = FIRST.checked_add(1)?;
                continue;
            }
            let bit = word.trailing_zeros() as usize;
            let address = (FIRST * 64 + bit) * PAGE;
            FREE = FREE.checked_sub(1)?;
            *word &= *word - 1;
            write_bytes(address as *mut u8, 0, PAGE);
            return Some(Self(address));
        }
        None
    }

    pub fn address(&self) -> usize {
        self.0
    }
}

// Frames recorded only in a page table. The owner of that table returns each
// one through release exactly once, after it stops being reachable from CR3.
pub unsafe fn take_raw() -> Option<usize> {
    let frame = Frame::take()?;
    let address = frame.0;
    core::mem::forget(frame);
    Some(address)
}

pub unsafe fn release(address: usize) {
    drop(Frame(address));
}

impl Drop for Frame {
    fn drop(&mut self) {
        unsafe {
            write_bytes(self.0 as *mut u8, 0, PAGE);
            if admit(self.0).is_none() {
                crate::halt();
            }
        }
    }
}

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

/// Neighboring frames that one command borrows as a single buffer.
pub struct Run {
    start: usize,
    count: usize,
}

impl Run {
    pub fn take(bytes: usize) -> Option<Self> {
        let count = bytes.div_ceil(PAGE).max(1);
        let map = unsafe { &mut *addr_of_mut!(AVAILABLE) };
        let (mut start, mut length) = (0usize, 0usize);
        for (index, &word) in (0..WORDS).zip(map.iter()) {
            for bit in 0..64 {
                if word >> bit & 1 == 0 {
                    length = 0;
                    if word >> bit == 0 {
                        break;
                    }
                    continue;
                }
                if length == 0 {
                    start = index * 64 + bit;
                }
                length = length.wrapping_add(1);
                if length == count {
                    return unsafe { Self::claim(start, count) };
                }
            }
        }
        None
    }

    unsafe fn claim(start: usize, count: usize) -> Option<Self> {
        for frame in start..start.wrapping_add(count) {
            let word = (*addr_of_mut!(AVAILABLE)).get_mut(frame / 64)?;
            *word &= !(1 << (frame % 64));
        }
        FREE = FREE.checked_sub(count)?;
        let run = Self { start: start.wrapping_mul(PAGE), count };
        write_bytes(run.start as *mut u8, 0, count.wrapping_mul(PAGE));
        Some(run)
    }

    pub fn view(&self) -> &[u8] {
        unsafe { core::slice::from_raw_parts(self.start as *const u8, self.count.wrapping_mul(PAGE)) }
    }

    pub fn bytes(&mut self) -> &mut [u8] {
        // Identity mapped, and owned until the run is dropped.
        unsafe { core::slice::from_raw_parts_mut(self.start as *mut u8, self.count.wrapping_mul(PAGE)) }
    }

    /// The buffer as text references. Zeroed memory is not a valid reference,
    /// so every entry starts out as an empty slice.
    pub fn rows<'a>(&mut self) -> &mut [&'a [u8]] {
        let room = self.count.wrapping_mul(PAGE) / core::mem::size_of::<&[u8]>();
        let first = self.start as *mut &[u8];
        for index in 0..room {
            unsafe { first.add(index).write(&[]) };
        }
        unsafe { core::slice::from_raw_parts_mut(first, room) }
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        for index in 0..self.count {
            unsafe { release(self.start.wrapping_add(index.wrapping_mul(PAGE))) };
        }
    }
}

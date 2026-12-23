//! One free bit per 4 KiB frame below 4 GiB, and two levels of summaries over
//! them. Taking or returning a frame touches one word per level, however much
//! memory there is and however little of it is free. The boot CPU owns them.
//! All calls and drops run with maskable interrupts disabled.
use core::ptr::{addr_of_mut, write_bytes};

const PAGE: usize = 4096;
const WORDS: usize = (1 << 32) / PAGE / 64;
const GROUPS: usize = WORDS / 64;
static mut AVAILABLE: [u64; WORDS] = [0; WORDS];
/// One bit per word above that has a free frame, and one bit per group here.
static mut WITH_FREE: [u64; GROUPS] = [0; GROUPS];
static mut TOP: [u64; GROUPS / 64] = [0; GROUPS / 64];
static mut FREE: usize = 0;
static mut TOTAL: usize = 0;

/// Record that a frame is free or taken.
unsafe fn mark(frame: usize, free: bool) -> Option<()> {
    let word = (*addr_of_mut!(AVAILABLE)).get_mut(frame / 64)?;
    *word = with(*word, frame, free);
    let group = (*addr_of_mut!(WITH_FREE)).get_mut(frame / 64 / 64)?;
    *group = with(*group, frame / 64, *word != 0);
    let top = (*addr_of_mut!(TOP)).get_mut(frame / 64 / 64 / 64)?;
    *top = with(*top, frame / 64 / 64, *group != 0);
    Some(())
}

fn with(word: u64, bit: usize, on: bool) -> u64 {
    let mask = 1 << (bit % 64);
    if on { word | mask } else { word & !mask }
}

/// The free frame with the lowest address.
unsafe fn first() -> Option<usize> {
    let (index, top) = (0..GROUPS / 64).zip((*addr_of_mut!(TOP)).iter()).find(|(_, top)| **top != 0)?;
    let group = index * 64 + top.trailing_zeros() as usize;
    let word = group * 64 + (*addr_of_mut!(WITH_FREE)).get(group)?.trailing_zeros() as usize;
    Some(word * 64 + (*addr_of_mut!(AVAILABLE)).get(word)?.trailing_zeros() as usize)
}

// Called only for unused conventional pages or frames owned by the caller.
pub unsafe fn admit(address: usize) -> Option<()> {
    if address < 0x100000 || address % PAGE != 0 {
        return None;
    }
    let frame = address / PAGE;
    if (*addr_of_mut!(AVAILABLE)).get(frame / 64)? >> (frame % 64) & 1 != 0 {
        return None;
    }
    FREE = FREE.checked_add(1)?;
    TOTAL = TOTAL.max(FREE);
    mark(frame, true)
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
        let frame = first()?;
        FREE = FREE.checked_sub(1)?;
        mark(frame, false)?;
        let address = frame.wrapping_mul(PAGE);
        write_bytes(address as *mut u8, 0, PAGE);
        Some(Self(address))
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

/// Bits where this many set bits in a row begin inside one word.
fn runs(word: u64, count: usize) -> u64 {
    if count > 64 {
        return 0;
    }
    let (mut word, mut left) = (word, count);
    while left > 1 {
        let step = left / 2;
        word &= word.wrapping_shr(step as u32);
        left = left.wrapping_sub(step);
    }
    word
}

/// Neighboring frames that one command borrows as a single buffer.
pub struct Run {
    start: usize,
    count: usize,
}

impl Run {
    /// The first gap that is large enough. Looks at whole words at a time.
    pub fn take(bytes: usize) -> Option<Self> {
        let count = bytes.div_ceil(PAGE).max(1);
        let map = unsafe { &*addr_of_mut!(AVAILABLE) };
        // Free frames right before the word, and where they begin.
        let (mut start, mut length) = (0usize, 0usize);
        for (index, &word) in (0..WORDS).zip(map.iter()) {
            if length == 0 {
                start = index * 64;
            }
            let low = word.trailing_ones() as usize;
            if length.wrapping_add(low) >= count {
                return unsafe { Self::claim(start, count) };
            }
            if word == u64::MAX {
                length = length.wrapping_add(64);
                continue;
            }
            let inside = runs(word, count);
            if inside != 0 {
                return unsafe { Self::claim(index * 64 + inside.trailing_zeros() as usize, count) };
            }
            length = word.leading_ones() as usize;
            start = index * 64 + 64 - length;
        }
        None
    }

    unsafe fn claim(start: usize, count: usize) -> Option<Self> {
        for frame in start..start.wrapping_add(count) {
            mark(frame, false)?;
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

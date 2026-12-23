//! Host-only block I/O model linked against the actual installer and plan.
use super::*;
use core::ffi::c_void;

const COUNT: usize = PLAN.len() / 520;
const LAST: usize = COUNT - 1;
static mut STORED: [bool; COUNT] = [false; COUNT];
static mut DURABLE: [bool; COUNT] = [false; COUNT];
static mut TORN: Option<(usize, usize)> = None;
static mut OPERATIONS: usize = 0;
static mut FAIL: usize = 0;
#[derive(Clone, Copy)]
enum Failure {
    Missing,
    Persisted,
    /// The failed sector is missing but the rest of its transfer arrived.
    Ahead,
    CacheLost,
    Scattered,
    Torn,
}
static mut FAILURE: Failure = Failure::Missing;
static mut CHANGED: bool = false;

// The installer walks the plan in order, so try the last record and its
// successor before searching. Every sector is visited thousands of times.
static mut NEAR: usize = 0;

fn index(lba: u64) -> Option<usize> {
    let same = |i: &usize| {
        let at = i.wrapping_mul(520);
        PLAN.get(at..at.wrapping_add(8)).is_some_and(|key| key == lba.to_le_bytes())
    };
    let near = unsafe { NEAR };
    let found = [near, near.wrapping_add(1)].into_iter().find(same).or_else(|| (0..COUNT).find(same))?;
    unsafe { NEAR = found };
    Some(found)
}

extern "efiapi" fn read(_: *mut BlockIo, _: u32, lba: u64, n: usize, buf: *mut u8) -> usize {
    if n == 0 || n % 512 != 0 || n > BATCH * 512 {
        return 1;
    }
    for sector in 0..n / 512 {
        let (lba, buf) = unsafe { (lba.wrapping_add(sector as u64), buf.add(sector * 512)) };
        let Some(i) = index(lba).filter(|&i| i < COUNT) else { return 1 };
        unsafe {
            if STORED[i] {
                buf.copy_from_nonoverlapping(PLAN.as_ptr().add(i * 520 + 8), 512);
                continue;
            }
            buf.write_bytes(0, 512);
            if lba == 0 {
                buf.copy_from_nonoverlapping(b"MS5NEW01aaaaaaaaaaaaaaaa".as_ptr(), 24);
                *buf.add(511) = CHANGED as u8;
            }
            if let Some((torn, bytes)) = TORN {
                if torn == i {
                    buf.copy_from_nonoverlapping(PLAN.as_ptr().add(i * 520 + 8), bytes);
                }
            }
        }
    }
    0
}

// Sectors of one transfer count and fail separately, in order.
extern "efiapi" fn write(_: *mut BlockIo, _: u32, lba: u64, n: usize, buf: *mut u8) -> usize {
    if n == 0 || n % 512 != 0 || n > BATCH * 512 {
        return 1;
    }
    let mut failed = false;
    for sector in 0..n / 512 {
        let (lba, buf) = unsafe { (lba.wrapping_add(sector as u64), buf.add(sector * 512)) };
        let Some(i) = index(lba).filter(|&i| i < COUNT) else { return 1 };
        unsafe {
            let data = core::slice::from_raw_parts(buf, 512);
            if PLAN.get(i * 520 + 8..i * 520 + 520) != Some(data) {
                return 1;
            }
            if failed {
                STORED[i] = true;
                continue;
            }
            OPERATIONS += 1;
            if OPERATIONS != FAIL {
                STORED[i] = true;
                continue;
            }
            match FAILURE {
                Failure::Ahead => {
                    failed = true;
                    continue;
                }
                Failure::Persisted => STORED[i] = true,
                Failure::Torn => {
                    // Pick a boundary between two changed bytes. A single changed
                    // byte cannot yield a third state under a prefix write.
                    let mut changes = data.iter().enumerate().filter(|(j, byte)| {
                        let old = if lba == 0 && *j < 24 {
                            b"MS5NEW01aaaaaaaaaaaaaaaa"[*j]
                        } else {
                            0
                        };
                        **byte != old
                    });
                    if let (Some((first, _)), Some((last, _))) = (changes.next(), changes.next_back()) {
                        TORN = Some((i, (first + last + 1) / 2));
                    }
                }
                _ => {}
            }
            return 1;
        }
    }
    failed as usize
}

extern "efiapi" fn flush(_: *mut BlockIo) -> usize {
    unsafe {
        OPERATIONS += 1;
        if OPERATIONS != FAIL {
            DURABLE = STORED;
        }
        (OPERATIONS == FAIL) as usize
    }
}

unsafe fn complete() -> bool {
    PLAN.chunks_exact(520)
        .enumerate()
        .all(|(i, record)| DURABLE[i] == record[8..].iter().any(|&b| b != 0))
}

extern "C" {
    fn memcmp(left: *const c_void, right: *const c_void, n: usize) -> i32;
    fn memmove(to: *mut c_void, from: *const c_void, n: usize) -> *mut c_void;
}

/// The guest's own memory routines at every small length and alignment.
unsafe fn memory_routines() -> bool {
    let mut left = [7u8; 64];
    let mut right = [7u8; 64];
    let (a, b) = (left.as_mut_ptr(), right.as_mut_ptr());
    for shift in 0..8 {
        for n in 0..40 {
            for at in 0..n + 1 {
                *b.add(shift + at) = 200;
                // Later bytes point the other way and must not matter.
                *a.add(shift + at + 1) = 250;
                let (x, y) = (a.add(shift).cast::<c_void>(), b.add(shift).cast::<c_void>());
                let (low, high) = (memcmp(x, y, n), memcmp(y, x, n));
                let right_order = if at < n { low < 0 && high > 0 } else { low == 0 && high == 0 };
                *b.add(shift + at) = 7;
                *a.add(shift + at + 1) = 7;
                if !right_order {
                    return false;
                }
            }
        }
    }
    for (from, to) in [(0usize, 5usize), (5, 0), (3, 3), (0, 32), (32, 0)] {
        for n in 0..32 {
            for i in 0..64 {
                *a.add(i) = i as u8;
            }
            memmove(a.add(to).cast(), a.add(from).cast(), n);
            for i in 0..64 {
                let expected = if i >= to && i < to + n { from + i - to } else { i };
                if *a.add(i) != expected as u8 {
                    return false;
                }
            }
        }
    }
    true
}

#[no_mangle]
pub unsafe extern "win64" fn check() -> u32 {
    if !memory_routines() {
        return 14;
    }
    let mut io = BlockIo {
        revision: 0,
        media: null_mut(),
        reset: 0,
        read,
        write,
        flush,
    };
    let target = Target {
        handle: 1,
        io: &mut io,
        media: 1,
        label: [b'a'; 16],
        checksum: [0; 4],
    };
    let mut writes = 0usize;
    let mut expected_tears = 0usize;
    for record in PLAN.chunks_exact(520) {
        let mut changed = record.iter().skip(8).filter(|&&b| b != 0);
        if changed.next().is_some() {
            writes = writes.saturating_add(1);
            if changed.next().is_some() {
                expected_tears = expected_tears.saturating_add(1);
            }
        }
    }
    let Some(blank) = target.apply(None) else { return 7 };
    if blank.matched != 0 || blank.missing as usize != writes.saturating_sub(1) || OPERATIONS != 0 {
        return 8;
    }
    // Swap two nonzero sectors with equal totals before confirming.
    let (Some(first), Some(second)) = (index(2), index(2048)) else { return 9 };
    if first >= COUNT || second >= COUNT {
        return 9;
    }
    STORED[first] = true;
    let Some(prior) = target.apply(None) else { return 10 };
    STORED[first] = false;
    STORED[second] = true;
    let Some(changed) = target.apply(None) else { return 11 };
    if prior.matched != 1 || prior.missing != changed.missing || prior == changed
        || target.apply(Some(&prior)).is_some() || OPERATIONS != 0 {
        return 12;
    }
    let mut tears = 0;
    for fail in 1..=writes + 4 {
        for failure in [Failure::Missing, Failure::Persisted, Failure::Ahead,
                        Failure::CacheLost, Failure::Scattered, Failure::Torn] {
            STORED = [false; COUNT];
            DURABLE = STORED;
            TORN = None;
            OPERATIONS = 0;
            FAIL = fail;
            FAILURE = failure;
            if target.apply(Some(&blank)).is_some() || OPERATIONS != fail {
                return 1;
            }
            FAIL = 0;
            // Restart with only flushed writes plus any surviving cache lines.
            match failure {
                Failure::CacheLost => STORED = DURABLE,
                Failure::Scattered => {
                    for i in (0..COUNT).step_by(2) {
                        STORED[i] = DURABLE[i];
                    }
                }
                _ => {}
            }
            DURABLE = STORED;
            if let Some(_) = TORN {
                tears += 1;
                if target.apply(None).is_some() || OPERATIONS != fail {
                    return 5;
                }
                continue;
            }
            if STORED[LAST] {
                // An acknowledged or unacknowledged MBR consumes the marker.
                if !complete() || target.apply(None).is_some() {
                    return 2;
                }
            } else {
                let Some(resume) = target.apply(None) else { return 3 };
                if resume.matched.saturating_add(resume.missing) as usize != writes.saturating_sub(1)
                    || target.apply(Some(&resume)).is_none() || !complete() {
                    return 3;
                }
            }
        }
    }
    if tears == 0 || tears != expected_tears {
        return 6;
    }
    TORN = None;
    STORED[LAST] = false;
    let Some(final_review) = target.apply(None) else { return 13 };
    CHANGED = true;
    if target.apply(Some(&final_review)).is_some() || STORED[LAST] {
        return 4;
    }
    0
}

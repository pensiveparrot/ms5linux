//! Host-only block I/O model linked against the actual installer and plan.
use super::*;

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
    CacheLost,
    Scattered,
    Torn,
}
static mut FAILURE: Failure = Failure::Missing;
static mut CHANGED: bool = false;

fn index(lba: u64) -> Option<usize> {
    PLAN.chunks_exact(520)
        .position(|record| record[..8] == lba.to_le_bytes())
}

extern "efiapi" fn read(_: *mut BlockIo, _: u32, lba: u64, n: usize, buf: *mut u8) -> usize {
    let Some(i) = index(lba) else { return 1 };
    if i >= COUNT || n != 512 {
        return 1;
    }
    unsafe {
        if STORED[i] {
            buf.copy_from_nonoverlapping(PLAN.as_ptr().add(i * 520 + 8), n);
        } else {
            buf.write_bytes(0, n);
            if lba == 0 {
                buf.copy_from_nonoverlapping(b"MS5NEW01aaaaaaaaaaaaaaaa".as_ptr(), 24);
                *buf.add(511) = CHANGED as u8;
            }
            if let Some((sector, bytes)) = TORN {
                if sector == i {
                    buf.copy_from_nonoverlapping(PLAN.as_ptr().add(i * 520 + 8), bytes);
                }
            }
        }
    }
    0
}

extern "efiapi" fn write(_: *mut BlockIo, _: u32, lba: u64, n: usize, buf: *mut u8) -> usize {
    let Some(i) = index(lba) else { return 1 };
    unsafe {
        if i >= COUNT
            || n != 512
            || core::slice::from_raw_parts(buf, n) != &PLAN[i * 520 + 8..i * 520 + 520]
        {
            return 1;
        }
        OPERATIONS += 1;
        if OPERATIONS != FAIL || matches!(FAILURE, Failure::Persisted) {
            STORED[i] = true;
        } else if matches!(FAILURE, Failure::Torn) {
            // Pick a boundary between two changed bytes. A single changed
            // byte cannot yield a third state under a prefix write.
            let data = core::slice::from_raw_parts(buf, n);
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
        (OPERATIONS == FAIL) as usize
    }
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

#[no_mangle]
pub unsafe extern "win64" fn check() -> u32 {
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
        for failure in [Failure::Missing, Failure::Persisted, Failure::CacheLost,
                        Failure::Scattered, Failure::Torn] {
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

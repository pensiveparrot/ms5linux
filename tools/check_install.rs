//! Host-only block I/O model linked against the actual installer and plan.
use super::*;

const COUNT: usize = PLAN.len() / 520;
const LAST: usize = COUNT - 1;
static mut STORED: [bool; COUNT] = [false; COUNT];
static mut OPERATIONS: usize = 0;
static mut FAIL: usize = 0;
static mut PERSIST: bool = false;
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
        if OPERATIONS != FAIL || PERSIST {
            STORED[i] = true;
        }
        (OPERATIONS == FAIL) as usize
    }
}

extern "efiapi" fn flush(_: *mut BlockIo) -> usize {
    unsafe {
        OPERATIONS += 1;
        (OPERATIONS == FAIL) as usize
    }
}

unsafe fn complete() -> bool {
    PLAN.chunks_exact(520)
        .enumerate()
        .all(|(i, record)| STORED[i] == record[8..].iter().any(|&b| b != 0))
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
    let writes = PLAN
        .chunks_exact(520)
        .filter(|r| r[8..].iter().any(|&b| b != 0))
        .count();
    for fail in 1..=writes + 4 {
        for persist in [false, true] {
            STORED = [false; COUNT];
            OPERATIONS = 0;
            FAIL = fail;
            PERSIST = persist;
            if target.apply(true).is_some() || OPERATIONS != fail {
                return 1;
            }
            FAIL = 0;
            if STORED[LAST] {
                // An acknowledged or unacknowledged MBR consumes the marker.
                if !complete() || target.apply(false).is_some() {
                    return 2;
                }
            } else if target.apply(false).is_none() || target.apply(true).is_none() || !complete() {
                return 3;
            }
        }
    }
    STORED[LAST] = false;
    CHANGED = true;
    if target.apply(true).is_some() || STORED[LAST] {
        return 4;
    }
    0
}

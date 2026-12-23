//! Wall-clock time from the PC real-time clock. Read once per request with
//! interrupts masked. The value carries no time zone and is never written.
use core::arch::asm;

fn register(index: u8) -> u8 {
    let value;
    // Bit 7 clear keeps non-maskable interrupts enabled.
    unsafe {
        asm!("out 0x70, al", "in al, 0x71", inout("al") index => value, options(nomem, nostack));
    }
    value
}

fn sample() -> [u8; 6] {
    // An update takes under 2 ms. Bound the wait in case the device is absent.
    for _ in 0..4000 {
        if register(10) & 0x80 == 0 {
            break;
        }
    }
    [0, 2, 4, 7, 8, 9].map(register)
}

/// Seconds, minutes, hours, day and month in ascending bytes, then the year.
/// Zero means the clock is missing or reports an impossible date.
pub fn now() -> u64 {
    // Two equal samples cannot straddle an update.
    let mut fields = sample();
    for _ in 0..4 {
        let next = sample();
        if next == fields {
            break;
        }
        fields = next;
    }
    let status = register(11);
    let afternoon = status & 2 == 0 && fields[2] & 0x80 != 0;
    fields[2] &= 0x7f;
    if status & 4 == 0 {
        fields = fields.map(|b| (b >> 4).wrapping_mul(10).wrapping_add(b & 15));
    }
    if status & 2 == 0 {
        fields[2] = (fields[2] % 12).wrapping_add(if afternoon { 12 } else { 0 });
    }
    let [second, minute, hour, day, month, year] = fields;
    if second > 59 || minute > 59 || hour > 23 || !(1..=31).contains(&day)
        || !(1..=12).contains(&month) || year > 99
    {
        return 0;
    }
    u64::from_le_bytes([second, minute, hour, day, month, 0, 0, 0])
        | (2000 + u64::from(year)) << 40
}

/// Tick and time of the last look at the clock chip.
static mut KNOWN: (u64, u64) = (0, 0);
/// Ticks until the next look.
const TRUST: u64 = 256;

/// Seconds since 1970, and nanoseconds. Asking the chip takes dozens of port
/// accesses, so the timer measures the time between two looks. The result only
/// goes back if somebody sets the chip.
pub unsafe fn real() -> (u64, u64) {
    use crate::linux::{SECOND, TICK};
    let now = crate::task::ticks();
    let (tick, seconds) = KNOWN;
    let passed = now.wrapping_sub(tick).wrapping_mul(TICK);
    let guess = (seconds.wrapping_add(passed / SECOND), passed % SECOND);
    if seconds != 0 && now.wrapping_sub(tick) % TRUST != TRUST - 1 {
        return guess;
    }
    let chip = crate::date::seconds(self::now());
    if seconds != 0 && chip.wrapping_sub(guess.0).wrapping_add(1) <= 2 {
        return guess;
    }
    KNOWN = (now, chip);
    (chip, 0)
}

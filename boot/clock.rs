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

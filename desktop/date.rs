//! Calendar dates for the kernel clock and file times. The clock has no time
//! zone, so a stored time reads back exactly as the clock showed it.

const LENGTHS: [u64; 12] = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];

fn leap(year: u64) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

fn days_in(year: u64, month: usize) -> u64 {
    LENGTHS.get(month).copied().unwrap_or(31).wrapping_add((month == 1 && leap(year)) as u64)
}

/// Seconds since 1970 for the packed value of the kernel clock, or zero.
pub fn seconds(clock: u64) -> u64 {
    let [second, minute, hour, day, month, ..] = clock.to_le_bytes().map(u64::from);
    let year = clock >> 40;
    if !(1970..=9999).contains(&year) || !(1..=12).contains(&month) || day == 0 {
        return 0;
    }
    let mut days = day.wrapping_sub(1);
    for y in 1970..year {
        days = days.wrapping_add(365).wrapping_add(leap(y) as u64);
    }
    for m in 0..month.wrapping_sub(1) as usize {
        days = days.wrapping_add(days_in(year, m));
    }
    let hours = days.wrapping_mul(24).wrapping_add(hour);
    hours.wrapping_mul(3600).wrapping_add(minute.wrapping_mul(60)).wrapping_add(second)
}

/// Year, month, day, hour and minute.
pub fn fields(seconds: u64) -> [u64; 5] {
    let mut days = seconds / 86_400;
    let mut year = 1970u64;
    // Four hundred years always have the same length.
    year = year.wrapping_add((days / 146_097).min(20).wrapping_mul(400));
    days %= 146_097;
    while days >= 365 + leap(year) as u64 {
        days = days.wrapping_sub(365).wrapping_sub(leap(year) as u64);
        year = year.wrapping_add(1);
    }
    let mut month = 0usize;
    while days >= days_in(year, month) {
        days = days.wrapping_sub(days_in(year, month));
        month = month.wrapping_add(1);
    }
    [year, month.wrapping_add(1) as u64, days.wrapping_add(1), seconds / 3600 % 24, seconds / 60 % 60]
}

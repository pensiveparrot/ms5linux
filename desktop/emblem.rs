//! The emblem of the system: a dragon that bites its tail around the crescent
//! moon, the oldest sign for things that begin again. It is stored as two masks
//! of 256 by 256 points, crimson first and ivory second, which tools/emblem.py
//! makes from the picture. The desktop and the text console of the kernel both
//! draw it, so this file works with whole numbers only and cannot fail.
const MASKS: &[u8] = include_bytes!("art/emblem.bin");
const SIDE: usize = 256;
/// Samples for one pixel in each direction, at most.
const MOST: usize = 8;

/// How much crimson and how much ivory, each from 0 to 255, one pixel of an
/// emblem with this side has. The mean of several samples keeps small ones smooth.
pub fn pixel(x: usize, y: usize, side: usize) -> (u32, u32) {
    let side = side.max(1).min(4096);
    let samples = (SIDE.wrapping_add(side).wrapping_sub(1) / side).max(1).min(MOST);
    let steps = side.wrapping_mul(samples).wrapping_mul(2).max(1);
    let place = |at: usize, sample: usize| {
        let twice = at.wrapping_mul(samples).wrapping_add(sample).wrapping_mul(2).wrapping_add(1);
        (twice.wrapping_mul(SIDE) / steps).min(SIDE - 1)
    };
    let (mut crimson, mut ivory) = (0u32, 0u32);
    for row in 0..samples {
        let line = place(y, row).wrapping_mul(SIDE);
        for column in 0..samples {
            let at = line.wrapping_add(place(x, column));
            crimson = crimson.wrapping_add(MASKS.get(at).copied().map_or(0, u32::from));
            ivory = ivory.wrapping_add(MASKS.get(at.wrapping_add(SIDE * SIDE)).copied().map_or(0, u32::from));
        }
    }
    let count = (samples.wrapping_mul(samples) as u32).max(1);
    (crimson / count, ivory / count)
}

/// One color over another. The weight goes from 0 to 255.
#[allow(dead_code)] // the desktop blends through its canvas
pub fn over(under: u32, color: u32, weight: u32) -> u32 {
    let weight = weight.min(255);
    let part = |shift: u32| {
        let (a, b) = (under >> shift & 255, color >> shift & 255);
        (a.wrapping_mul(255 - weight).wrapping_add(b.wrapping_mul(weight)).wrapping_add(127) / 255) << shift
    };
    part(16) | part(8) | part(0)
}

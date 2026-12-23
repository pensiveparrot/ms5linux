//! Small freestanding math helpers. No panics, tables or library calls.
use core::arch::x86_64::{_mm_cvtss_f32, _mm_set_ss, _mm_sqrt_ss};

pub const PI: f32 = 3.141_592_7;

/// Bound a value. Unlike clamp this cannot panic when the limits cross.
pub fn limit(value: i32, low: i32, high: i32) -> i32 {
    value.min(high).max(low)
}

pub fn unit(value: f32) -> f32 {
    value.max(0.0).min(1.0)
}

pub fn sqrt(value: f32) -> f32 {
    unsafe { _mm_cvtss_f32(_mm_sqrt_ss(_mm_set_ss(value.max(0.0)))) }
}

pub fn floor(value: f32) -> i32 {
    let whole = value as i32;
    whole - (value < whole as f32) as i32
}

/// Absolute error stays below 0.0002, far under a pixel at screen scale.
pub fn sin(angle: f32) -> f32 {
    // Reduce to one turn, then fold into the quarter where the series converges.
    let mut x = angle - (floor(angle / (2.0 * PI) + 0.5) as f32) * 2.0 * PI;
    if x > PI / 2.0 {
        x = PI - x;
    } else if x < -PI / 2.0 {
        x = -PI - x;
    }
    let s = x * x;
    x * (1.0 - s * (1.0 / 6.0 - s * (1.0 / 120.0 - s / 5040.0)))
}

pub fn cos(angle: f32) -> f32 {
    sin(angle + PI / 2.0)
}

pub fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// Cubic ease that starts and ends at rest.
pub fn smooth(t: f32) -> f32 {
    let t = unit(t);
    t * t * (3.0 - 2.0 * t)
}

/// Repeatable pseudo-random stream for textures. Not for security.
pub struct Noise(pub u32);

impl Noise {
    pub fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        (self.0 >> 8) as f32 / 16_777_216.0
    }

    pub fn range(&mut self, low: f32, high: f32) -> f32 {
        mix(low, high, self.next())
    }
}

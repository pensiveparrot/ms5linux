//! The moon and the thin lines around it, drawn from curves at any size.
use crate::{
    gfx::{Canvas, Point},
    rt::{cos, sin},
};

/// A moon between new and full. The lit side points along the angle.
pub fn crescent(g: &mut Canvas, center: Point, radius: f32, angle: f32, phase: f32, color: u32) {
    const HALF: usize = 20;
    let mut outline = [(0.0, 0.0); HALF * 2];
    let (c, s) = (cos(angle), sin(angle));
    for (i, slot) in outline.iter_mut().enumerate() {
        // Out along the bright edge and back along the border of the shadow.
        let back = i >= HALF;
        let t = (if back { 2 * HALF - 1 - i } else { i }) as f32 / (HALF - 1) as f32 * 3.14159;
        let (x, y) = (sin(t) * radius * if back { 1.0 - 2.0 * phase } else { 1.0 }, -cos(t) * radius);
        *slot = (center.0 + x * c - y * s, center.1 + x * s + y * c);
    }
    g.polygon(&[&outline], |_, _| color);
}

/// A circle of thin lines with the phases of the moon, ticks and a star.
pub fn circle(g: &mut Canvas, center: Point, radius: f32, color: u32, scale: f32) {
    let at = |angle: f32, r: f32| (center.0 + sin(angle) * radius * r, center.1 - cos(angle) * radius * r);
    for (r, width) in [(1.0, 1.6), (0.965, 0.8), (0.8, 0.8), (0.775, 1.6)] {
        g.ring(center.0, center.1, radius * r, width * scale, color);
    }
    for i in 0..72 {
        let angle = i as f32 / 72.0 * 6.28319;
        g.line(at(angle, if i % 6 == 0 { 0.935 } else { 0.95 }), at(angle, 0.965), 0.8 * scale, color);
    }
    for i in 0..8 {
        let (x, y) = at(i as f32 / 8.0 * 6.28319, 0.868);
        let r = radius * 0.042;
        g.ring(x, y, r, 1.2 * scale, color);
        let (angle, phase) = if i <= 4 { (0.0, i as f32 / 4.0) } else { (3.14159, (8 - i) as f32 / 4.0) };
        crescent(g, (x, y), r, angle, phase, color);
    }
}

/// A star with seven points, drawn in one line.
pub fn star(g: &mut Canvas, center: Point, radius: f32, width: f32, color: u32) {
    let at = |i: usize| {
        let angle = i as f32 / 7.0 * 6.28319;
        (center.0 + sin(angle) * radius, center.1 - cos(angle) * radius)
    };
    for i in 0..7 {
        g.line(at(i), at(i + 3), width, color);
    }
}

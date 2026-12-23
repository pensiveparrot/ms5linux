//! The moon and the thin lines around it, drawn from curves at any size.
use crate::{
    gfx::{Canvas, Point},
    rt::{cos, sin},
};

/// Where a drawing of 1280 by 800 lies on the screen.
#[derive(Clone, Copy)]
pub struct Place {
    pub x: f32,
    pub y: f32,
    pub scale: f32,
}

impl Place {
    pub fn at(self, p: Point) -> Point {
        (self.x + p.0 * self.scale, self.y + p.1 * self.scale)
    }
}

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

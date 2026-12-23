//! Procedural backgrounds and the blurred layer behind glass surfaces.
use crate::{
    dragon::{cloud, dragon, embers, Place},
    gfx::{between, rgb, Canvas},
    portrait::{akari, bamboo, gate, hotaru, lanterns, petals, tsubaki, umbrella, Pen},
    rt::{floor, mix, sin, smooth, sqrt, unit},
};

/// The numbers are part of saved settings, so new pictures go to the end.
pub const NAMES: [&str; 8] = ["Dragon moon", "Embers", "Cloud sea", "Plain black", "Akari", "Hotaru", "Tsubaki", "Every hour"];
/// How the settings window lists them.
pub const ORDER: [usize; 8] = [5, 4, 6, HOURLY, 0, 2, 1, 3];
pub const PICTURES: usize = 7;
pub const HOURLY: usize = 7;
pub const DEFAULT: usize = 5;
/// Size of the small pictures in the settings window.
pub const THUMB: (i32, i32) = (240, 150);

/// Characters that take turns.
pub const TURNS: [usize; 3] = [5, 4, 6];

/// The picture that a choice stands for at this hour.
pub fn picture(choice: usize, hour: u32) -> usize {
    if choice == HOURLY { TURNS.get(hour as usize % 3).copied().unwrap_or(0) } else { choice }
}

fn hash(x: i32, y: i32) -> f32 {
    let mut n = (x as u32).wrapping_mul(0x9e37_79b1) ^ (y as u32).wrapping_mul(0x85eb_ca77);
    n = (n ^ (n >> 15)).wrapping_mul(0x2c1b_3c6d);
    n = (n ^ (n >> 12)).wrapping_mul(0x297a_2d39);
    ((n ^ (n >> 15)) >> 8) as f32 / 16_777_216.0
}

fn smoke(x: f32, y: f32) -> f32 {
    let (ix, iy) = (floor(x), floor(y));
    let (fx, fy) = (smooth(x - ix as f32), smooth(y - iy as f32));
    mix(
        mix(hash(ix, iy), hash(ix + 1, iy), fx),
        mix(hash(ix, iy + 1), hash(ix + 1, iy + 1), fx),
        fy,
    )
}

fn drift(x: f32, y: f32) -> f32 {
    smoke(x, y) * 0.55 + smoke(x * 2.1 + 7.0, y * 2.1) * 0.3 + smoke(x * 4.3, y * 4.3 + 3.0) * 0.15
}

/// Paint a full layer. Cost is linear in the number of pixels.
pub fn paint(g: &mut Canvas, choice: usize) {
    let (w, h) = (g.w as f32, g.h as f32);
    let scale = (w / 1280.0).max(h / 800.0);
    // Keep the artwork against the right edge and leave room for icons.
    let place = Place { x: w - 1280.0 * scale, y: (h - 800.0 * scale) * 0.6, scale };
    let glow = match choice {
        0 => place.at((930.0, 330.0)),
        1 => (w * 0.62, h * 1.05),
        2 => (w * 0.5, h * 0.9),
        _ => (w * 0.5, h * 0.4),
    };
    let strength = [1.0, 1.25, 0.8, 0.1, 0.85, 0.9, 0.9].get(choice).copied().unwrap_or(1.0);
    let moon = 292.0 * scale;
    let step = 210.0 * scale;
    for y in 0..g.h {
        let Some(row) = g.row(y, 0, g.w) else { continue };
        for (x, p) in row.iter_mut().enumerate() {
            let (dx, dy) = (x as f32 - glow.0, y as f32 - glow.1);
            let d = sqrt(dx * dx + dy * dy);
            let fog = drift(x as f32 / step + 3.0, y as f32 / step * 1.7);
            let near = unit(1.0 - d / (780.0 * scale));
            let light = (near * near * (0.45 + 0.9 * fog) + 0.10 * fog) * strength;
            let mut color = (6.0 + 142.0 * light, 4.0 + 12.0 * light, 7.0 + 24.0 * light);
            if choice == 0 {
                // A dim moon with a soft rim behind the dragon.
                let inside = unit((moon - d) / 1.6 + 0.5);
                let rim = unit(1.0 - (d - moon).abs() / (60.0 * scale));
                let mottle = drift(x as f32 / (90.0 * scale), y as f32 / (90.0 * scale));
                let face = mix(70.0, 118.0, mottle) - 26.0 * unit(d / moon) + 10.0;
                color.0 = mix(color.0 + rim * rim * 46.0, face, inside * 0.9);
                color.1 = mix(color.1 + rim * rim * 8.0, face * 0.13, inside * 0.9);
                color.2 = mix(color.2 + rim * rim * 12.0, face * 0.2, inside * 0.9);
            }
            // Ordered dithering hides bands in the dark gradients.
            let grain = BAYER.get((y as usize & 3) * 4 + (x & 3)).copied().unwrap_or(0) as f32 / 16.0;
            let level = |v: f32| ((v + grain) as u32).min(255);
            *p = rgb(level(color.0) << 16 | level(color.1) << 8 | level(color.2));
        }
    }
    let at = |x: f32, y: f32, grow: f32| {
        let p = place.at((x, y));
        Place { x: p.0, y: p.1, scale: scale * grow }
    };
    match choice {
        0 => {
            for (x, y, grow) in [(160.0, 706.0, 0.72), (1010.0, 690.0, 0.8)] {
                cloud(g, at(x, y, grow), rgb(0x5a101b), rgb(0x1f0a10));
            }
            dragon(g, place);
            for (x, y, grow) in [(520.0, 742.0, 1.0), (1108.0, 752.0, 1.1), (90.0, 764.0, 1.2)] {
                cloud(g, at(x, y, grow), rgb(0x8d1a28), rgb(0x260c13));
            }
            embers(g, place, 90);
        }
        1 => embers(g, place, 320),
        2 => {
            for row in 0..5 {
                for column in 0..6 {
                    let x = column as f32 * 268.0 - 60.0 + (row % 2) as f32 * 134.0;
                    let y = 470.0 + row as f32 * 84.0 + sin(column as f32 * 1.7 + row as f32) * 16.0;
                    let depth = row as f32 / 4.0;
                    cloud(g, at(x, y, 0.8 + 0.3 * depth), between(rgb(0x3c0b14), rgb(0xa32030), depth), between(rgb(0x14070b), rgb(0x2c0d15), depth));
                }
            }
            embers(g, place, 60);
        }
        4 => {
            let (x, y) = place.at((470.0, 470.0));
            gate(&mut Pen::new(g, x, y, scale), rgb(0x0c0406), rgb(0x7a1424));
            for (x, y, grow) in [(210.0, 742.0, 1.0), (560.0, 764.0, 1.2)] {
                cloud(g, at(x, y, grow), rgb(0x7a1424), rgb(0x10060a));
            }
            embers(g, place, 90);
            lanterns(&mut Pen::new(g, place.x, place.y, scale), (-40.0, -30.0), (1330.0, -40.0), 74.0, &[20.0, 26.0, 34.0, 44.0, 40.0, 32.0, 26.0]);
            let (x, y) = place.at((960.0, 352.0));
            akari(&mut Pen::new(g, x, y, scale * 1.22));
        }
        5 => {
            dragon(g, place);
            for (x, y, grow) in [(330.0, 752.0, 1.0), (640.0, 768.0, 1.15)] {
                cloud(g, at(x, y, grow), rgb(0x8d1a28), rgb(0x14070b));
            }
            embers(g, place, 120);
            let (x, y) = place.at((948.0, 400.0));
            hotaru(&mut Pen::new(g, x, y, scale * 1.08));
        }
        6 => {
            let mut pen = Pen::new(g, place.x, place.y, scale);
            for (x, width, lean, color, rim) in [
                (90.0, 15.0, 60.0, 0x14060a, 0x3a0c15), (330.0, 13.0, -40.0, 0x14060a, 0x3a0c15), (210.0, 24.0, 30.0, 0x0b0406, 0x7a1424), (450.0, 21.0, 54.0, 0x0b0406, 0x7a1424),
            ] {
                bamboo(&mut pen, x, width, lean, rgb(color), rgb(rim));
            }
            umbrella(&mut pen, (966.0, 316.0), 300.0);
            petals(&mut pen, 60);
            let (x, y) = place.at((930.0, 372.0));
            tsubaki(&mut Pen::new(g, x, y, scale * 1.14));
        }
        _ => {}
    }
}

const BAYER: [u8; 16] = [0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5];

/// Reduction before blurring. Glass hides fine detail anyway.
const SHRINK: i32 = 8;

fn reduced(size: i32) -> i32 {
    (size / SHRINK).max(1)
}

/// Blur source into target for the glass surfaces. Shrink, blur the small
/// picture twice in each direction and enlarge it with bilinear sampling.
/// The workspace must hold two reduced pictures.
/// Work grows linearly with the layer size.
pub fn frost(target: &mut [u32], source: &[u32], work: &mut [u32], w: i32, h: i32) {
    let (sw, sh) = (reduced(w), reduced(h));
    let used = (sw * sh) as usize;
    let Some((small, rest)) = work.split_at_mut_checked(used) else {
        return;
    };
    let Some(other) = rest.get_mut(..used) else {
        return;
    };
    for (i, slot) in small.iter_mut().enumerate() {
        let (bx, by) = (i as i32 % sw * SHRINK, i as i32 / sw * SHRINK);
        *slot = average((0..16).map(|k| ((by + k / 4 * 2) * w + bx + k % 4 * 2) as usize), source);
    }
    for _ in 0..2 {
        soften(other, small, sw, sh, 1);
        soften(small, other, sw, sh, sw);
    }
    let pixel = |x: i32, y: i32| small.get((y * sw + x) as usize).copied().unwrap_or(0);
    // Center of a full-size pixel in reduced coordinates, and its neighbors.
    let place = |at: i32, last: i32| {
        let exact = ((at as f32 + 0.5) / SHRINK as f32 - 0.5).max(0.0);
        let first = floor(exact).min(last);
        (first, (first + 1).min(last), exact - first as f32)
    };
    for (y, row) in target.chunks_exact_mut(w.max(1) as usize).enumerate() {
        let (y0, y1, ty) = place(y as i32, sh - 1);
        for (x, slot) in row.iter_mut().enumerate() {
            let (x0, x1, tx) = place(x as i32, sw - 1);
            let upper = between(pixel(x0, y0), pixel(x1, y0), tx);
            let lower = between(pixel(x0, y1), pixel(x1, y1), tx);
            *slot = between(upper, lower, ty);
        }
    }
}

fn average(places: impl Iterator<Item = usize>, source: &[u32]) -> u32 {
    let (mut r, mut g, mut b, mut n) = (0, 0, 0, 0u32);
    for at in places {
        let p = source.get(at).copied().unwrap_or(0);
        r += p >> 16 & 255;
        g += p >> 8 & 255;
        b += p & 255;
        n += 1;
    }
    let n = n.max(1);
    rgb((r / n) << 16 | (g / n) << 8 | b / n)
}

/// One direction of a five-sample box blur. Edges repeat the last pixel.
fn soften(out: &mut [u32], source: &[u32], w: i32, h: i32, stride: i32) {
    for (i, slot) in out.iter_mut().enumerate() {
        let i = i as i32;
        let (position, last) = if stride == 1 { (i % w.max(1), w - 1) } else { (i / w.max(1), h - 1) };
        *slot = average((-2..=2).map(|k| {
            let offset = (position + k).max(0).min(last) - position;
            (i + offset * stride) as usize
        }), source);
    }
}

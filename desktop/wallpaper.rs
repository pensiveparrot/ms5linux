//! Backgrounds, and the blurred layer behind glass surfaces. All but two are
//! pictures. The left side stays calm for icons.
use crate::{
    gfx::{between, rgb, Canvas},
    picture,
    rt::{floor, unit},
    sky::{crescent, Place},
};

/// The numbers are part of saved settings, so new pictures go to the end.
pub const NAMES: [&str; 8] = ["Dragon", "Circle", "Phases", "Plain black", "Akane", "Tsukiyo", "Mikazuki", "Every hour"];
/// How the settings window lists them.
pub const ORDER: [usize; 8] = [5, 4, 6, HOURLY, 0, 1, 2, 3];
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

/// Each picture, and a small copy for the previews in Settings.
const PICTURES_OF: [Option<[&[u8]; 2]>; PICTURES] = [
    Some([include_bytes!("art/dragon.jpg"), include_bytes!("art/dragon-small.jpg")]),
    Some([include_bytes!("art/circle.jpg"), include_bytes!("art/circle-small.jpg")]),
    None,
    None,
    Some([include_bytes!("art/akane.jpg"), include_bytes!("art/akane-small.jpg")]),
    Some([include_bytes!("art/tsukiyo.jpg"), include_bytes!("art/tsukiyo-small.jpg")]),
    Some([include_bytes!("art/mikazuki.jpg"), include_bytes!("art/mikazuki-small.jpg")]),
];
const TSUKIYO: usize = 5;
/// Size of the picture in the welcome window.
pub const FACE: (i32, i32) = (440, 212);

/// Tsukiyo looks into the welcome window.
pub fn face(g: &mut Canvas, work: &mut [u32]) {
    if let Some(Some([file, _])) = PICTURES_OF.get(TSUKIYO) {
        let _ = picture::draw(g, file, work, (966.0, 132.0), 660.0);
    }
}

/// Paint a full layer. Cost is linear in the number of pixels.
pub fn paint(g: &mut Canvas, choice: usize, work: &mut [u32]) {
    // A preview is made from the small copy, which takes no time to read.
    let small = g.w <= THUMB.0;
    let file = PICTURES_OF.get(choice).copied().flatten().map_or(&[][..], |files| files[small as usize]);
    // Narrow screens lose a part of the calm left side.
    if picture::cover(g, file, work, (1.0, 0.3)).is_some() {
        return;
    }
    let (w, h) = (g.w as f32, g.h as f32);
    let scale = (w / 1280.0).max(h / 800.0);
    // Keep the artwork against the right edge and leave room for icons.
    let place = Place { x: w - 1280.0 * scale, y: (h - 800.0 * scale) * 0.6, scale };
    for y in 0..g.h {
        let Some(row) = g.row(y, 0, g.w) else { continue };
        for (x, p) in row.iter_mut().enumerate() {
            let v = (unit(x as f32 / w) * 8.0 + grain(x, y as usize)) as u32;
            *p = rgb((11 + v) << 16 | (10 + v / 2) << 8 | (12 + v / 2));
        }
    }
    if choice == 2 {
        // The month in one line.
        const FAINT: u32 = rgb(0x3a1820);
        for i in 0..9 {
            let at = place.at((272.0 + i as f32 * 92.0, 400.0));
            let radius = if i == 4 { 40.0 } else { 27.0 } * scale;
            g.ring(at.0, at.1, radius, 1.2 * scale, rgb(0x4a1f29));
            let (angle, phase) = if i <= 4 { (0.0, i as f32 / 4.0) } else { (3.14159, (8 - i) as f32 / 4.0) };
            crescent(g, at, radius, angle, phase, if i == 4 { rgb(0xa81f2f) } else { rgb(0x8a1c2b) });
        }
        let (a, b) = (place.at((60.0, 400.0)), place.at((1220.0, 400.0)));
        g.line(a, (a.0 + 160.0 * scale, a.1), 1.0 * scale, FAINT);
        g.line((b.0 - 160.0 * scale, b.1), b, 1.0 * scale, FAINT);
    }
}

/// Ordered dithering hides the steps in dark gradients.
pub fn grain(x: usize, y: usize) -> f32 {
    BAYER.get((y & 3) * 4 + (x & 3)).copied().unwrap_or(0) as f32 / 16.0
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

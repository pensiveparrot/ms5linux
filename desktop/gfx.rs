//! Software drawing into 32-bit pixels. Every operation clips to a rectangle,
//! and slices bound each row, so no drawing call can leave its buffer.
use crate::rt::{floor, limit, sqrt, unit};

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

pub const fn rect(x: i32, y: i32, w: i32, h: i32) -> Rect {
    Rect { x, y, w, h }
}

/// Square of pixels around a point, padded for soft edges.
pub fn floor_rect(center: (f32, f32), reach: f32) -> Rect {
    let side = (2.0 * reach) as i32 + 3;
    rect(floor(center.0 - reach) - 1, floor(center.1 - reach) - 1, side, side)
}

impl Rect {
    pub const EMPTY: Self = rect(0, 0, 0, 0);

    pub fn right(self) -> i32 {
        self.x + self.w
    }
    pub fn bottom(self) -> i32 {
        self.y + self.h
    }
    pub fn is_empty(self) -> bool {
        self.w <= 0 || self.h <= 0
    }
    pub fn area(self) -> i64 {
        if self.is_empty() { 0 } else { self.w as i64 * self.h as i64 }
    }
    pub fn has(self, x: i32, y: i32) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }
    pub fn and(self, other: Self) -> Self {
        let (x, y) = (self.x.max(other.x), self.y.max(other.y));
        rect(x, y, self.right().min(other.right()) - x, self.bottom().min(other.bottom()) - y)
    }
    pub fn covers(self, other: Self) -> bool {
        self.and(other) == other
    }
    pub fn union(self, other: Self) -> Self {
        if self.is_empty() {
            return other;
        }
        if other.is_empty() {
            return self;
        }
        let (x, y) = (self.x.min(other.x), self.y.min(other.y));
        rect(x, y, self.right().max(other.right()) - x, self.bottom().max(other.bottom()) - y)
    }
    pub fn grow(self, n: i32) -> Self {
        rect(self.x - n, self.y - n, self.w + 2 * n, self.h + 2 * n)
    }
    pub fn shrink(self, n: i32) -> Self {
        self.grow(-n)
    }
    pub fn shift(self, dx: i32, dy: i32) -> Self {
        rect(self.x + dx, self.y + dy, self.w, self.h)
    }
    pub fn center(self) -> (i32, i32) {
        (self.x + self.w / 2, self.y + self.h / 2)
    }
    /// Cut a strip from one side and return it. The rest keeps the remainder.
    pub fn cut_top(&mut self, n: i32) -> Self {
        let n = limit(n, 0, self.h.max(0));
        let strip = rect(self.x, self.y, self.w, n);
        self.y += n;
        self.h -= n;
        strip
    }
    pub fn cut_bottom(&mut self, n: i32) -> Self {
        let n = limit(n, 0, self.h.max(0));
        self.h -= n;
        rect(self.x, self.y + self.h, self.w, n)
    }
    pub fn cut_left(&mut self, n: i32) -> Self {
        let n = limit(n, 0, self.w.max(0));
        let strip = rect(self.x, self.y, n, self.h);
        self.x += n;
        self.w -= n;
        strip
    }
    pub fn cut_right(&mut self, n: i32) -> Self {
        let n = limit(n, 0, self.w.max(0));
        self.w -= n;
        rect(self.x + self.w, self.y, n, self.h)
    }
    /// A centered rectangle of the given size.
    pub fn middle(self, w: i32, h: i32) -> Self {
        rect(self.x + (self.w - w) / 2, self.y + (self.h - h) / 2, w, h)
    }
}

/// Colors carry alpha in the top byte. The screen ignores it.
pub const fn rgb(value: u32) -> u32 {
    0xff00_0000 | value
}
pub const fn rgba(value: u32, alpha: u32) -> u32 {
    (alpha << 24) | (value & 0xff_ffff)
}
pub fn fade(color: u32, alpha: u32) -> u32 {
    rgba(color, (color >> 24) * alpha / 255)
}

/// Blend each channel pair in one multiplication. Weight runs from 0 to 255.
pub fn blend(under: u32, over: u32, weight: u32) -> u32 {
    let w = weight + (weight >> 7);
    let low = (under & 0xff00ff) * (256 - w) + (over & 0xff00ff) * w;
    let mid = (under >> 8 & 0xff) * (256 - w) + (over >> 8 & 0xff) * w;
    0xff00_0000 | (low >> 8 & 0xff00ff) | (mid & 0xff00)
}

pub fn between(a: u32, b: u32, t: f32) -> u32 {
    let alpha = (a >> 24) as f32 + ((b >> 24) as f32 - (a >> 24) as f32) * unit(t);
    rgba(blend(a, b, (unit(t) * 255.0) as u32), alpha as u32)
}

pub struct Canvas<'a> {
    pub px: &'a mut [u32],
    pub w: i32,
    pub h: i32,
    pub clip: Rect,
}

/// Cached picture with straight alpha, one u32 per pixel.
#[derive(Clone, Copy)]
pub struct Sprite<'a> {
    pub px: &'a [u32],
    pub w: i32,
    pub h: i32,
}

pub fn sprite_size(px: &[u32], w: i32, h: i32) -> Sprite<'_> {
    Sprite { px, w, h }
}

pub type Point = (f32, f32);

impl<'a> Canvas<'a> {
    pub fn new(px: &'a mut [u32], w: i32, h: i32) -> Self {
        Self { px, w, h, clip: rect(0, 0, w, h) }
    }

    pub fn row(&mut self, y: i32, x0: i32, x1: i32) -> Option<&mut [u32]> {
        if y < 0 || y >= self.h || x0 < 0 || x1 > self.w || x0 >= x1 {
            return None;
        }
        let base = y as usize * self.w as usize;
        self.px.get_mut(base + x0 as usize..base + x1 as usize)
    }

    fn bounds(&self) -> Rect {
        self.clip.and(rect(0, 0, self.w, self.h))
    }

    pub fn dot(&mut self, x: i32, y: i32, color: u32, coverage: f32) {
        if self.clip.has(x, y) {
            let weight = ((color >> 24) as f32 * unit(coverage)) as u32;
            if let Some([p]) = self.row(y, x, x + 1) {
                *p = blend(*p, color, weight);
            }
        }
    }

    pub fn fill(&mut self, area: Rect, color: u32) {
        let r = area.and(self.bounds());
        let alpha = color >> 24;
        for y in r.y..r.bottom() {
            if let Some(row) = self.row(y, r.x, r.right()) {
                if alpha == 255 {
                    row.fill(color);
                } else {
                    for p in row {
                        *p = blend(*p, color, alpha);
                    }
                }
            }
        }
    }

    /// Call paint for every visible pixel and blend its color by coverage.
    pub fn shade(&mut self, area: Rect, mut paint: impl FnMut(i32, i32) -> (u32, f32)) {
        let r = area.and(self.bounds());
        for y in r.y..r.bottom() {
            if let Some(row) = self.row(y, r.x, r.right()) {
                for (x, p) in (r.x..).zip(row) {
                    let (color, coverage) = paint(x, y);
                    let weight = ((color >> 24) as f32 * coverage) as u32;
                    if weight != 0 {
                        *p = blend(*p, color, weight);
                    }
                }
            }
        }
    }

    pub fn gradient(&mut self, area: Rect, top: u32, bottom: u32) {
        let r = area.and(self.bounds());
        let span = (area.h - 1).max(1) as f32;
        for y in r.y..r.bottom() {
            let color = between(top, bottom, (y - area.y) as f32 / span);
            self.fill(rect(r.x, y, r.w, 1), color);
        }
    }

    /// Rounded box. The gradient runs from top to bottom.
    pub fn round(&mut self, area: Rect, radius: i32, top: u32, bottom: u32) {
        let r = area.and(self.bounds());
        let radius = radius.min(area.w / 2).min(area.h / 2).max(0);
        let span = (area.h - 1).max(1) as f32;
        for y in r.y..r.bottom() {
            let color = if top == bottom { top } else { between(top, bottom, (y - area.y) as f32 / span) };
            let edge = (y - area.y).min(area.bottom() - 1 - y);
            if edge >= radius {
                self.fill(rect(r.x, y, r.w, 1), color);
                continue;
            }
            let dy = radius as f32 - edge as f32 - 0.5;
            for side in 0..2 {
                for i in 0..radius {
                    let x = if side == 0 { area.x + i } else { area.right() - 1 - i };
                    let dx = radius as f32 - i as f32 - 0.5;
                    let cover = unit(radius as f32 + 0.5 - sqrt(dx * dx + dy * dy));
                    if cover > 0.0 {
                        self.dot(x, y, color, cover);
                    }
                }
            }
            self.fill(rect(area.x + radius, y, area.w - 2 * radius, 1).and(r), color);
        }
    }

    pub fn plate(&mut self, area: Rect, radius: i32, color: u32) {
        self.round(area, radius, color, color);
    }

    /// One-pixel rounded outline just inside the area.
    pub fn outline(&mut self, area: Rect, radius: i32, color: u32) {
        if area.is_empty() {
            return;
        }
        let radius = radius.min(area.w / 2).min(area.h / 2).max(0);
        let (long, tall) = (area.w - 2 * radius, area.h - 2 * radius);
        for (x, y, w, h) in [
            (area.x + radius, area.y, long, 1),
            (area.x + radius, area.bottom() - 1, long, 1),
            (area.x, area.y + radius, 1, tall),
            (area.right() - 1, area.y + radius, 1, tall),
        ] {
            self.fill(rect(x, y, w, h), color);
        }
        for j in 0..radius {
            for i in 0..radius {
                let dx = radius as f32 - i as f32 - 0.5;
                let dy = radius as f32 - j as f32 - 0.5;
                let d = sqrt(dx * dx + dy * dy) - (radius as f32 - 0.5);
                let cover = 1.0 - d.abs();
                if cover > 0.0 {
                    for (x, y) in [
                        (area.x + i, area.y + j),
                        (area.right() - 1 - i, area.y + j),
                        (area.x + i, area.bottom() - 1 - j),
                        (area.right() - 1 - i, area.bottom() - 1 - j),
                    ] {
                        self.dot(x, y, color, cover);
                    }
                }
            }
        }
    }

    /// Soft shadow outside a rounded box. Distances use the box edge.
    pub fn shadow(&mut self, area: Rect, spread: i32, alpha: u32, color: u32) {
        let outer = area.grow(spread);
        let core = area.shrink(6);
        let reach = spread.max(1) as f32;
        for strip in [
            rect(outer.x, outer.y, outer.w, core.y - outer.y),
            rect(outer.x, core.bottom(), outer.w, outer.bottom() - core.bottom()),
            rect(outer.x, core.y, core.x - outer.x, core.h),
            rect(core.right(), core.y, outer.right() - core.right(), core.h),
        ] {
            self.shade(strip, |x, y| {
                let dx = (area.x + 4 - x).max(x - area.right() + 5).max(0) as f32;
                let dy = (area.y + 4 - y).max(y - area.bottom() + 5).max(0) as f32;
                let d = if dx == 0.0 || dy == 0.0 { dx + dy } else { sqrt(dx * dx + dy * dy) };
                let t = unit(1.0 - d / (reach + 4.0));
                (rgba(color, alpha), t * t)
            });
        }
    }

    pub fn copy(&mut self, area: Rect, source: &[u32], stride: i32) {
        let r = area.and(self.bounds());
        for y in r.y..r.bottom() {
            let from = (y * stride + r.x) as usize;
            if let (Some(row), Some(line)) = (self.row(y, r.x, r.right()), source.get(from..from + r.w.max(0) as usize)) {
                for (p, q) in row.iter_mut().zip(line) {
                    *p = *q;
                }
            }
        }
    }

    /// Tint a same-size background layer. Used for the glass surfaces.
    pub fn glass(&mut self, area: Rect, source: &[u32], stride: i32, tint: u32) {
        let r = area.and(self.bounds());
        for y in r.y..r.bottom() {
            let from = (y * stride + r.x) as usize;
            if let (Some(row), Some(line)) = (self.row(y, r.x, r.right()), source.get(from..from + r.w.max(0) as usize)) {
                for (p, q) in row.iter_mut().zip(line) {
                    *p = blend(*q, tint, tint >> 24);
                }
            }
        }
    }

    /// Glass with rounded corners. Square off the bottom pair on request.
    fn glass_corners(&mut self, area: Rect, radius: i32, source: &[u32], tint: u32, bottom: bool) {
        let stride = self.w;
        let saved = self.clip;
        let mut middle = area;
        let top = middle.cut_top(radius);
        let foot = if bottom { middle.cut_bottom(radius) } else { rect(area.x, area.bottom(), area.w, 0) };
        self.glass(middle, source, stride, tint);
        for (strip, low) in [(top, false), (foot, true)] {
            self.glass(rect(strip.x + radius, strip.y, strip.w - 2 * radius, strip.h), source, stride, tint);
            for right in [false, true] {
                let corner = rect(if right { strip.right() - radius } else { strip.x }, strip.y, radius, strip.h);
                let center = (
                    if right { corner.x } else { corner.right() } as f32,
                    if low { corner.y } else { corner.bottom() } as f32,
                );
                self.shade(corner, |x, y| {
                    let (dx, dy) = (x as f32 + 0.5 - center.0, y as f32 + 0.5 - center.1);
                    let under = source.get((y * stride + x) as usize).copied().unwrap_or(0);
                    (blend(under, tint, tint >> 24), unit(radius as f32 + 0.5 - sqrt(dx * dx + dy * dy)))
                });
            }
        }
        self.clip = saved;
    }

    pub fn glass_top(&mut self, area: Rect, radius: i32, source: &[u32], tint: u32) {
        self.glass_corners(area, radius, source, tint, false);
    }

    pub fn glass_round(&mut self, area: Rect, radius: i32, source: &[u32], tint: u32) {
        self.glass_corners(area, radius, source, tint, true);
    }

    pub fn sprite(&mut self, x: i32, y: i32, image: Sprite, alpha: u32) {
        let r = rect(x, y, image.w, image.h).and(self.bounds());
        for line in r.y..r.bottom() {
            let from = ((line - y) * image.w + (r.x - x)) as usize;
            if let (Some(row), Some(source)) = (self.row(line, r.x, r.right()), image.px.get(from..from + r.w.max(0) as usize)) {
                for (p, q) in row.iter_mut().zip(source) {
                    let weight = (q >> 24) * alpha / 255;
                    if weight != 0 {
                        *p = blend(*p, *q, weight);
                    }
                }
            }
        }
    }

    /// Average whole source pixels into a smaller opaque thumbnail.
    pub fn thumbnail(&mut self, area: Rect, source: &[u32], stride: i32, from: Rect) {
        let r = area.and(self.bounds());
        let (w, h) = (area.w.max(1), area.h.max(1));
        for y in r.y..r.bottom() {
            let y0 = from.y + ((y - area.y) as i64 * from.h as i64 / h as i64) as i32;
            for x in r.x..r.right() {
                let x0 = from.x + ((x - area.x) as i64 * from.w as i64 / w as i64) as i32;
                let (mut red, mut green, mut blue, mut n) = (0, 0, 0, 0u32);
                for dy in 0..3 {
                    for dx in 0..3 {
                        let sx = x0 + dx * from.w / w / 3;
                        let sy = y0 + dy * from.h / h / 3;
                        if let Some(p) = source.get((sy * stride + sx) as usize) {
                            red += p >> 16 & 255;
                            green += p >> 8 & 255;
                            blue += p & 255;
                            n += 1;
                        }
                    }
                }
                let n = n.max(1);
                self.fill(rect(x, y, 1, 1), rgb((red / n) << 16 | (green / n) << 8 | blue / n));
            }
        }
    }

    /// Anti-aliased line with round ends.
    pub fn line(&mut self, a: Point, b: Point, width: f32, color: u32) {
        let pad = width / 2.0 + 1.0;
        let (x0, x1) = (floor(a.0.min(b.0) - pad), floor(a.0.max(b.0) + pad) + 1);
        let (y0, y1) = (floor(a.1.min(b.1) - pad), floor(a.1.max(b.1) + pad) + 1);
        self.shade(rect(x0, y0, x1 - x0, y1 - y0), |x, y| {
            let d = distance((x as f32 + 0.5, y as f32 + 0.5), a, b);
            (color, unit(width / 2.0 + 0.5 - d))
        });
    }

    pub fn disc(&mut self, x: f32, y: f32, radius: f32, color: u32) {
        self.line((x, y), (x, y), radius * 2.0, color);
    }

    pub fn ring(&mut self, x: f32, y: f32, radius: f32, width: f32, color: u32) {
        let pad = radius + width + 1.0;
        let (x0, y0) = (floor(x - pad), floor(y - pad));
        let side = (2.0 * pad) as i32 + 2;
        self.shade(rect(x0, y0, side, side), |px, py| {
            let (dx, dy) = (px as f32 + 0.5 - x, py as f32 + 0.5 - y);
            let d = (sqrt(dx * dx + dy * dy) - radius).abs();
            (color, unit(width / 2.0 + 0.5 - d))
        });
    }

    /// Fill closed outlines with the nonzero rule and exact edge coverage.
    /// The paint callback receives pixel coordinates.
    pub fn polygon(&mut self, outlines: &[&[Point]], mut paint: impl FnMut(i32, i32) -> u32) {
        let mut low = (f32::MAX, f32::MAX);
        let mut high = (f32::MIN, f32::MIN);
        for p in outlines.iter().copied().flatten() {
            low = (low.0.min(p.0), low.1.min(p.1));
            high = (high.0.max(p.0), high.1.max(p.1));
        }
        if low.0 > high.0 {
            return;
        }
        let area = rect(floor(low.0), floor(low.1), floor(high.0) - floor(low.0) + 2, floor(high.1) - floor(low.1) + 1);
        let r = area.and(self.bounds());
        // Accumulate signed area per column. A running sum gives coverage.
        let mut cells = [0i32; ROW];
        for y in r.y..r.bottom() {
            let used = (r.w.max(0) as usize + 2).min(ROW);
            if let Some(cells) = cells.get_mut(..used) {
                cells.fill(0);
                for outline in outlines {
                    let mut previous = outline.last().copied().unwrap_or_default();
                    for &point in *outline {
                        edge(cells, r.x, y as f32, previous, point);
                        previous = point;
                    }
                }
                let mut sum = 0;
                if let Some(row) = self.row(y, r.x, r.right()) {
                    for ((x, p), cell) in (r.x..).zip(row).zip(cells.iter()) {
                        sum += cell;
                        let cover = (sum.unsigned_abs() + 64).min(FULL as u32);
                        if cover > 256 {
                            let color = paint(x, y);
                            *p = blend(*p, color, (color >> 24) * cover / FULL as u32);
                        }
                    }
                }
            }
        }
    }
}

const ROW: usize = 4098;
/// Coverage of one whole pixel. Whole numbers add up the same in any order,
/// so a shape looks identical however the damage rectangles divide it.
const FULL: f32 = 65536.0;

/// Add one edge's coverage change to a single pixel row that starts at left.
fn edge(cells: &mut [i32], left: i32, y: f32, a: Point, b: Point) {
    let (sign, top, bottom) = if a.1 < b.1 { (FULL, a, b) } else { (-FULL, b, a) };
    let y0 = top.1.max(y);
    let y1 = bottom.1.min(y + 1.0);
    if y1 <= y0 {
        return;
    }
    let slope = (bottom.0 - top.0) / (bottom.1 - top.1);
    let (mut x0, mut x1) = (top.0 + (y0 - top.1) * slope, top.0 + (y1 - top.1) * slope);
    if x0 > x1 {
        core::mem::swap(&mut x0, &mut x1);
    }
    let height = sign * (y1 - y0);
    let (first, last) = (floor(x0), floor(x1));
    // Edges left of the row still cover everything to their right.
    let mut add = |index: i32, value: f32| {
        if let Some(cell) = cells.get_mut((index - left).max(0) as usize) {
            *cell += value as i32;
        }
    };
    if first == last {
        let middle = (x0 + x1) / 2.0 - first as f32;
        add(first, height * (1.0 - middle));
        add(first + 1, height * middle);
        return;
    }
    // The edge crosses several columns. Split its height evenly by distance.
    let per = height / (x1 - x0);
    let mut from = x0;
    for index in first..=last {
        let to = (index as f32 + 1.0).min(x1);
        let part = per * (to - from);
        let middle = (from + to) / 2.0 - index as f32;
        add(index, part * (1.0 - middle));
        add(index + 1, part * middle);
        from = to;
    }
}

pub fn distance(p: Point, a: Point, b: Point) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let length = dx * dx + dy * dy;
    let t = if length > 0.0 { unit(((p.0 - a.0) * dx + (p.1 - a.1) * dy) / length) } else { 0.0 };
    let (x, y) = (p.0 - a.0 - t * dx, p.1 - a.1 - t * dy);
    sqrt(x * x + y * y)
}

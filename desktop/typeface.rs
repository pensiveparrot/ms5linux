//! Text rendering. ASCII strokes are rasterized once per size into coverage
//! masks. Other scalars reuse the console bitmaps, traced as strokes so they
//! match the line weight at any size.
use crate::{
    font,
    gfx::{distance, rect, Canvas, Point, Rect},
    glyphs::{FIRST, GLYPHS},
    rt::{floor, mix, unit},
    utf8::{Decoder, Groups},
};

const SEGMENTS: usize = 220;

/// Straight pieces of one glyph in grid units.
struct Strokes {
    lines: [(Point, Point); SEGMENTS],
    used: usize,
}

impl Strokes {
    const NONE: Self = Self { lines: [((0.0, 0.0), (0.0, 0.0)); SEGMENTS], used: 0 };

    fn add(&mut self, a: Point, b: Point) {
        if let Some(slot) = self.lines.get_mut(self.used) {
            *slot = (a, b);
            self.used += 1;
        }
    }

    fn all(&self) -> &[(Point, Point)] {
        self.lines.get(..self.used).unwrap_or_default()
    }

    /// Follow one path of corners. Rounded corners become short chords.
    fn trace(&mut self, corners: &[(Point, f32)], closed: bool) {
        let count = corners.len();
        let at = |i: usize| corners.get(if count == 0 { 0 } else { i % count }).copied().unwrap_or_default();
        if count == 1 {
            return self.add(at(0).0, at(0).0);
        }
        // A rounded corner starts and ends part way along its two edges.
        let reach = |i: usize| {
            let (corner, radius) = at(i);
            if radius == 0.0 || (!closed && (i == 0 || i + 1 == count)) {
                return (corner, corner);
            }
            let toward = |other: (Point, f32), end: bool| {
                let gap = distance(corner, other.0, other.0).max(0.001);
                let share = if other.1 > 0.0 && !end { 0.5 } else { 1.0 };
                let t = (radius / gap).min(share);
                (mix(corner.0, other.0 .0, t), mix(corner.1, other.0 .1, t))
            };
            let before = i + count - 1;
            let ends = |j: usize| !closed && matches!(j % count.max(1), k if k == 0 || k + 1 == count);
            (toward(at(before), ends(before)), toward(at(i + 1), ends(i + 1)))
        };
        let mut pen = reach(0).1;
        let steps = if closed { count + 1 } else { count };
        for i in 1..steps {
            let (from, to) = reach(i % count.max(1));
            self.add(pen, from);
            pen = from;
            let corner = at(i).0;
            if from != to {
                // A cubic with its handles near the corner approximates an arc.
                const K: f32 = 0.58;
                let c1 = (mix(from.0, corner.0, K), mix(from.1, corner.1, K));
                let c2 = (mix(to.0, corner.0, K), mix(to.1, corner.1, K));
                for step in 1..=6 {
                    let t = step as f32 / 6.0;
                    let u = 1.0 - t;
                    let (a, b, c, d) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
                    let next = (
                        a * from.0 + b * c1.0 + c * c2.0 + d * to.0,
                        a * from.1 + b * c1.1 + c * c2.1 + d * to.1,
                    );
                    self.add(pen, next);
                    pen = next;
                }
            }
        }
    }

    fn parse(path: &str) -> Self {
        let mut strokes = Self::NONE;
        let mut corners = [((0.0, 0.0), 0.0); 16];
        let mut used = 0;
        for word in path.as_bytes().split(|&b| b == b' ').chain([&b"/"[..]]) {
            match word {
                b"" => {}
                b"/" | b"z" => {
                    if used != 0 {
                        strokes.trace(corners.get(..used).unwrap_or_default(), word == b"z");
                    }
                    used = 0;
                }
                _ => {
                    let mut numbers = word.split(|&b| b == b',' || b == b':').map(decimal);
                    let mut next = || numbers.next().unwrap_or(0.0);
                    let corner = ((next(), next()), next());
                    if let Some(slot) = corners.get_mut(used) {
                        *slot = corner;
                        used += 1;
                    }
                }
            }
        }
        strokes
    }

    /// Join neighboring dots of a bitmap. Diagonals connect only across gaps.
    fn bitmap(lit: impl Fn(i32, i32) -> bool, cols: i32, rows: i32, unit: f32, top: f32) -> Self {
        let mut strokes = Self::NONE;
        let at = |x: i32, y: i32| (x as f32 * unit, top + y as f32 * unit);
        for y in 0..rows {
            for x in 0..cols {
                if !lit(x, y) {
                    continue;
                }
                let mut joined = lit(x - 1, y) || lit(x, y - 1);
                for (dx, dy) in [(1, 0), (0, 1), (1, 1), (-1, 1)] {
                    let corner = dx != 0 && dy != 0;
                    if lit(x + dx, y + dy) && !(corner && (lit(x + dx, y) || lit(x, y + dy))) {
                        strokes.add(at(x, y), at(x + dx, y + dy));
                        joined = true;
                    }
                }
                if !joined {
                    strokes.add(at(x, y), at(x, y));
                }
            }
        }
        strokes
    }

    /// Scale converts stroke distances to pixels before applying the weight.
    fn coverage(&self, p: Point, half: f32, scale: f32) -> f32 {
        let mut near = f32::MAX;
        for &(a, b) in self.all() {
            near = near.min(distance(p, a, b));
        }
        unit(half + 0.5 - near * scale)
    }
}

/// Draw a path in the glyph notation, scaled from its own grid.
pub fn stroke(g: &mut Canvas, path: &str, x: f32, y: f32, scale: f32, width: f32, color: u32) {
    let strokes = Strokes::parse(path);
    let (mut low, mut high) = ((f32::MAX, f32::MAX), (f32::MIN, f32::MIN));
    for p in strokes.all().iter().flat_map(|&(a, b)| [a, b]) {
        low = (low.0.min(p.0), low.1.min(p.1));
        high = (high.0.max(p.0), high.1.max(p.1));
    }
    if low.0 > high.0 {
        return;
    }
    let pad = width / 2.0 + 1.5;
    let (left, top) = (floor(x + low.0 * scale - pad), floor(y + low.1 * scale - pad));
    let area = rect(left, top, floor(x + high.0 * scale + pad) - left + 1, floor(y + high.1 * scale + pad) - top + 1);
    g.shade(area, |px, py| {
        let p = ((px as f32 + 0.5 - x) / scale, (py as f32 + 0.5 - y) / scale);
        (color, strokes.coverage(p, width / 2.0, scale))
    });
}

fn decimal(word: &[u8]) -> f32 {
    let (negative, digits) = match word.split_first() {
        Some((b'-', rest)) => (true, rest),
        _ => (false, word),
    };
    let (mut value, mut place) = (0.0, 0.0);
    for &b in digits {
        if b == b'.' {
            place = 1.0;
        } else {
            let digit = b.wrapping_sub(b'0') as f32;
            if place == 0.0 {
                value = value * 10.0 + digit;
            } else {
                place /= 10.0;
                value += digit * place;
            }
        }
    }
    if negative { -value } else { value }
}

#[derive(Clone, Copy, Default)]
struct Mask {
    start: u32,
    w: u16,
    h: u16,
    left: i16,
    top: i16,
    advance: i16,
}

pub struct Face {
    scale: f32,
    half: f32,
    offset: f32,
    /// Distance between lines and from a line's top to its baseline.
    pub height: i32,
    pub ascent: i32,
    /// Fixed cell width, or zero for proportional spacing.
    pub cell: i32,
    masks: [Mask; GLYPHS.len()],
}

/// Coverage bytes shared by all faces.
pub struct Ink<'a> {
    pub bytes: &'a mut [u8],
    pub used: usize,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Align {
    Left,
    Center,
    Right,
}

impl Face {
    pub const NONE: Self = Self {
        scale: 1.0, half: 0.6, offset: 0.0, height: 18, ascent: 14, cell: 0,
        masks: [Mask { start: 0, w: 0, h: 0, left: 0, top: 0, advance: 0 }; GLYPHS.len()],
    };

    /// Weight is the stroke width in pixels. Bold strokes sit between pixels.
    pub fn build(&mut self, ink: &mut Ink, scale: f32, weight: f32, cell: i32) {
        self.scale = scale;
        self.half = weight / 2.0;
        self.offset = if weight >= 1.75 && weight < 2.5 { 0.5 } else { 0.0 };
        self.height = floor(18.0 * scale + 0.5);
        self.ascent = floor(14.0 * scale + 0.5);
        self.cell = cell;
        for ((advance, path), mask) in GLYPHS.iter().zip(self.masks.iter_mut()) {
            let strokes = Strokes::parse(path);
            let mut wide = *advance * scale;
            let mut squeeze = scale;
            if cell != 0 {
                // Narrow the few letters wider than a console cell.
                let room = cell as f32 - 2.0;
                if (advance - 3.0) * scale > room {
                    squeeze = room / (advance - 3.0);
                }
                wide = cell as f32;
            }
            let (mut low, mut high) = ((f32::MAX, f32::MAX), (f32::MIN, f32::MIN));
            for p in strokes.all().iter().flat_map(|&(a, b)| [a, b]) {
                low = (low.0.min(p.0), low.1.min(p.1));
                high = (high.0.max(p.0), high.1.max(p.1));
            }
            *mask = Mask { advance: floor(wide + self.offset + 0.5) as i16, ..Mask::default() };
            if low.0 > high.0 {
                continue;
            }
            // Center each glyph in a console cell. Elsewhere use a fixed bearing.
            let bearing = if cell != 0 {
                floor((cell as f32 - (high.0 - low.0) * squeeze - 1.0) / 2.0 + 0.4) as f32 - low.0 * squeeze
            } else {
                1.0
            };
            let pad = self.half + 1.0;
            let left = floor(low.0 * squeeze + bearing + self.offset - pad);
            let top = floor(low.1 * scale + self.offset - pad);
            let right = floor(high.0 * squeeze + bearing + self.offset + pad) + 2;
            let bottom = floor(high.1 * scale + self.offset + pad) + 2;
            let (w, h) = (right - left, bottom - top);
            let size = (w * h) as usize;
            let Some(out) = ink.bytes.get_mut(ink.used..ink.used + size) else {
                continue;
            };
            let mut placed = strokes;
            let used = placed.used;
            for (a, b) in placed.lines.get_mut(..used).unwrap_or_default() {
                for p in [a, b] {
                    *p = (p.0 * squeeze + bearing + self.offset, p.1 * scale + self.offset);
                }
            }
            for (i, byte) in out.iter_mut().enumerate() {
                let x = left + i as i32 % w.max(1);
                let y = top + i as i32 / w.max(1);
                *byte = (placed.coverage((x as f32, y as f32), self.half, 1.0) * 255.0) as u8;
            }
            *mask = Mask {
                start: ink.used as u32,
                w: w as u16,
                h: h as u16,
                left: left as i16,
                top: top as i16,
                advance: mask.advance,
            };
            ink.used += size;
        }
    }

    fn mask(&self, ch: char) -> Option<&Mask> {
        self.masks.get((ch as u32).wrapping_sub(FIRST as u32) as usize)
    }

    /// Cells follow the console rules: a whole group occupies one advance.
    pub fn advance(&self, ch: char) -> i32 {
        match self.mask(ch) {
            Some(mask) => mask.advance as i32,
            None if self.cell != 0 => self.cell,
            None => floor((if wide(font::glyph_id(ch)) { 13.0 } else { 9.0 }) * self.scale + 0.5),
        }
    }

    pub fn width(&self, text: &str) -> i32 {
        let mut groups = Groups::Empty;
        text.chars().filter(|&ch| groups.starts(ch)).map(|ch| self.advance(ch)).sum()
    }

    /// Longest prefix that fits, ending between groups.
    pub fn fit<'t>(&self, text: &'t str, room: i32) -> &'t str {
        let mut groups = Groups::Empty;
        let mut used = 0;
        let mut end = 0;
        for ch in text.chars() {
            if groups.starts(ch) {
                used += self.advance(ch);
                if used > room {
                    return text.get(..end).unwrap_or_default();
                }
            }
            end += ch.len_utf8();
        }
        text
    }

    /// Lines of frames, blocks and shades. They reach from edge to edge of
    /// their cell, so that those of neighbors meet.
    fn sign(&self, g: &mut Canvas, x: i32, y: i32, id: u16, color: u32) {
        let width = if self.cell != 0 { self.cell } else { floor(9.0 * self.scale + 0.5) };
        if let Some(crate::tty::Block::Shade(quarters)) = crate::tty::block(id) {
            return g.fill(rect(x, y, width, self.height), crate::gfx::fade(color, 64 * quarters as u32));
        }
        let thin = floor(1.25 * self.scale + 0.5).max(1);
        let mut pieces = [(0, 0, 0, 0); 8];
        let count = crate::tty::pieces(id, width, self.height, thin, &mut pieces);
        for &(left, top, wide, high) in pieces.iter().take(count) {
            g.fill(rect(x + left, y + top, wide, high), color);
        }
    }

    pub fn glyph(&self, g: &mut Canvas, ink: &Ink, x: i32, y: i32, id: u16, color: u32) {
        if (crate::tty::FIRST..=crate::tty::LAST).contains(&id) {
            return self.sign(g, x, y, id, color);
        }
        let baseline = y + self.ascent;
        if let Some(mask) = char::from_u32(id as u32).and_then(|ch| self.mask(ch)) {
            let area = rect(x + mask.left as i32, baseline - floor(10.0 * self.scale + 0.5) + mask.top as i32, mask.w as i32, mask.h as i32);
            let source = ink.bytes.get(mask.start as usize..).unwrap_or_default();
            let visible = area.and(g.clip);
            for line in visible.y..visible.bottom() {
                let from = ((line - area.y) * area.w + visible.x - area.x) as usize;
                let bytes = source.get(from..from + visible.w.max(0) as usize).unwrap_or_default();
                if let Some(row) = g.row(line, visible.x, visible.right()) {
                    for (p, &cover) in row.iter_mut().zip(bytes) {
                        if cover != 0 {
                            *p = crate::gfx::blend(*p, color, cover as u32 * (color >> 24) / 255);
                        }
                    }
                }
            }
            return;
        }
        // Trace a console bitmap. The 5 by 8 set spans the capital height.
        let (strokes, across) = if let Some(rows) = font::hangul::rows(id) {
            let lit = |x: i32, y: i32| (0..10).contains(&x) && rows.get(y as usize).is_some_and(|b| b >> (9 - x) & 1 != 0);
            (Strokes::bitmap(lit, 10, 16, 0.8, -1.0), 9.0 * 0.8)
        } else {
            let rows = font::rows(id);
            let lit = |x: i32, y: i32| (0..5).contains(&x) && rows.get(y as usize).is_some_and(|b| b >> (4 - x) & 1 != 0);
            (Strokes::bitmap(lit, 5, 8, 1.5, 0.6), 4.0 * 1.5)
        };
        let width = if self.cell != 0 { self.cell } else { floor((if wide(id) { 13.0 } else { 9.0 }) * self.scale + 0.5) };
        let squeeze = self.scale.min((width as f32 - 2.0) / across);
        let left = x as f32 + (width as f32 - across * squeeze) / 2.0 - 0.5;
        let top = (baseline - floor(10.0 * self.scale + 0.5)) as f32;
        let area = rect(x - 1, floor(top) - 3, width + 2, self.height + 4);
        g.shade(area, |px, py| {
            let p = ((px as f32 - left) / squeeze, (py as f32 - top) / self.scale);
            (color, strokes.coverage(p, self.half, squeeze))
        });
    }

    /// Draw one line and return the position after it.
    pub fn draw(&self, g: &mut Canvas, ink: &Ink, x: i32, y: i32, text: &str, color: u32) -> i32 {
        let mut groups = Groups::Empty;
        let mut pen = x;
        let mut pending: Option<(i32, u16)> = None;
        for ch in text.chars() {
            if groups.starts(ch) {
                if let Some((at, id)) = pending.replace((pen, font::glyph_id(ch))) {
                    self.glyph(g, ink, at, y, id, color);
                }
                pen += self.advance(ch);
                if pen > g.clip.right() + 64 {
                    break;
                }
            } else if let Some((_, id)) = &mut pending {
                *id = font::combine(*id, ch);
            }
        }
        if let Some((at, id)) = pending {
            self.glyph(g, ink, at, y, id, color);
        }
        pen
    }

    /// Fit one line in a box, centered vertically, with an ellipsis if cut.
    pub fn label(&self, g: &mut Canvas, ink: &Ink, area: Rect, text: &str, color: u32, align: Align) {
        if area.h * 2 <= self.height {
            return; // a cramped window has no room for this line
        }
        crate::sys::drawn(area, text);
        let y = area.y + (area.h - self.height) / 2;
        let full = self.width(text);
        if full <= area.w {
            let x = match align {
                Align::Left => area.x,
                Align::Center => area.x + (area.w - full) / 2,
                Align::Right => area.right() - full,
            };
            self.draw(g, ink, x, y, text, color);
        } else {
            let dots = "...";
            let part = self.fit(text, area.w - self.width(dots));
            let x = self.draw(g, ink, area.x, y, part, color);
            self.draw(g, ink, x, y, dots, color);
        }
    }
}

fn wide(id: u16) -> bool {
    font::hangul::rows(id).is_some()
}

/// Borrow bytes as text if they hold complete UTF-8.
pub fn text_of(bytes: &[u8]) -> &str {
    let mut decoder = Decoder::EMPTY;
    let sound = bytes.iter().all(|&b| decoder.feed(b).is_ok()) && decoder.complete();
    // The decoder accepts exactly the well-formed sequences.
    if sound { unsafe { core::str::from_utf8_unchecked(bytes) } } else { "" }
}

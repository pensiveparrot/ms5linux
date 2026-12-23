//! Draws JPEG pictures in the common baseline form. The decoder passes through
//! a file once and scales every row on the way, so it never holds the whole
//! picture, and its time grows only with the pixels of both sizes. Blocks that
//! cannot be seen are read without being computed, and nothing is read behind
//! the last visible row. A small copy is made of the means of the blocks.
use crate::gfx::{rgb, Canvas};

const MOST: usize = 8192;
/// Rows of the target that one row of the source can still change.
const OPEN: usize = 16;
/// Place of each stored frequency in its block.
const ORDER: [u8; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20, 13, 6, 7, 14, 21, 28,
    35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59, 52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];
/// What the fast transform leaves out of its results.
const PART: [f32; 8] = [1.0, 1.387_039_8, 1.306_563, 1.175_875_6, 1.0, 0.785_694_96, 0.541_196_1, 0.275_899_38];

/// Codes of one kind. Most are short, so the next nine bits usually tell both
/// the symbol and its length.
#[derive(Clone, Copy)]
struct Codes<'a> {
    quick: [u16; 512],
    /// For each length: the first code that is longer, and where symbols start.
    limits: [i32; 17],
    starts: [i32; 17],
    symbols: &'a [u8],
}

impl<'a> Codes<'a> {
    const NONE: Self = Self { quick: [0; 512], limits: [0; 17], starts: [0; 17], symbols: &[] };

    fn read(amounts: &[u8], symbols: &'a [u8]) -> Self {
        let mut codes = Self { symbols, ..Self::NONE };
        let (mut code, mut place) = (0i32, 0i32);
        let lengths = (1u32..17).zip(amounts);
        for ((length, &amount), (limit, start)) in lengths.zip(codes.limits.iter_mut().zip(&mut codes.starts).skip(1)) {
            *start = place - code;
            for _ in 0..amount {
                if length <= 9 {
                    let symbol = symbols.get(place as usize).copied().unwrap_or(0);
                    let first = (code << (9 - length)) as usize;
                    let fitting = codes.quick.iter_mut().skip(first).take(1 << (9 - length));
                    fitting.for_each(|slot| *slot = (length << 8) as u16 | u16::from(symbol));
                }
                (code, place) = (code + 1, place + 1);
            }
            *limit = code;
            code <<= 1;
        }
        codes
    }
}

/// Reads bits. Behind the end of the data follow zeros.
struct Bits<'a> {
    data: &'a [u8],
    at: usize,
    held: u64,
    count: u32,
}

impl Bits<'_> {
    fn fill(&mut self) {
        while self.count <= 48 {
            let byte = self.data.get(self.at).copied().unwrap_or(0);
            if byte == 255 {
                if self.data.get(self.at + 1) == Some(&0) {
                    self.at += 2;
                } else {
                    // A mark ends the data. Stay in front of it.
                    self.held <<= 8;
                    self.count += 8;
                    continue;
                }
            } else {
                self.at += 1;
            }
            self.held = self.held << 8 | u64::from(byte);
            self.count += 8;
        }
    }

    /// The next bits as a number, at most 16.
    fn peek(&self, size: u32) -> i32 {
        (self.held >> (self.count - size) & ((1 << size) - 1)) as i32
    }

    fn symbol(&mut self, codes: &Codes) -> u8 {
        self.fill();
        let known = codes.quick.get(self.peek(9) as usize).copied().unwrap_or(0);
        if known != 0 {
            self.count -= u32::from(known >> 8);
            return known as u8;
        }
        for (length, (limit, start)) in (0u32..17).zip(codes.limits.iter().zip(&codes.starts)).skip(10) {
            let code = self.peek(length);
            if code < *limit {
                self.count -= length;
                return codes.symbols.get((code + start) as usize).copied().unwrap_or(0);
            }
        }
        self.count -= 16;
        0
    }

    /// A number whose first bit tells its sign.
    fn number(&mut self, size: u32) -> i32 {
        if size == 0 {
            return 0;
        }
        self.fill();
        let value = self.peek(size.min(16));
        self.count -= size.min(16);
        if value >> (size.min(16) - 1) != 0 { value } else { value - (1 << size.min(16)) + 1 }
    }

    /// Leave out the bits of a number.
    fn skip(&mut self, size: u32) {
        self.fill();
        self.count -= size.min(16);
    }

    /// Continue behind the next mark.
    fn restart(&mut self) {
        (self.held, self.count) = (0, 0);
        while self.at + 1 < self.data.len() {
            let mark = self.data.get(self.at) == Some(&255) && self.data.get(self.at + 1).is_some_and(|b| (0xd0..0xd8).contains(b));
            self.at += if mark { 2 } else { 1 };
            if mark {
                break;
            }
        }
    }
}

#[derive(Clone, Copy)]
struct Part {
    id: u8,
    /// Blocks in one group, across and down.
    across: usize,
    down: usize,
    table: usize,
    codes: (usize, usize),
    before: i32,
}

fn word(data: &[u8], at: usize) -> usize {
    let byte = |at: usize| data.get(at).copied().map_or(0, usize::from);
    byte(at) << 8 | byte(at + 1)
}

/// Eight frequencies become eight values.
fn waves(v: [f32; 8]) -> [f32; 8] {
    let (a, b) = (v[0] + v[4], v[0] - v[4]);
    let c = v[2] + v[6];
    let d = (v[2] - v[6]) * 1.414_213_6 - c;
    let (even0, even1, even2, even3) = (a + c, b + d, b - d, a - c);
    let (e, f, g, h) = (v[5] + v[3], v[5] - v[3], v[1] + v[7], v[1] - v[7]);
    let odd7 = g + e;
    let turned = (f + h) * 1.847_759;
    let odd6 = turned - f * 2.613_126 - odd7;
    let odd5 = (g - e) * 1.414_213_6 - odd6;
    let odd4 = turned - h * 1.082_392_2 - odd5;
    [even0 + odd7, even1 + odd6, even2 + odd5, even3 + odd4, even3 - odd4, even2 - odd5, even1 - odd6, even0 - odd7]
}

fn turned(block: &[[f32; 8]; 8]) -> [[f32; 8]; 8] {
    let [a, b, c, d, e, f, g, h] = block;
    core::array::from_fn(|i| [a[i], b[i], c[i], d[i], e[i], f[i], g[i], h[i]])
}

/// Size of a picture.
pub fn size(file: &[u8]) -> Option<(usize, usize)> {
    let mut at = 2;
    while file.get(at) == Some(&255) {
        let kind = *file.get(at + 1)?;
        if matches!(kind, 0xc0..=0xc3) {
            return Some((word(file, at + 7), word(file, at + 5)));
        }
        at += 2 + word(file, at + 2);
    }
    None
}

/// Fill the canvas and cut off what does not fit. The focus tells which side
/// stays: zero for left or top, one for right or bottom.
pub fn cover(g: &mut Canvas, file: &[u8], work: &mut [u32], focus: (f32, f32)) -> Option<()> {
    let (w, h) = size(file)?;
    let scale = (g.w as f32 / w as f32).max(g.h as f32 / h as f32);
    let (wide, high) = (g.w as f32 / scale, g.h as f32 / scale);
    draw(g, file, work, ((w as f32 - wide) * focus.0, (h as f32 - high) * focus.1), wide)
}

/// Fill the canvas with the part of a picture that begins at a corner and has
/// this width. The workspace holds a few rows of both sizes.
pub fn draw(g: &mut Canvas, file: &[u8], work: &mut [u32], corner: (f32, f32), wide: f32) -> Option<()> {
    let mut steps = [[1.0f32; 64]; 4];
    let mut codes = [Codes::NONE; 8];
    let mut parts = [Part { id: 0, across: 1, down: 1, table: 0, codes: (0, 0), before: 0 }; 3];
    let (mut w, mut h, mut count, mut pause) = (0, 0, 0, 0);
    let mut at = 2;
    let start = loop {
        if file.get(at) != Some(&255) {
            return None;
        }
        let (kind, length) = (*file.get(at + 1)?, word(file, at + 2));
        let body = file.get(at + 4..at + 2 + length)?;
        at += 2 + length;
        match kind {
            0xdb => {
                let mut rest = body;
                while let Some((&head, values)) = rest.split_first() {
                    let bytes = 1 + usize::from(head >> 4);
                    let table = steps.get_mut(usize::from(head & 3))?;
                    for (i, &place) in ORDER.iter().enumerate() {
                        let value = if bytes == 1 { usize::from(*values.get(i)?) } else { word(values, i * 2) };
                        let parts = PART.get(usize::from(place / 8)).zip(PART.get(usize::from(place % 8)))?;
                        *table.get_mut(usize::from(place))? = value as f32 * parts.0 * parts.1 / 8.0;
                    }
                    rest = values.get(64 * bytes..)?;
                }
            }
            0xc4 => {
                let mut rest = body;
                while let Some((&head, values)) = rest.split_first() {
                    let amounts = values.get(..16)?;
                    let total = amounts.iter().fold(0, |n, b| n + usize::from(*b));
                    *codes.get_mut(usize::from(head >> 4 & 1) * 4 + usize::from(head & 3))? = Codes::read(amounts, values.get(16..16 + total)?);
                    rest = values.get(16 + total..)?;
                }
            }
            0xc0 | 0xc1 => {
                (h, w, count) = (word(body, 1), word(body, 3), usize::from(*body.get(5)?));
                if body.first() != Some(&8) || !matches!(count, 1 | 3) || !(1..=MOST).contains(&w) || !(1..=MOST).contains(&h) {
                    return None;
                }
                for (part, facts) in parts.iter_mut().take(count).zip(body.get(6..)?.chunks_exact(3)) {
                    let &[id, sizes, table] = facts else { return None };
                    let (across, down) = (usize::from(sizes >> 4), usize::from(sizes & 15));
                    if !matches!(across, 1 | 2) || !matches!(down, 1 | 2) {
                        return None;
                    }
                    *part = Part { id, across, down, table: usize::from(table & 3), ..*part };
                }
            }
            // Other forms store the picture in several passes.
            0xc2..=0xcf => return None,
            0xdd => pause = word(body, 0),
            0xda => {
                for facts in body.get(1..)?.chunks_exact(2).take(count) {
                    let &[id, tables] = facts else { return None };
                    parts.iter_mut().filter(|part| part.id == id).for_each(|part| part.codes = (usize::from(tables >> 4 & 3), 4 + usize::from(tables & 3)));
                }
                break at;
            }
            _ => {}
        }
    };
    if w == 0 {
        return None;
    }
    let parts = parts.get_mut(..count)?;
    let across = parts.iter().map(|part| part.across).max()?.max(1).min(2);
    let down = parts.iter().map(|part| part.down).max()?.max(1).min(2);
    let groups = w.div_ceil(8 * across);
    let stride = groups * 8 * across;
    let mut rows = Rows::new(g, work, stride, stride * 8 * down, corner, wide)?;
    let mut bits = Bits { data: file, at: start, held: 0, count: 0 };
    let mut left = pause;
    let (from, to) = rows.columns();
    // One pixel of a small copy covers a whole block, so its mean is enough.
    let fine = rows.scale > 0.17;
    let mut top = 0;
    while top < h {
        if rows.range(top).0 >= g.h {
            break; // nothing below can be seen
        }
        let hidden = rows.range(top + 8 * down - 1).1 < 0;
        if !hidden {
            // One byte of each pixel belongs to each part. Grey has no color.
            rows.strip.fill(if count == 1 { 0x80_8000 } else { 0 });
        }
        for group in 0..groups {
            if pause != 0 {
                if left == 0 {
                    bits.restart();
                    parts.iter_mut().for_each(|part| part.before = 0);
                    left = pause;
                }
                left -= 1;
            }
            let x = group * 8 * across;
            let seen = !hidden && x + 8 * across > from && x < to;
            for (shift, part) in [0, 8, 16].into_iter().zip(parts.iter_mut()) {
                let (table, first, others) = (steps.get(part.table)?, codes.get(part.codes.0)?, codes.get(part.codes.1)?);
                let columns = part.across.max(1);
                let wider = (across / columns, (down / part.down.max(1)).max(1));
                for block in 0..part.across * part.down {
                    let values = unpack(&mut bits, table, first, others, &mut part.before, fine && seen);
                    if seen {
                        rows.put((x + block % columns * 8, block / columns * 8), wider, shift, &values);
                    }
                }
            }
        }
        for row in 0..if hidden { 0 } else { (8 * down).min(h - top) } {
            rows.pass(g, row, top + row);
        }
        top += 8 * down;
    }
    rows.finish(g);
    Some(())
}

enum Block {
    /// All values are the same.
    Flat(f32),
    Full([[f32; 8]; 8]),
}

/// The next block of 64 values between 0 and 255, or only their mean.
fn unpack(bits: &mut Bits, table: &[f32; 64], first: &Codes, others: &Codes, before: &mut i32, fine: bool) -> Block {
    let size = bits.symbol(first).into();
    *before = before.wrapping_add(bits.number(size));
    let base = *before as f32 * table[0] + 128.5;
    let mut block = [[0.0f32; 8]; 8];
    let (mut at, mut flat) = (1usize, true);
    while at < 64 {
        let symbol = bits.symbol(others);
        let (zeros, size) = (usize::from(symbol >> 4), u32::from(symbol & 15));
        if size == 0 {
            if zeros != 15 {
                break;
            }
            at += 16;
            continue;
        }
        at += zeros;
        if !fine {
            bits.skip(size);
            at += 1;
            continue;
        }
        let value = bits.number(size) as f32;
        let place = ORDER.get(at).copied().map_or(0, usize::from);
        if let Some(slot) = block.get_mut(place / 8).and_then(|row| row.get_mut(place % 8)) {
            *slot = value * table.get(place).copied().unwrap_or(0.0);
            flat = false;
        }
        at += 1;
    }
    if flat {
        return Block::Flat(base);
    }
    block[0][0] = base;
    Block::Full(turned(&turned(&block).map(waves)).map(waves))
}

/// Scales rows of the source to rows of the target. Every pixel is a weighted
/// mean of the ones around its place.
struct Rows<'a> {
    strip: &'a mut [u32],
    /// One scaled row, and the sums of all rows that are not complete.
    line: &'a mut [u32],
    sums: &'a mut [u32],
    weights: [f32; OPEN],
    stride: usize,
    corner: (f32, f32),
    scale: f32,
    /// Distance at which a pixel has no more influence.
    reach: f32,
    done: i32,
}

impl<'a> Rows<'a> {
    fn new(g: &Canvas, work: &'a mut [u32], stride: usize, strip: usize, corner: (f32, f32), wide: f32) -> Option<Self> {
        let scale = g.w as f32 / wide;
        if scale > 6.0 {
            return None;
        }
        let (strip, rest) = work.split_at_mut_checked(strip)?;
        let (line, rest) = rest.split_at_mut_checked(g.w as usize * 3)?;
        let sums = rest.get_mut(..g.w as usize * 3 * OPEN)?;
        sums.fill(0);
        Some(Self { strip, line, sums, weights: [0.0; OPEN], stride, corner, scale, reach: (1.0 / scale).max(1.0), done: 0 })
    }

    /// Store one part of the pixels of a block.
    fn put(&mut self, place: (usize, usize), wider: (usize, usize), shift: u32, values: &Block) {
        let byte = |value: f32| (value.max(0.0).min(255.0) as u32) << shift;
        let (wide, high) = (wider.0.max(1), wider.1.max(1));
        for y in 0..8 * high {
            let start = (place.1 + y) * self.stride + place.0;
            let Some(target) = self.strip.get_mut(start..start + 8 * wide) else { continue };
            match values {
                Block::Flat(value) => {
                    let value = byte(*value);
                    target.iter_mut().for_each(|pixel| *pixel |= value);
                }
                Block::Full(values) => {
                    let Some(row) = values.get(y / high) else { continue };
                    for (pixels, value) in target.chunks_exact_mut(wide).zip(row) {
                        let value = byte(*value);
                        pixels.iter_mut().for_each(|pixel| *pixel |= value);
                    }
                }
            }
        }
    }

    /// The columns of the source that the target shows.
    fn columns(&self) -> (usize, usize) {
        let first = self.corner.0 - self.reach - 1.0;
        let last = self.corner.0 + (self.line.len() / 3) as f32 / self.scale + self.reach + 1.0;
        (first.max(0.0) as usize, last.max(0.0) as usize)
    }

    /// The rows of the target that a row of the source changes.
    fn range(&self, row: usize) -> (i32, i32) {
        let place = |at: f32| (at - self.corner.1 + 0.5) * self.scale - 0.5;
        (crate::rt::floor(place(row as f32 - self.reach)) + 1, crate::rt::floor(place(row as f32 + self.reach)))
    }

    fn pass(&mut self, g: &mut Canvas, row: usize, y: usize) {
        let (first, last) = self.range(y);
        self.complete(g, first);
        if last < 0 || first >= g.h {
            return;
        }
        let Some(source) = self.strip.get(row * self.stride..(row + 1) * self.stride) else { return };
        for (x, slots) in self.line.chunks_exact_mut(3).enumerate() {
            let center = (x as f32 + 0.5) / self.scale + self.corner.0 - 0.5;
            let from = crate::rt::floor(center - self.reach) + 1;
            let (mut a, mut b, mut c, mut total) = (0.0, 0.0, 0.0, 0.0f32);
            let near = source.iter().enumerate().skip(from.max(0) as usize).take((self.reach * 2.0) as usize + 1);
            for (at, &pixel) in near {
                let weight = 1.0 - (at as f32 - center).abs() / self.reach;
                if weight > 0.0 {
                    a += weight * (pixel & 255) as f32;
                    b += weight * (pixel >> 8 & 255) as f32;
                    c += weight * (pixel >> 16 & 255) as f32;
                    total += weight;
                }
            }
            let share = if total > 0.0 { 1.0 / total } else { 0.0 };
            for (slot, value) in slots.iter_mut().zip([a, b, c]) {
                *slot = (value * share).to_bits();
            }
        }
        let size = self.line.len();
        for target in first.max(0)..(last + 1).min(g.h) {
            let center = (target as f32 + 0.5) / self.scale + self.corner.1 - 0.5;
            let weight = 1.0 - (y as f32 - center).abs() / self.reach;
            let place = target as usize % OPEN;
            let (Some(sums), Some(total)) = (self.sums.get_mut(place * size..(place + 1) * size), self.weights.get_mut(place)) else { continue };
            if weight > 0.0 {
                *total += weight;
                for (sum, value) in sums.iter_mut().zip(self.line.iter()) {
                    *sum = (f32::from_bits(*sum) + f32::from_bits(*value) * weight).to_bits();
                }
            }
        }
    }

    /// Paint all rows before this one, which nothing changes any more.
    fn complete(&mut self, g: &mut Canvas, end: i32) {
        let size = self.line.len();
        while self.done < end.min(g.h) {
            let y = self.done;
            self.done += 1;
            let place = y as usize % OPEN;
            let Some(total) = self.weights.get_mut(place).map(core::mem::take).filter(|total| *total > 0.0) else { continue };
            let (Some(sums), Some(row)) = (self.sums.get_mut(place * size..(place + 1) * size), g.row(y, 0, g.w)) else { continue };
            for (x, (pixel, parts)) in row.iter_mut().zip(sums.chunks_exact_mut(3)).enumerate() {
                let &mut [light, blue, red] = parts else { continue };
                let [light, blue, red] = [light, blue, red].map(|part| f32::from_bits(part) / total);
                let (blue, red) = (blue - 128.0, red - 128.0);
                // A fixed pattern hides the steps of dark gradients.
                let grain = crate::wallpaper::grain(x, y as usize);
                let byte = |value: f32| (value + grain).max(0.0).min(255.0) as u32;
                *pixel = rgb(byte(light + 1.402 * red) << 16 | byte(light - 0.344_136 * blue - 0.714_136 * red) << 8 | byte(light + 1.772 * blue));
                parts.fill(0);
            }
        }
    }

    fn finish(&mut self, g: &mut Canvas) {
        self.complete(g, i32::MAX);
    }
}

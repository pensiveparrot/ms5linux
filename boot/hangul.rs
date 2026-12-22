//! Original 10 by 16 Hangul cells. Compose modern leading, vowel and trailing jamo.
const FIRST: u16 = 0xac00;
const LAST: u16 = 0xd7a3;
const FINALS: u16 = 28;

pub fn compose(base: u16, next: char) -> Option<u16> {
    match (base, next as u32) {
        (0x1100..=0x1112, 0x1161..=0x1175) => {
            Some(FIRST + ((base - 0x1100) * 21 + (next as u16 - 0x1161)) * FINALS)
        }
        (FIRST..=LAST, 0x11a8..=0x11c2) if (base - FIRST) % FINALS == 0 => {
            Some(base + (next as u16 - 0x11a7))
        }
        _ => None,
    }
}

// Five-bit rows in leading jamo order, including doubled consonants.
const INITIAL: [[u16; 5]; 19] = [
    [31, 1, 1, 1, 1], // ㄱ
    [27, 9, 9, 9, 9],
    [16, 16, 16, 16, 31],
    [31, 16, 16, 16, 31],
    [27, 18, 18, 18, 27],
    [31, 1, 31, 16, 31],
    [31, 17, 17, 17, 31],
    [17, 17, 31, 17, 31],
    [21, 21, 31, 21, 31],
    [4, 4, 10, 10, 17],
    [10, 10, 10, 21, 21],
    [14, 17, 17, 17, 14],
    [31, 4, 4, 10, 17],
    [31, 10, 10, 21, 21],
    [4, 31, 4, 10, 17],
    [31, 1, 31, 1, 1],
    [31, 16, 31, 16, 31],
    [31, 10, 10, 10, 31],
    [4, 31, 14, 17, 14],
];

// Trailing consonants reuse the leading forms. The empty component is 19.
const END: [(usize, usize); 28] = [
    (19, 19),
    (0, 19),
    (1, 19),
    (0, 9),
    (2, 19),
    (2, 12),
    (2, 18),
    (3, 19),
    (5, 19),
    (5, 0),
    (5, 6),
    (5, 7),
    (5, 9),
    (5, 16),
    (5, 17),
    (5, 18),
    (6, 19),
    (7, 19),
    (7, 9),
    (9, 19),
    (10, 19),
    (11, 19),
    (12, 19),
    (14, 19),
    (15, 19),
    (16, 19),
    (17, 19),
    (18, 19),
];

fn consonant(rows: &mut [u16], id: usize, shift: u32) {
    if let Some(shape) = INITIAL.get(id) {
        for (row, bits) in rows.iter_mut().zip(shape) {
            *row |= bits << shift;
        }
    }
}

pub fn rows(id: u16) -> Option<[u16; 16]> {
    let mut cell = [0; 16];
    let (lead, vowel, tail) = match id {
        FIRST..=LAST => {
            let n = (id - FIRST) as usize;
            (n / 588, (n / 28) % 21, n % 28)
        }
        0x1100..=0x1112 => {
            consonant(cell.get_mut(5..)?, (id - 0x1100) as usize, 2);
            return Some(cell);
        }
        0x1161..=0x1175 => (19, (id - 0x1161) as usize, 0),
        0x11a8..=0x11c2 => (19, 21, (id - 0x11a7) as usize),
        _ => return None,
    };
    let (left, right) = *END.get(tail)?;
    let bottom = cell.get_mut(if vowel == 21 { 5 } else { 11 }..)?;
    consonant(bottom, left, if right == 19 { 2 } else { 5 });
    consonant(bottom, right, 0);
    if vowel == 21 {
        return Some(cell);
    }

    // Mixed vowels put the horizontal stroke under the initial and the
    // vertical stroke on its right. Reserve the last five rows for finals.
    let top = if tail == 0 { 3 } else { 0 };
    let area = cell.get_mut(top..)?;
    let vertical = match vowel {
        0..=7 => Some(vowel),
        9 | 10 => Some(vowel - 9),
        14 | 15 => Some(vowel - 10),
        11 | 16 | 19 | 20 => Some(20),
        _ => None,
    };
    let horizontal = matches!(vowel, 8..=19);
    let side = vertical.is_some();
    consonant(
        area.get_mut(if horizontal { 0 } else { 2 }..)?,
        lead,
        if side { 5 } else { 2 },
    );
    if horizontal {
        let (bar, single, double) = if side {
            (0x3e0, 0x80, 0x140)
        } else {
            (0x1fe, 0x20, 0x48)
        };
        let down = matches!(vowel, 13..=17);
        let y = if down { 6 } else { 8 };
        *area.get_mut(y)? |= bar;
        if vowel < 18 {
            let tick = if matches!(vowel, 12 | 17) {
                double
            } else {
                single
            };
            for row in area.get_mut(if down { 7..9 } else { 6..8 })? {
                *row |= tick;
            }
        }
    }
    if let Some(v) = vertical {
        let (stem, tick) = match v {
            0 | 2 => (8, 6),
            1 | 3 => (10, 4),
            4 | 6 => (2, 12),
            5 | 7 => (5, 8),
            _ => (2, 0),
        };
        for (y, row) in area.iter_mut().take(10).enumerate() {
            let cross = if matches!(v, 2 | 3 | 6 | 7) {
                y == 3 || y == 6
            } else {
                y == 4
            };
            *row |= stem | if cross { tick } else { 0 };
        }
    }
    Some(cell)
}

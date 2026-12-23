//! Original 5-column bitmap alphabet. Each byte is one row, high row first.
//! The eighth row accommodates descenders. Entries follow printable ASCII order.
#[path = "hangul.rs"]
pub mod hangul;

pub const UNKNOWN: u16 = 130;

pub fn glyph_id(ch: char) -> u16 {
    match ch as u32 {
        0..=127 | 160..=255 | 0x386 | 0x388..=0x38a | 0x38c | 0x38e..=0x3a1 | 0x3a3..=0x3ce => {
            ch as u16
        }
        0x1100..=0x1112 | 0x1161..=0x1175 | 0x11a8..=0x11c2 | 0xac00..=0xd7a3 => ch as u16,
        // Lines of frames, blocks and shades. Whoever shows them draws them
        // from edge to edge of a cell and never asks for their rows here.
        0x2500..=0x2570 | 0x2574..=0x259f => ch as u16,
        0x20ac => 128,
        0x2028 => 0xb6, // a stored line break shows as a pilcrow
        // Signs without a picture of their own show as the nearest one that has.
        0x2018..=0x201b | 0x2032 => b'\'' as u16,
        0x201c..=0x201f | 0x2033 => b'"' as u16,
        0x2010..=0x2015 | 0x2212 => b'-' as u16,
        0x2022 | 0x2219 | 0x25cf | 0x25e6 => 0xb7,
        0x2039 | 0x2190 | 0x25c0 | 0x25c1 | 0x276e => b'<' as u16,
        0x203a | 0x2192 | 0x25b6 | 0x25b7 | 0x276f => b'>' as u16,
        0x2191 | 0x25b2 | 0x25b3 => b'^' as u16,
        0x2193 | 0x25bc | 0x25bd => b'v' as u16,
        0x2571 => b'/' as u16,
        0x2572 => b'\\' as u16,
        0x2573 | 0x2715..=0x2718 => b'x' as u16,
        0x25c6 | 0x25c7 | 0x2605 | 0x2606 | 0x2731 => b'*' as u16,
        0x2026 => 133,
        0x2713 | 0x2714 => 134,
        _ => UNKNOWN,
    }
}

// Each triple locates a run of accented letters in Latin-1. Mark bytes
// are offsets from the start of the Combining Diacritical Marks block.
const ACCENTS: &[(u8, u8, &[u8])] = &[
    (b'A', 0xc0, &[0, 1, 2, 3, 8, 10]),
    (b'C', 0xc7, &[39]),
    (b'E', 0xc8, &[0, 1, 2, 8]),
    (b'I', 0xcc, &[0, 1, 2, 8]),
    (b'N', 0xd1, &[3]),
    (b'O', 0xd2, &[0, 1, 2, 3, 8]),
    (b'U', 0xd9, &[0, 1, 2, 8]),
    (b'Y', 0xdd, &[1]),
];

pub fn combine(base: u16, ch: char) -> u16 {
    if let Some(id) = hangul::compose(base, ch) {
        return id;
    }
    let mark = (ch as u32).wrapping_sub(0x300);
    if mark > 0x6f {
        return base;
    }
    if base > 255 {
        return GREEK_MARKS
            .iter()
            .find(|&&(letter, accent, _)| letter == base && accent == mark)
            .map_or(UNKNOWN, |&(_, _, composed)| composed);
    }
    let base = base as u8;
    if base == b'y' && mark == 8 {
        return 0xff;
    }
    for &(letter, start, marks) in ACCENTS {
        if base.to_ascii_uppercase() == letter {
            for (i, &m) in marks.iter().enumerate() {
                if mark == m as u32 {
                    return start.wrapping_add(i as u8).wrapping_add(base & 32).into();
                }
            }
        }
    }
    UNKNOWN
}

fn latin_letter(byte: u8) -> u64 {
    let upper = byte & !32;
    for &(letter, start, marks) in ACCENTS {
        let Some(&mark) = marks.get(upper.wrapping_sub(start) as usize) else {
            continue;
        };
        let top: u64 = match mark {
            0 => 0x0804,
            1 => 0x0204,
            2 => 0x040a,
            3 => 0x0d12,
            8 => 0x0a00,
            10 => 0x0e0a,
            _ => 0,
        };
        let body = if byte & 32 == 0 {
            match letter {
                b'A' => 0x0e111f111111,
                b'C' => return 0x0f1010100f040208,
                b'E' => 0x1f101e10101f,
                b'I' => 0x0e040404040e,
                b'N' => 0x111915131111,
                b'O' => 0x0e111111110e,
                b'U' => 0x11111111110e,
                _ => 0x11110a040404,
            }
        } else {
            if letter == b'C' {
                return 0x000f10100f040208;
            }
            // Lowercase ASCII minus the table's space offset equals the uppercase code.
            GLYPHS.get(letter as usize).copied().unwrap_or_default() & 0xffffffffffff
        };
        return (top << 48) | body;
    }
    0
}

// Modern Greek. Dialytika compose first in the two three-scalar forms.
const GREEK_MARKS: &[(u16, u32, u16)] = &[
    (0x391, 1, 0x386),
    (0x395, 1, 0x388),
    (0x397, 1, 0x389),
    (0x399, 1, 0x38a),
    (0x39f, 1, 0x38c),
    (0x3a5, 1, 0x38e),
    (0x3a9, 1, 0x38f),
    (0x399, 8, 0x3aa),
    (0x3a5, 8, 0x3ab),
    (0x3b1, 1, 0x3ac),
    (0x3b5, 1, 0x3ad),
    (0x3b7, 1, 0x3ae),
    (0x3b9, 1, 0x3af),
    (0x3bf, 1, 0x3cc),
    (0x3c5, 1, 0x3cd),
    (0x3c9, 1, 0x3ce),
    (0x3b9, 8, 0x3ca),
    (0x3c5, 8, 0x3cb),
    (0x3ca, 1, 0x390),
    (0x3cb, 1, 0x3b0),
];

// U+0391..U+03A9 followed by U+03B1..U+03C9. Uppercase has a gap at U+03A2.
const GREEK: [u64; 50] = [
    0x0e11111f11111100,
    0x1e11111e11111e00,
    0x1f10101010101000,
    0x04040a0a11111f00,
    0x1f10101e10101f00,
    0x1f01020408101f00,
    0x1111111f11111100,
    0x0e11111f11110e00,
    0x0e04040404040e00,
    0x1112141814121100,
    0x04040a0a11111100,
    0x111b151511111100,
    0x1119151311111100,
    0x1f00000e00001f00,
    0x0e11111111110e00,
    0x1f11111111111100,
    0x1e11111e10101000,
    0,
    0x1f10080408101f00,
    0x1f04040404040400,
    0x11110a0404040400,
    0x040e1515150e0400,
    0x11110a040a111100,
    0x1515150e04040400,
    0x0e111111110a1b00,
    0x00000d1212120d00,
    0x0c12121c12121c10,
    0x0000110a04040408,
    0x0e10080e11110e00,
    0x00000e100c100e00,
    0x1e02040810100e02,
    0x0000161911111101,
    0x040a111f110a0400,
    0x0000040404040200,
    0x0000121418141200,
    0x080404040a0a1100,
    0x0000121212161910,
    0x00001111120a0400,
    0x1e08040e10100e02,
    0x00000e1111110e00,
    0x00001f0a0a0a0900,
    0x00000e1111111e10,
    0x00000e1010100e02,
    0x00000f1212120c00,
    0x00001f0404040200,
    0x0000111111110e00,
    0x00000a1515150e04,
    0x0000110a04040a11,
    0x0000151515150e04,
    0x0000111115150a00,
];

fn greek(mut id: u16) -> u64 {
    let mut top = 0;
    for &(base, mark, composed) in GREEK_MARKS {
        if id == composed {
            id = base;
            top = if mark == 8 { 0x0a00 } else { 0x0204 };
            break;
        }
    }
    if matches!(id, 0x3ca | 0x3cb) {
        id = if id == 0x3ca { 0x3b9 } else { 0x3c5 };
        top = 0x040a;
    }
    let upper = id <= 0x3a9;
    let index = id.wrapping_sub(if upper { 0x391 } else { 0x3b1 - 25 });
    let body = GREEK.get(index as usize).copied().unwrap_or_default();
    if upper && top != 0 {
        // Move the seven capital rows down one pixel to leave a mark above.
        (top & 0xff00) << 48 | (body >> 8)
    } else {
        top << 48 | body
    }
}

pub fn rows(id: u16) -> [u8; 8] {
    if id > 255 {
        return greek(id).to_be_bytes();
    }
    let byte = id as u8;
    match byte {
        128 => 0x07081e081e080700,
        // Three points, and the mark for done.
        133 => 0x0000000000151500,
        134 => 0x0001010214080000,
        _ if id == UNKNOWN => 0x1f11151115111f00,
        160..=191 => SYMBOLS
            .get(byte.wrapping_sub(160) as usize)
            .copied()
            .unwrap_or_default(),
        0xc6 => 0x0f14141e14141700,
        0xd0 => 0x1c12111d11121c00,
        0xd7 => 0x00110a040a110000,
        0xd8 => 0x0f11131519111e00,
        0xde => 0x101e11111e101000,
        0xdf => 0x0c12121c11111600,
        0xe6 => 0x00001a051f141b00,
        0xf0 => 0x0a040a011f110e00,
        0xf7 => 0x0004001f00040000,
        0xf8 => 0x00000f1315191e00,
        0xfe => 0x10101e11111e1010,
        0xff => 0x0a001111110f010e,
        192..=254 => latin_letter(byte),
        _ => GLYPHS
            .get(byte.saturating_sub(32) as usize)
            .copied()
            .unwrap_or_default(),
    }
    .to_be_bytes()
}

// U+00A0 through U+00BF. Non-breaking space has no ink.
const SYMBOLS: [u64; 32] = [
    0,
    0x0400040404040400,
    0x040e1514150e0400,
    0x0609081e08081f00,
    0x00110e11110e1100,
    0x11110a1f041f0400,
    0x0404040004040400,
    0x0e100c1206010e00,
    0x0a00000000000000,
    0x0e111d151d110e00,
    0x0e121e001e000000,
    0x00050a140a050000,
    0x0000001f01010000,
    0x0000000e00000000,
    0x0e111d1915110e00,
    0x1f00000000000000,
    0x040a040000000000,
    0x0004041f04001f00,
    0x0c0204080e000000,
    0x0c0204020c000000,
    0x0204000000000000,
    0x0000111111191610,
    0x0f1d1d0d05050500,
    0x0000000400000000,
    0x000000000004020c,
    0x040c04040e000000,
    0x0c120c001e000000,
    0x00140a050a140000,
    0x101112040a170200,
    0x1011120409160700,
    0x180910040a170200,
    0x0400040810110e00,
];

const GLYPHS: [u64; 95] = [
    0,
    0x0404040404000400,
    0x0a0a0a0000000000,
    0x0a0a1f0a1f0a0a00,
    0x040f140e051e0400,
    0x1919020408131300,
    0x0c12140c15120d00,
    0x0404080000000000,
    0x0204080808040200,
    0x0804020202040800,
    0x0004150e15040000,
    0x0004041f04040000,
    0x0000000000040408,
    0x0000001f00000000,
    0x00000000000c0c00,
    0x0101020408101000,
    // Digits and punctuation
    0x0e11131519110e00,
    0x040c040404040e00,
    0x0e11010204081f00,
    0x1e01010e01011e00,
    0x02060a121f020200,
    0x1f10101e01011e00,
    0x0608101e11110e00,
    0x1f01020408080800,
    0x0e11110e11110e00,
    0x0e11110f01020c00,
    0x000c0c000c0c0000,
    0x000c0c0004040800,
    0x0204081008040200,
    0x00001f001f000000,
    0x0804020102040800,
    0x0e11010204000400,
    // Uppercase
    0x0e11171517100e00,
    0x0e11111f11111100,
    0x1e11111e11111e00,
    0x0f10101010100f00,
    0x1e11111111111e00,
    0x1f10101e10101f00,
    0x1f10101e10101000,
    0x0f10101711110f00,
    0x1111111f11111100,
    0x0e04040404040e00,
    0x0702020202120c00,
    0x1112141814121100,
    0x1010101010101f00,
    0x111b151511111100,
    0x1119151311111100,
    0x0e11111111110e00,
    0x1e11111e10101000,
    0x0e11111115120d00,
    0x1e11111e14121100,
    0x0f10100e01011e00,
    0x1f04040404040400,
    0x1111111111110e00,
    0x111111110a0a0400,
    0x1111111515150a00,
    0x11110a040a111100,
    0x11110a0404040400,
    0x1f01020408101f00,
    0x0e08080808080e00,
    0x1010080402010100,
    0x0e02020202020e00,
    0x040a110000000000,
    0x0000000000001f00,
    // Lowercase
    0x0804020000000000,
    0x00000e010f110f00,
    0x10101e1111111e00,
    0x00000f1010100f00,
    0x01010f1111110f00,
    0x00000e111f100e00,
    0x0609081c08080800,
    0x00000f11110f010e,
    0x10101e1111111100,
    0x04000c0404040e00,
    0x020006020202120c,
    0x1010121418141200,
    0x0c04040404040e00,
    0x00001a1515151500,
    0x00001e1111111100,
    0x00000e1111110e00,
    0x00001e11111e1010,
    0x00000f11110f0101,
    0x0000161910101000,
    0x00000f100e011e00,
    0x08081e0808090600,
    0x0000111111110f00,
    0x00001111110a0400,
    0x0000111115150a00,
    0x0000110a040a1100,
    0x00001111110f010e,
    0x00001f0204081f00,
    0x0304040804040300,
    0x0404040404040400,
    0x1804040204041800,
    0x0000000d12000000,
];

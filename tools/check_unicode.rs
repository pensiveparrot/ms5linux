//! Host check linked with the same freestanding toolchain as the guest.
//! A nonzero exit code identifies the failed decoder invariant.
#![no_std]
#![no_main]
#[path = "../boot/font.rs"]
mod font;
#[path = "../boot/text.rs"]
mod text;
#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    loop {}
}
#[no_mangle]
pub extern "win64" fn check() -> u32 {
    for n in 0..=0x10ffff {
        let Some(c) = char::from_u32(n) else { continue };
        let mut buf = [0; 4];
        let bytes = c.encode_utf8(&mut buf).as_bytes();
        if text::valid(bytes) == c.is_control() {
            return 1;
        }
        let mut d = text::Decoder::EMPTY;
        let mut value = None;
        for &b in bytes {
            if value.is_some() {
                return 2;
            }
            let Ok(result) = d.feed(b) else { return 3 };
            value = result;
        }
        if value != Some(c) || !d.complete() {
            return 4;
        }
    }
    // Two printable ASCII bytes or a single printable two-byte scalar.
    for n in 0..=65535u16 {
        let b = n.to_be_bytes();
        let expected = matches!(
            b,
            [32..=126, 32..=126] | [0xc2, 0xa0..=0xbf] | [0xc3..=0xdf, 0x80..=0xbf]
        );
        if text::valid(&b) != expected {
            return 5;
        }
    }
    for code in 160..=255u8 {
        let id = font::glyph_id(code as char);
        let glyph = font::rows(id);
        if id != u16::from(code)
            || glyph.iter().any(|&row| row > 31)
            || (glyph == [0; 8]) != (code == 160)
            || glyph == font::rows(font::UNKNOWN)
        {
            return 6;
        }
    }
    for case in include_bytes!(env!("MS5_ACCENTS")).chunks_exact(3) {
        let [expected, base, offset] = *case else {
            return 7;
        };
        let Some(mark) = char::from_u32(0x300 + offset as u32) else {
            return 8;
        };
        if font::combine(base.into(), mark) != u16::from(expected) {
            return 9;
        }
    }
    // Each record contains a scalar and its canonical decomposition, padded with zeros.
    for record in include_bytes!(env!("MS5_GREEK")).chunks_exact(8) {
        let mut id = 0;
        for word in record.chunks_exact(2).skip(1) {
            let [lo, hi] = *word else { return 12 };
            let scalar = u16::from_le_bytes([lo, hi]);
            if scalar == 0 {
                break;
            }
            let Some(ch) = char::from_u32(scalar.into()) else {
                return 13;
            };
            id = if id == 0 {
                font::glyph_id(ch)
            } else {
                font::combine(id, ch)
            };
        }
        let expected = u16::from_le_bytes([record[0], record[1]]);
        let glyph = font::rows(id);
        let Some(ch) = char::from_u32(expected.into()) else {
            return 13;
        };
        if id != expected
            || font::glyph_id(ch) != id
            || glyph == [0; 8]
            || glyph == font::rows(font::UNKNOWN)
            || glyph.iter().any(|&row| row > 31)
        {
            return 14;
        }
        for previous in 0x386..expected {
            if font::rows(previous) == glyph {
                return 15;
            }
        }
    }
    for (s, start) in [
        ("a\u{301}", 0),
        ("xA\u{30a}\u{301}", 1),
        ("a \u{301}", 2),
        ("ab\u{200d}c", 5),
        ("a\u{2764}\u{fe0f}", 1),
        ("a\u{1f44d}\u{1f3fd}", 1),
        ("a\u{1f469}\u{200d}\u{1f4bb}", 1),
        ("\u{1f1e6}\u{1f1e7}\u{1f1e8}", 8),
        ("\u{1f1e6}\u{1f1e7}\u{1f1e8}\u{1f1e9}", 8),
    ] {
        if text::last_group(s.as_bytes()) != Some(start) {
            return 10;
        }
    }
    for invalid in [b"".as_slice(), b"a\xff", b"a\n", b"x\xcc"] {
        if text::last_group(invalid).is_some() {
            return 11;
        }
    }
    0
}

//! Streaming UTF-8 validation shared by the UART, console and volume.
#[derive(Default)]
pub struct Decoder {
    remaining: u8,
    value: u32,
    minimum: u32,
}

impl Decoder {
    pub const EMPTY: Self = Self {
        remaining: 0,
        value: 0,
        minimum: 0,
    };

    pub fn complete(&self) -> bool {
        self.remaining == 0
    }

    pub fn feed(&mut self, byte: u8) -> Result<Option<char>, ()> {
        if self.remaining == 0 {
            let (remaining, mask, minimum) = match byte {
                0..=127 => return Ok(Some(byte as char)),
                0xc2..=0xdf => (1, 31, 0x80),
                0xe0..=0xef => (2, 15, 0x800),
                0xf0..=0xf4 => (3, 7, 0x10000),
                _ => return Err(()),
            };
            self.value = (byte & mask) as u32;
            self.minimum = minimum;
            self.remaining = remaining;
        } else {
            if byte & 0xc0 != 0x80 {
                self.remaining = 0;
                return Err(());
            }
            self.value = (self.value << 6) | (byte & 63) as u32;
            self.remaining -= 1;
            if self.complete() {
                if self.value < self.minimum {
                    return Err(());
                }
                return char::from_u32(self.value).map(Some).ok_or(());
            }
        }
        Ok(None)
    }
}

pub fn printable(ch: char) -> bool {
    matches!(ch as u32, 32..=126 | 160..=0x10ffff)
}

pub fn valid(bytes: &[u8]) -> bool {
    let mut decoder = Decoder::EMPTY;
    for &byte in bytes {
        match decoder.feed(byte) {
            Ok(None) => {}
            Ok(Some(ch)) if printable(ch) => {}
            _ => return false,
        }
    }
    decoder.complete()
}

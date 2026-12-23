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

/// First character of valid text.
pub fn first(bytes: &[u8]) -> Option<char> {
    let mut decoder = Decoder::EMPTY;
    bytes.iter().find_map(|&byte| decoder.feed(byte).ok().flatten())
}

pub fn printable(ch: char) -> bool {
    matches!(ch as u32, 32..=126 | 160..=0x10ffff)
}

// A bounded subset of grapheme rules for the one-cell console. State is
// carried across echo calls. Spaces isolate the prompt from leading marks.
#[derive(Clone, Copy, Default)]
pub enum Groups {
    #[default]
    Empty,
    Base,
    Leading,
    OpenSyllable,
    Regional,
    Emoji,
    Joined,
}

impl Groups {
    pub fn starts(&mut self, ch: char) -> bool {
        let code = ch as u32;
        if !printable(ch) || ch == ' ' {
            *self = Self::Empty;
            return true;
        }
        if !matches!(self, Self::Empty) && matches!(code, 0x300..=0x36f | 0xfe00..=0xfe0f) {
            if matches!(self, Self::Leading | Self::OpenSyllable) {
                *self = Self::Base;
            }
            return false;
        }
        if matches!(self, Self::Emoji | Self::Joined) {
            if matches!(code, 0x1f3fb..=0x1f3ff) {
                return false;
            }
            if code == 0x200d {
                *self = Self::Joined;
                return false;
            }
        }
        let previous = *self;
        match code {
            0x1100..=0x1112 => *self = Self::Leading,
            0x1161..=0x1175 if matches!(previous, Self::Leading) => {
                *self = Self::OpenSyllable;
                return false;
            }
            0xac00..=0xd7a3 if (code - 0xac00) % 28 == 0 => *self = Self::OpenSyllable,
            0x11a8..=0x11c2 if matches!(previous, Self::OpenSyllable) => {
                *self = Self::Base;
                return false;
            }
            0x1f1e6..=0x1f1ff if matches!(previous, Self::Regional) => {
                *self = Self::Base;
                return false;
            }
            0x1f1e6..=0x1f1ff => *self = Self::Regional,
            0x2600..=0x27bf | 0x1f300..=0x1faff => {
                *self = Self::Emoji;
                return !matches!(previous, Self::Joined);
            }
            _ => *self = Self::Base,
        }
        true
    }
}

pub fn last_group(bytes: &[u8]) -> Option<usize> {
    let mut decoder = Decoder::EMPTY;
    let mut groups = Groups::default();
    let mut last = None;
    for (i, &byte) in bytes.iter().enumerate() {
        if let Some(ch) = decoder.feed(byte).ok()? {
            if !printable(ch) {
                return None;
            }
            if groups.starts(ch) {
                last = Some(i.wrapping_add(1).wrapping_sub(ch.len_utf8()));
            }
        }
    }
    if decoder.complete() {
        last
    } else {
        None
    }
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

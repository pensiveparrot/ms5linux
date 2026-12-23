//! Fixed-capacity UTF-8 text with a caret and selection, and the clipboard.
//! Movement and deletion use the same character groups as the console.
use crate::{typeface::text_of, utf8};

pub const CAPACITY: usize = 256;

/// Text shared by every window. It can hold a whole document.
pub struct Clip {
    pub bytes: &'static mut [u8],
    used: usize,
}

impl Clip {
    pub const fn new() -> Self {
        Self { bytes: &mut [], used: 0 }
    }

    pub fn as_str(&self) -> &str {
        text_of(self.bytes.get(..self.used).unwrap_or_default())
    }

    /// Returns false and keeps the old contents if the text is too long.
    pub fn set(&mut self, text: &str) -> bool {
        let Some(room) = self.bytes.get_mut(..text.len()) else { return false };
        room.copy_from_slice(text.as_bytes());
        self.used = text.len();
        true
    }
}

pub fn line_start(bytes: &[u8], at: usize) -> usize {
    bytes.get(..at).unwrap_or_default().iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1)
}

pub fn line_end(bytes: &[u8], at: usize) -> usize {
    let rest = bytes.get(at..).unwrap_or_default();
    at + rest.iter().position(|&b| b == b'\n').unwrap_or(rest.len())
}

/// Start of the character group that ends at a position.
pub fn group_before(bytes: &[u8], at: usize) -> usize {
    let head = bytes.get(..at).unwrap_or_default();
    // Tabs and line breaks stand alone, and nothing joins across them.
    let start = head.iter().rposition(|b| *b < b' ').map_or(0, |i| i + 1);
    if at == start {
        return at.saturating_sub(1);
    }
    let line = head.get(start..).unwrap_or_default();
    start + utf8::last_group(line).unwrap_or_else(|| {
        line.iter().rposition(|b| b & 0xc0 != 0x80).unwrap_or(line.len().saturating_sub(1))
    })
}

/// End of the character group that starts at a position.
pub fn group_after(bytes: &[u8], at: usize) -> usize {
    let rest = bytes.get(at..).unwrap_or_default();
    let mut groups = utf8::Groups::default();
    let mut end = at;
    for ch in text_of(rest.get(..rest.len().min(256)).map_or(rest, whole)).chars() {
        let first = end == at;
        if !first && (ch < ' ' || groups.starts(ch)) {
            break;
        }
        if first {
            groups.starts(ch);
        }
        end += ch.len_utf8();
        if first && ch < ' ' {
            break;
        }
    }
    if end == at { (at + 1).min(bytes.len()) } else { end }
}

/// Drop an incomplete character from the end of a longer text.
pub fn whole(bytes: &[u8]) -> &[u8] {
    let start = bytes.iter().rposition(|b| b & 0xc0 != 0x80).unwrap_or(0);
    let last = bytes.get(start..).unwrap_or_default();
    let need = match last.first() {
        Some(0xc0..=0xdf) => 2,
        Some(0xe0..=0xef) => 3,
        Some(0xf0..) => 4,
        _ => 1,
    };
    if last.len() < need { bytes.get(..start).unwrap_or_default() } else { bytes }
}

#[derive(Clone, Copy)]
pub struct Text {
    bytes: [u8; CAPACITY],
    used: usize,
}

impl Text {
    pub const EMPTY: Self = Self { bytes: [0; CAPACITY], used: 0 };

    pub fn from(text: &str) -> Self {
        let mut out = Self::EMPTY;
        out.push(text);
        out
    }

    pub fn as_str(&self) -> &str {
        text_of(self.as_bytes())
    }

    pub fn as_bytes(&self) -> &[u8] {
        self.bytes.get(..self.used).unwrap_or_default()
    }

    pub fn is_empty(&self) -> bool {
        self.used == 0
    }

    pub fn clear(&mut self) {
        self.used = 0;
    }

    /// Append whole characters while they fit.
    pub fn push(&mut self, text: &str) -> &mut Self {
        for ch in text.chars() {
            let mut encoded = [0; 4];
            let piece = ch.encode_utf8(&mut encoded).as_bytes();
            let Some(slot) = self.bytes.get_mut(self.used..self.used + piece.len()) else {
                break;
            };
            for (out, &byte) in slot.iter_mut().zip(piece) {
                *out = byte;
            }
            self.used += piece.len();
        }
        self
    }

    pub fn number(&mut self, value: u64) -> &mut Self {
        let mut digits = [0u8; 20];
        let mut rest = value;
        let mut first = digits.len();
        for (i, slot) in digits.iter_mut().enumerate().rev() {
            *slot = b'0' + (rest % 10) as u8;
            rest /= 10;
            first = i;
            if rest == 0 {
                break;
            }
        }
        self.push(text_of(digits.get(first..).unwrap_or_default()))
    }

    /// Thousands separators for amounts people compare.
    pub fn grouped(&mut self, value: u64) -> &mut Self {
        let mut place = 1u64;
        while place <= value / 1000 {
            place *= 1000;
        }
        self.number(value / place.max(1));
        while place > 1 {
            place /= 1000;
            let part = value / place.max(1) % 1000;
            self.push(",").push(if part < 10 { "00" } else if part < 100 { "0" } else { "" }).number(part);
        }
        self
    }

    /// Size of a file in the largest unit that keeps it readable.
    pub fn size(&mut self, bytes: u64) -> &mut Self {
        let mut unit = 1u64;
        for name in [" B", " KB", " MB", " GB"] {
            if bytes < unit * 1000 || name == " GB" {
                let whole = bytes / unit;
                self.grouped(whole);
                if whole < 10 && unit != 1 {
                    self.push(".").number(bytes % unit * 10 / unit);
                }
                self.push(name);
                break;
            }
            unit *= 1024;
        }
        self
    }

    /// Date and time of a file, or nothing if it has none.
    pub fn date(&mut self, seconds: u64) -> &mut Self {
        if seconds != 0 {
            let [year, month, day, hour, minute] = crate::date::fields(seconds);
            self.number(year).push("-").two(month).push("-").two(day).push("  ").two(hour).push(":").two(minute);
        }
        self
    }

    pub fn two(&mut self, value: u64) -> &mut Self {
        self.push(if value < 10 { "0" } else { "" }).number(value)
    }

    fn replace(&mut self, from: usize, to: usize, piece: &[u8]) -> bool {
        if to < from || to > self.used || self.used - (to - from) + piece.len() > CAPACITY {
            return false;
        }
        let mut next = [0; CAPACITY];
        let parts = [self.bytes.get(..from), Some(piece), self.bytes.get(to..self.used)];
        for (out, &byte) in next.iter_mut().zip(parts.into_iter().flatten().flatten()) {
            *out = byte;
        }
        self.used = self.used - (to - from) + piece.len();
        self.bytes = next;
        true
    }
}

/// Editable text. The anchor marks the other end of a selection.
#[derive(Clone, Copy)]
pub struct Editor {
    pub text: Text,
    pub caret: usize,
    pub anchor: usize,
    /// Largest accepted size in bytes.
    pub limit: usize,
    /// Hangul syllable still being composed before the caret.
    pub composing: u16,
}

impl Editor {
    pub const fn new(limit: usize) -> Self {
        Self { text: Text::EMPTY, caret: 0, anchor: 0, limit, composing: 0 }
    }

    pub fn set(&mut self, text: &str) {
        self.text = Text::from(text);
        self.caret = self.text.used;
        self.anchor = self.caret;
        self.composing = 0;
    }

    pub fn selection(&self) -> (usize, usize) {
        (self.caret.min(self.anchor), self.caret.max(self.anchor))
    }

    pub fn selected(&self) -> &str {
        let (from, to) = self.selection();
        self.text.as_str().get(from..to).unwrap_or_default()
    }

    /// Replace the selection. A result over the limit leaves everything as is.
    pub fn insert(&mut self, piece: &str) -> bool {
        let (from, to) = self.selection();
        let before = self.text;
        if !self.text.replace(from, to, piece.as_bytes()) || self.text.as_bytes().len() > self.limit {
            self.text = before;
            return false;
        }
        self.caret = from + piece.len();
        self.anchor = self.caret;
        self.composing = 0;
        true
    }

    pub fn go(&mut self, to: usize, extend: bool) {
        self.caret = to.min(self.text.used);
        if !extend {
            self.anchor = self.caret;
        }
        self.composing = 0;
    }

    pub fn left(&mut self, extend: bool) {
        let to = if !extend && self.caret != self.anchor { self.selection().0 } else { group_before(self.text.as_bytes(), self.caret) };
        self.go(to, extend);
    }

    pub fn right(&mut self, extend: bool) {
        let to = if !extend && self.caret != self.anchor { self.selection().1 } else { group_after(self.text.as_bytes(), self.caret) };
        self.go(to, extend);
    }

    pub fn home(&mut self, extend: bool) {
        self.go(line_start(self.text.as_bytes(), self.caret), extend);
    }

    pub fn end(&mut self, extend: bool) {
        self.go(line_end(self.text.as_bytes(), self.caret), extend);
    }

    pub fn select_all(&mut self) {
        self.anchor = 0;
        self.caret = self.text.used;
        self.composing = 0;
    }

    pub fn erase(&mut self, forward: bool) -> bool {
        if self.caret == self.anchor {
            let bytes = self.text.as_bytes();
            self.anchor = if forward { group_after(bytes, self.caret) } else { group_before(bytes, self.caret) };
        }
        self.caret != self.anchor && self.insert("")
    }

    /// Two-set Korean input. A key can finish one syllable and start another.
    pub fn compose(&mut self, key: u8) -> bool {
        let old = if self.caret == self.anchor { self.composing } else { 0 };
        let Some((fixed, next)) = crate::korean::step(old, key) else {
            return false;
        };
        let mut bytes = [0; 6];
        let Some(piece) = crate::korean::encode(fixed, next, &mut bytes) else {
            return false;
        };
        if old != 0 {
            self.anchor = self.caret.saturating_sub(3);
        }
        let done = self.insert(text_of(piece));
        self.composing = if done { next } else { 0 };
        if !done {
            self.anchor = self.caret;
        }
        done
    }
}

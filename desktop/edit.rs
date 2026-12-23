//! Fixed-capacity UTF-8 text with a caret and selection. Movement and
//! deletion use the same character groups as the console line editor.
use crate::{typeface::text_of, utf8};

/// Internal newlines are one byte. Files hold U+2028, which takes three.
pub const CAPACITY: usize = 256;
const BREAK: &str = "\u{2028}";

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

    /// Bytes this text takes in a file.
    pub fn stored(&self) -> usize {
        self.used + 2 * self.as_bytes().iter().filter(|&&b| b == b'\n').count()
    }

    pub fn to_file(&self) -> Self {
        let mut out = Self::EMPTY;
        for ch in self.as_str().chars() {
            let mut one = [0; 4];
            out.push(if ch == '\n' { BREAK } else { ch.encode_utf8(&mut one) });
        }
        out
    }

    pub fn from_file(bytes: &[u8]) -> Self {
        let mut out = Self::EMPTY;
        for ch in text_of(bytes).chars() {
            let mut one = [0; 4];
            out.push(if ch == '\u{2028}' { "\n" } else { ch.encode_utf8(&mut one) });
        }
        out
    }
}

/// Editable text. The anchor marks the other end of a selection.
#[derive(Clone, Copy)]
pub struct Editor {
    pub text: Text,
    pub caret: usize,
    pub anchor: usize,
    /// Largest accepted size, counted as stored in a file.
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
        if !self.text.replace(from, to, piece.as_bytes()) || self.text.stored() > self.limit {
            self.text = before;
            return false;
        }
        self.caret = from + piece.len();
        self.anchor = self.caret;
        self.composing = 0;
        true
    }

    fn line_start(&self, at: usize) -> usize {
        let bytes = self.text.as_bytes().get(..at).unwrap_or_default();
        bytes.iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1)
    }

    fn line_end(&self, at: usize) -> usize {
        let bytes = self.text.as_bytes().get(at..).unwrap_or_default();
        at + bytes.iter().position(|&b| b == b'\n').unwrap_or(bytes.len())
    }

    pub fn before(&self, at: usize) -> usize {
        let start = self.line_start(at);
        if at == start {
            return at.saturating_sub(1);
        }
        let line = self.text.as_bytes().get(start..at).unwrap_or_default();
        start + utf8::last_group(line).unwrap_or(line.len().saturating_sub(1))
    }

    pub fn after(&self, at: usize) -> usize {
        let end = self.line_end(at);
        if at == end {
            return (at + 1).min(self.text.used);
        }
        // Walk back from the line end to the group that starts at the caret.
        let mut last = end;
        while last > at {
            let start = self.before(last);
            if start <= at {
                break;
            }
            last = start;
        }
        last
    }

    pub fn go(&mut self, to: usize, extend: bool) {
        self.caret = to.min(self.text.used);
        if !extend {
            self.anchor = self.caret;
        }
        self.composing = 0;
    }

    pub fn left(&mut self, extend: bool) {
        let to = if !extend && self.caret != self.anchor { self.selection().0 } else { self.before(self.caret) };
        self.go(to, extend);
    }

    pub fn right(&mut self, extend: bool) {
        let to = if !extend && self.caret != self.anchor { self.selection().1 } else { self.after(self.caret) };
        self.go(to, extend);
    }

    pub fn home(&mut self, extend: bool) {
        self.go(self.line_start(self.caret), extend);
    }

    pub fn end(&mut self, extend: bool) {
        self.go(self.line_end(self.caret), extend);
    }

    pub fn select_all(&mut self) {
        self.anchor = 0;
        self.caret = self.text.used;
        self.composing = 0;
    }

    pub fn erase(&mut self, forward: bool) -> bool {
        if self.caret == self.anchor {
            self.anchor = if forward { self.after(self.caret) } else { self.before(self.caret) };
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

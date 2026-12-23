//! One large text: editing with undo, search and wrapped lines for display.
//! Everything lives in buffers handed over at startup, so a document of
//! several megabytes edits like a short one.
use crate::{
    edit::{group_after, group_before, line_end, line_start},
    gfx::{Canvas, Rect},
    search::Search,
    typeface::{Face, Ink},
    utf8::{printable, Decoder, Groups},
};

/// Space before the text for the header of a draft.
pub const HEAD: usize = 1024;
/// Bytes of a history record around its two texts.
const FRONT: usize = 20;
const EDGE: usize = 4;
/// Undo this record together with the one before it.
const JOINED: u32 = 1;

/// Edits in order. Undo walks back over them and redo forward again.
struct History {
    bytes: &'static mut [u8],
    end: usize,
    at: usize,
    saved: Option<usize>,
}

struct Edit {
    flags: u32,
    start: usize,
    removed: usize,
    inserted: usize,
    caret: usize,
}

fn read(bytes: &[u8], at: usize) -> usize {
    bytes.get(at..).and_then(<[u8]>::first_chunk).map_or(0, |b| u32::from_le_bytes(*b) as usize)
}

fn write(bytes: &mut [u8], at: usize, data: &[u8]) {
    for (slot, byte) in bytes.get_mut(at..).unwrap_or_default().iter_mut().zip(data) {
        *slot = *byte;
    }
}

/// Replace part of a text inside its buffer. Returns the new length.
fn splice(bytes: &mut [u8], used: usize, from: usize, to: usize, piece: &[u8]) -> Option<usize> {
    if from > to || to > used || used > bytes.len() || used - (to - from) + piece.len() > bytes.len() {
        return None;
    }
    let next = used - (to - from) + piece.len();
    // The ranges were checked above. They may overlap.
    unsafe {
        let base = bytes.as_mut_ptr();
        core::ptr::copy(base.add(to), base.add(from + piece.len()), used - to);
        core::ptr::copy_nonoverlapping(piece.as_ptr(), base.add(from), piece.len());
    }
    Some(next)
}

impl History {
    fn edit(&self, at: usize) -> Edit {
        let field = |index: usize| read(self.bytes, at + index * 4);
        Edit { flags: field(0) as u32, start: field(1), removed: field(2), inserted: field(3), caret: field(4) }
    }

    fn clear(&mut self) {
        (self.end, self.at, self.saved) = (0, 0, Some(0));
    }

    /// Returns false if the change is too large to be undone.
    fn add(&mut self, edit: Edit, removed: &[u8], inserted: &[u8], typing: bool) -> bool {
        self.end = self.at;
        if self.saved.is_some_and(|saved| saved > self.at) {
            self.saved = None;
        }
        if typing && self.at != 0 && self.saved != Some(self.at) && removed.is_empty() {
            // Extend the last record while the user keeps typing in one place.
            let size = read(self.bytes, self.at - EDGE);
            let start = self.at - size;
            let last = self.edit(start);
            if last.start + last.inserted == edit.start && self.at + inserted.len() <= self.bytes.len() {
                let size = size + inserted.len();
                write(self.bytes, start + 12, &((last.inserted + inserted.len()) as u32).to_le_bytes());
                write(self.bytes, self.at - EDGE, inserted);
                self.at = start + size;
                self.end = self.at;
                write(self.bytes, self.at - EDGE, &(size as u32).to_le_bytes());
                return true;
            }
        }
        let size = FRONT + removed.len() + inserted.len() + EDGE;
        if size > self.bytes.len() {
            (self.end, self.at, self.saved) = (0, 0, None);
            return false;
        }
        // Forget the oldest edits when the space runs out.
        let mut start = 0;
        while self.end - start + size > self.bytes.len() {
            let edit = self.edit(start);
            start += FRONT + edit.removed + edit.inserted + EDGE;
        }
        if start != 0 {
            splice(self.bytes, self.end, 0, start, b"");
            self.end -= start;
            self.at = self.end;
            self.saved = self.saved.and_then(|saved| saved.checked_sub(start));
        }
        let fields = [edit.flags, edit.start as u32, removed.len() as u32, inserted.len() as u32, edit.caret as u32];
        for (index, field) in fields.iter().enumerate() {
            write(self.bytes, self.at + index * 4, &field.to_le_bytes());
        }
        write(self.bytes, self.at + FRONT, removed);
        write(self.bytes, self.at + FRONT + removed.len(), inserted);
        self.at += size;
        self.end = self.at;
        write(self.bytes, self.at - EDGE, &(size as u32).to_le_bytes());
        true
    }
}

pub struct Document {
    bytes: &'static mut [u8],
    used: usize,
    pub caret: usize,
    pub anchor: usize,
    /// Hangul syllable still being composed before the caret.
    pub composing: u16,
    /// Changes with every edit.
    pub revision: u64,
    typing: bool,
    history: History,
    /// Where each displayed line starts. The first `head` entries count bytes
    /// from the beginning of the text. The others sit at the end of the table
    /// and count from the end of the text, so an edit leaves them alone.
    starts: &'static mut [u32],
    head: usize,
    lines: usize,
    /// Revision, width, font and text length that the lines belong to.
    laid: (u64, i32, i32),
    length: usize,
    /// Bytes at both ends of the text that did not change since then.
    same: (usize, usize),
}

/// What a file looked like before its text was normalized.
#[derive(Clone, Copy, PartialEq, Default)]
pub struct Format {
    /// Lines end in CR LF.
    pub crlf: bool,
    /// The file starts with a byte order mark.
    pub mark: bool,
}

const MARK: &[u8] = "\u{feff}".as_bytes();

impl Document {
    pub const fn new() -> Self {
        Self {
            bytes: &mut [],
            used: 0,
            caret: 0,
            anchor: 0,
            composing: 0,
            revision: 0,
            typing: false,
            history: History { bytes: &mut [], end: 0, at: 0, saved: Some(0) },
            starts: &mut [],
            head: 0,
            lines: 0,
            laid: (0, 0, 0),
            length: 0,
            same: (0, 0),
        }
    }

    pub fn equip(&mut self, bytes: &'static mut [u8], starts: &'static mut [u32], history: &'static mut [u8]) {
        self.bytes = bytes;
        self.starts = starts;
        self.history.bytes = history;
    }

    /// Largest text that fits.
    pub fn capacity(&self) -> usize {
        self.bytes.len().saturating_sub(HEAD)
    }

    pub fn as_bytes(&self) -> &[u8] {
        self.bytes.get(HEAD..HEAD + self.used).unwrap_or_default()
    }

    pub fn as_str(&self) -> &str {
        // Only checked text and whole characters ever enter the buffer.
        unsafe { core::str::from_utf8_unchecked(self.as_bytes()) }
    }

    pub fn len(&self) -> usize {
        self.used
    }

    /// Room for a file. Call `adopt` with its length afterwards.
    pub fn room(&mut self) -> &mut [u8] {
        self.bytes.get_mut(HEAD..).unwrap_or_default()
    }

    /// The text with a header in front of it, ready to be saved.
    pub fn with_header(&mut self, header: &[u8]) -> &mut [u8] {
        let start = HEAD.saturating_sub(header.len());
        write(self.bytes, start, header);
        self.bytes.get_mut(start..HEAD + self.used).unwrap_or_default()
    }

    /// Start with text placed in `room`, without its first bytes. Returns None
    /// if it is not text.
    pub fn adopt(&mut self, length: usize, skip: usize) -> Option<Format> {
        let mut format = Format::default();
        let text = self.bytes.get_mut(HEAD..)?;
        let mut used = splice(text, length.min(text.len()), 0, skip, b"")?;
        if text.get(..used)?.starts_with(MARK) {
            format.mark = true;
            used = splice(text, used, 0, MARK.len(), b"")?;
        }
        if !plain(text.get(..used)?) {
            return None;
        }
        // Keep single carriage returns, but drop them where every line has one.
        let breaks = text.get(..used)?.iter().filter(|&&b| b == b'\n').count();
        let pairs = text.get(..used)?.windows(2).filter(|w| matches!(w, [b'\r', b'\n'])).count();
        if breaks != 0 && breaks == pairs {
            format.crlf = true;
            let mut to = 0;
            for from in 0..used {
                let byte = text.get(from).copied().unwrap_or(0);
                if byte == b'\r' && text.get(from + 1) == Some(&b'\n') {
                    continue;
                }
                if let Some(slot) = text.get_mut(to) {
                    *slot = byte;
                    to += 1;
                }
            }
            used = to;
        }
        self.used = used;
        (self.caret, self.anchor, self.composing, self.typing) = (0, 0, 0, false);
        self.revision += 1;
        self.forget_lines();
        self.history.clear();
        Some(format)
    }

    pub fn set(&mut self, text: &str) {
        let size = text.len().min(self.capacity());
        write(self.bytes, HEAD, text.as_bytes());
        self.adopt(size, 0);
    }

    pub fn dirty(&self) -> bool {
        self.history.saved != Some(self.history.at)
    }

    pub fn mark_saved(&mut self) {
        self.history.saved = Some(self.history.at);
        self.typing = false;
    }

    /// Recovered text has no saved state to return to.
    pub fn mark_unsaved(&mut self) {
        self.history.saved = None;
    }

    // --- Changes ---------------------------------------------------------

    pub fn selection(&self) -> (usize, usize) {
        (self.caret.min(self.anchor), self.caret.max(self.anchor))
    }

    pub fn selected(&self) -> &str {
        let (from, to) = self.selection();
        self.as_str().get(from..to).unwrap_or_default()
    }

    fn replace(&mut self, from: usize, to: usize, piece: &str, typing: bool, joined: bool) -> bool {
        if self.used - (to - from) + piece.len() > self.capacity() {
            return false;
        }
        let edit = Edit { flags: if joined { JOINED } else { 0 }, start: from, removed: 0, inserted: 0, caret: self.caret };
        let removed = self.bytes.get(HEAD + from..HEAD + to).unwrap_or_default();
        self.history.add(edit, removed, piece.as_bytes(), typing && self.typing);
        let text = self.bytes.get_mut(HEAD..).unwrap_or_default();
        let Some(used) = splice(text, self.used, from, to, piece.as_bytes()) else { return false };
        self.used = used;
        self.touched(from, from + piece.len());
        self.caret = from + piece.len();
        self.anchor = self.caret;
        self.composing = 0;
        self.typing = typing;
        self.revision += 1;
        true
    }

    /// Replace the selection. A text over the limit changes nothing.
    pub fn insert(&mut self, piece: &str, typing: bool) -> bool {
        let (from, to) = self.selection();
        self.replace(from, to, piece, typing, false)
    }

    pub fn erase(&mut self, forward: bool, word: bool) {
        if self.caret == self.anchor {
            self.anchor = match (forward, word) {
                (true, false) => group_after(self.as_bytes(), self.caret),
                (false, false) => group_before(self.as_bytes(), self.caret),
                (_, true) => self.word_edge(self.caret, forward),
            };
        }
        if self.caret != self.anchor {
            self.insert("", false);
        }
    }

    /// Two-set Korean input. A key can finish one syllable and start another.
    pub fn compose(&mut self, key: u8) -> bool {
        let old = if self.caret == self.anchor { self.composing } else { 0 };
        let Some((fixed, next)) = crate::korean::step(old, key) else { return false };
        let mut bytes = [0; 6];
        let Some(piece) = crate::korean::encode(fixed, next, &mut bytes) else { return false };
        if old != 0 {
            self.anchor = self.caret.saturating_sub(3);
        }
        let done = self.insert(crate::typeface::text_of(piece), false);
        self.composing = if done { next } else { 0 };
        if !done {
            self.anchor = self.caret;
        }
        done
    }

    pub fn can_undo(&self) -> bool {
        self.history.at != 0
    }

    pub fn can_redo(&self) -> bool {
        self.history.at < self.history.end
    }

    pub fn undo(&mut self) {
        while self.history.at != 0 {
            let start = self.history.at - read(self.history.bytes, self.history.at - EDGE);
            let edit = self.history.edit(start);
            let first = start + FRONT;
            let removed = self.history.bytes.get(first..first + edit.removed).unwrap_or_default();
            let text = self.bytes.get_mut(HEAD..).unwrap_or_default();
            if let Some(used) = splice(text, self.used, edit.start, edit.start + edit.inserted, removed) {
                self.used = used;
                self.touched(edit.start, edit.start + edit.removed);
            }
            self.history.at = start;
            self.revision += 1;
            self.go(edit.caret, false);
            if edit.flags & JOINED == 0 {
                break;
            }
        }
    }

    pub fn redo(&mut self) {
        while self.history.at < self.history.end {
            let edit = self.history.edit(self.history.at);
            let first = self.history.at + FRONT + edit.removed;
            let inserted = self.history.bytes.get(first..first + edit.inserted).unwrap_or_default();
            let text = self.bytes.get_mut(HEAD..).unwrap_or_default();
            if let Some(used) = splice(text, self.used, edit.start, edit.start + edit.removed, inserted) {
                self.used = used;
                self.touched(edit.start, edit.start + edit.inserted);
            }
            self.history.at = first + edit.inserted + EDGE;
            self.revision += 1;
            self.go(edit.start + edit.inserted, false);
            if self.history.at >= self.history.end || self.history.edit(self.history.at).flags & JOINED == 0 {
                break;
            }
        }
    }

    // --- Movement --------------------------------------------------------

    pub fn go(&mut self, to: usize, extend: bool) {
        self.caret = to.min(self.used);
        if !extend {
            self.anchor = self.caret;
        }
        (self.composing, self.typing) = (0, false);
    }

    pub fn left(&mut self, extend: bool, word: bool) {
        let to = if !extend && self.caret != self.anchor {
            self.selection().0
        } else if word {
            self.word_edge(self.caret, false)
        } else {
            group_before(self.as_bytes(), self.caret)
        };
        self.go(to, extend);
    }

    pub fn right(&mut self, extend: bool, word: bool) {
        let to = if !extend && self.caret != self.anchor {
            self.selection().1
        } else if word {
            self.word_edge(self.caret, true)
        } else {
            group_after(self.as_bytes(), self.caret)
        };
        self.go(to, extend);
    }

    /// Start of the previous word or end of the next one.
    fn word_edge(&self, at: usize, forward: bool) -> usize {
        let bytes = self.as_bytes();
        let mut at = at;
        let ahead = |at: usize| if forward { bytes.get(at).copied() } else { at.checked_sub(1).and_then(|i| bytes.get(i).copied()) };
        let step = |at: usize| if forward { at + 1 } else { at - 1 };
        while ahead(at).is_some_and(|b| !in_word(b)) {
            at = step(at);
        }
        while ahead(at).is_some_and(in_word) {
            at = step(at);
        }
        at
    }

    pub fn select_word(&mut self, at: usize) {
        let bytes = self.as_bytes();
        let (mut from, mut to) = (at, at);
        while from > 0 && bytes.get(from - 1).copied().is_some_and(in_word) {
            from -= 1;
        }
        while bytes.get(to).copied().is_some_and(in_word) {
            to += 1;
        }
        (self.anchor, self.caret) = (from, to);
    }

    pub fn select_all(&mut self) {
        (self.anchor, self.caret, self.composing, self.typing) = (0, self.used, 0, false);
    }

    /// Line and column of the caret, counted from one.
    pub fn position(&self) -> (usize, usize) {
        let ahead = self.as_bytes().get(..self.caret).unwrap_or_default();
        let start = line_start(ahead, ahead.len());
        let row = 1 + ahead.iter().filter(|&&b| b == b'\n').count();
        let column = 1 + ahead.get(start..).unwrap_or_default().iter().filter(|&&b| b & 0xc0 != 0x80).count();
        (row, column)
    }

    // --- Search ----------------------------------------------------------

    /// Starts of all matches in order, also of those that overlap.
    fn matches<'a>(&'a self, query: &'a str, exact: bool) -> impl Iterator<Item = usize> + 'a {
        let mut search = Search::new(query.as_bytes(), exact);
        self.as_bytes().iter().enumerate().filter_map(move |(at, &byte)| {
            search.as_mut()?.feed(byte).then(|| at + 1 - query.len())
        })
    }

    /// Next match from a position, continuing at the other end.
    pub fn find(&self, from: usize, query: &str, exact: bool, forward: bool) -> Option<usize> {
        let (mut first, mut before, mut last) = (None, None, None);
        for at in self.matches(query, exact) {
            if at >= from && forward {
                return Some(at);
            }
            if at < from {
                before = Some(at);
            }
            first = first.or(Some(at));
            last = Some(at);
        }
        if forward { first } else { before.or(last) }
    }

    /// Number of matches and how many start at or before a position.
    pub fn count(&self, query: &str, exact: bool, upto: usize) -> (usize, usize) {
        let (mut all, mut before, mut next) = (0, 0, 0);
        for at in self.matches(query, exact) {
            if at >= next {
                all += 1;
                before += (at <= upto) as usize;
                next = at + query.len();
            }
        }
        (all, before)
    }

    /// Replace every match as one step. Returns the number of matches, or
    /// None if the result would be too long.
    pub fn replace_all(&mut self, query: &str, with: &str, exact: bool, scratch: &mut [u8]) -> Option<usize> {
        let (mut from, mut to, mut hits) = (0, 0, 0);
        let text = self.as_bytes();
        let mut put = |piece: &[u8]| {
            scratch.get_mut(to..to + piece.len())?.iter_mut().zip(piece).for_each(|(slot, byte)| *slot = *byte);
            to += piece.len();
            Some(())
        };
        for at in self.matches(query, exact) {
            if at >= from {
                put(text.get(from..at)?)?;
                put(with.as_bytes())?;
                from = at + query.len();
                hits += 1;
            }
        }
        put(text.get(from..)?)?;
        if hits == 0 {
            return Some(0);
        }
        let result = scratch.get(..to)?;
        // Record only the part between the first and the last difference.
        let old = self.as_bytes();
        let edge = |i: &usize| old.get(*i).is_none_or(|b| b & 0xc0 != 0x80) && result.get(*i).is_none_or(|b| b & 0xc0 != 0x80);
        let same = old.iter().zip(result).take_while(|(a, b)| a == b).count();
        let start = (0..=same).rev().find(edge).unwrap_or(0);
        let most = old.len().min(result.len()) - start;
        let tail = old.iter().rev().zip(result.iter().rev()).take(most).take_while(|(a, b)| a == b).count();
        let tail = (0..=tail).rev().find(|&n| old.get(old.len() - n).is_none_or(|b| b & 0xc0 != 0x80)).unwrap_or(0);
        let (end, caret) = (old.len() - tail, self.caret);
        // The scratch text is made of whole characters.
        let piece = unsafe { core::str::from_utf8_unchecked(result.get(start..to - tail)?) };
        if !self.replace(start, end, piece, false, false) {
            return None;
        }
        self.go(caret.min(self.used), false);
        while self.caret > 0 && self.as_bytes().get(self.caret).is_some_and(|b| b & 0xc0 == 0x80) {
            self.go(self.caret - 1, false);
        }
        Some(hits)
    }

    // --- Display ---------------------------------------------------------

    /// Lay out the whole text again next time.
    pub fn forget_lines(&mut self) {
        (self.head, self.lines, self.laid) = (0, 0, (0, 0, 0));
    }

    /// An edit put new text between these two places.
    fn touched(&mut self, from: usize, to: usize) {
        self.same = (self.same.0.min(from), self.same.1.min(self.used - to));
    }

    /// Entry of a line, from the beginning or the end of the text.
    fn entry(&self, row: usize) -> (usize, bool) {
        let front = row < self.head;
        let at = if front { row } else { self.starts.len() + row - self.lines };
        (self.starts.get(at).map_or(0, |&s| s as usize), front)
    }

    fn start(&self, row: usize) -> usize {
        let (bytes, front) = self.entry(row);
        if front { bytes } else { self.used - bytes }
    }

    /// Number of lines that start before a place, by a rule for their starts.
    fn rows(&self, before: impl Fn(usize) -> bool) -> usize {
        let (mut low, mut high) = (0, self.lines);
        while low < high {
            let middle = (low + high) / 2;
            if before(middle) { low = middle + 1 } else { high = middle }
        }
        low
    }

    /// Keep the lines of all paragraphs that no edit touched. Returns where
    /// the others start, where they end, and if a known line follows.
    fn reopen(&mut self) -> (usize, usize, bool) {
        let front = self.same.0.min(self.used);
        let tail = self.same.1.min(self.used - front);
        let first = line_start(self.as_bytes(), front);
        let stop = line_end(self.as_bytes(), self.used - tail);
        let follows = stop < self.used;
        let end = if follows { stop + 1 } else { self.used };
        // The starts of kept lines after the edit are known from the end.
        let length = self.length;
        let old = |doc: &Self, row: usize| {
            let (bytes, front) = doc.entry(row);
            if front { bytes } else { length - bytes }
        };
        let keep = self.rows(|row| old(self, row) < first);
        let rest = if follows { self.rows(|row| old(self, row) + (self.used - end) < length) } else { self.lines };
        let room = self.starts.len();
        for row in (rest..self.head).rev() {
            let bytes = (length - old(self, row)) as u32;
            if let Some(slot) = self.starts.get_mut(room + row - self.lines) {
                *slot = bytes;
            }
        }
        for row in self.head..keep {
            let bytes = old(self, row) as u32;
            if let Some(slot) = self.starts.get_mut(row) {
                *slot = bytes;
            }
        }
        (self.head, self.lines) = (keep, keep + self.lines - rest);
        (first, end, follows)
    }

    /// Wrap the text for a width. Repeated calls without changes are free, and
    /// after an edit only the paragraphs around it are measured again.
    pub fn wrap(&mut self, face: &Face, room: i32) -> usize {
        let state = (self.revision, room, face.height << 8 | face.cell);
        if self.laid == state {
            return self.lines;
        }
        let known = self.lines != 0 && (self.laid.1, self.laid.2) == (state.1, state.2);
        if !known {
            (self.head, self.lines) = (0, 0);
        }
        let (first, end, follows) = if known { self.reopen() } else { (0, self.used, false) };
        self.laid = state;
        (self.length, self.same) = (self.used, (usize::MAX, usize::MAX));
        // Lines after this part, and the space in front of them.
        let after = self.lines - self.head;
        let most = self.starts.len() - after;
        let tab = tab_width(face);
        let mut widths = [0; 128];
        for (code, width) in widths.iter_mut().enumerate() {
            *width = face.advance(code as u8 as char);
        }
        let text = self.bytes.get(HEAD..HEAD + end).unwrap_or_default();
        let starts = self.starts.get_mut(..most).unwrap_or_default();
        let mut lines = self.head;
        if let Some(slot) = starts.get_mut(lines) {
            *slot = first as u32;
            lines += 1;
        }
        let mut begin = first;
        let mut x = 0;
        // End of the last space on this line and the width up to there.
        let mut space = (0, 0);
        let mut groups = Groups::Empty;
        let mut at = first;
        while let Some(&byte) = text.get(at) {
            let mut size = 1;
            let wide = match byte {
                b'\n' => 0,
                b'\t' => {
                    groups = Groups::Empty;
                    tab - x % tab
                }
                0..=127 => {
                    groups = if byte == b' ' { Groups::Empty } else { Groups::Base };
                    widths.get(byte as usize).copied().unwrap_or(0)
                }
                _ => {
                    let (ch, length) = character(text, at);
                    size = length;
                    if groups.starts(ch) { face.advance(ch) } else { 0 }
                }
            };
            let mut next = None;
            if byte == b'\n' {
                next = Some((at + 1, 0));
                groups = Groups::Empty;
            } else if x + wide > room && wide != 0 && byte != b' ' && at > begin {
                // Break after the last space, or inside a very long word.
                next = Some(if space.0 > begin { (space.0, x - space.1) } else { (at, 0) });
            }
            if let Some((start, rest)) = next {
                begin = start;
                x = rest;
                if follows && start == end {
                    break;
                }
                let Some(slot) = starts.get_mut(lines) else { break };
                *slot = start as u32;
                lines += 1;
            }
            if byte != b'\n' {
                x += wide;
            }
            at += size;
            if byte == b' ' || byte == b'\t' {
                space = (at, x);
            }
        }
        (self.head, self.lines) = (lines, lines + after);
        self.lines
    }

    /// Displayed line that holds a position.
    pub fn row_of(&self, at: usize) -> usize {
        self.rows(|row| self.start(row) <= at).saturating_sub(1)
    }

    pub fn range(&self, row: usize) -> (usize, usize) {
        let start = |row: usize| if row < self.lines { self.start(row) } else { self.used };
        (start(row), start(row + 1))
    }

    /// Text of a displayed line without its line break.
    fn row(&self, row: usize) -> &str {
        let (start, end) = self.range(row);
        let text = self.as_str().get(start..end).unwrap_or_default();
        text.strip_suffix('\n').unwrap_or(text)
    }

    /// Horizontal place of a position inside its line.
    pub fn x_of(&self, face: &Face, row: usize, at: usize) -> i32 {
        let start = self.range(row).0;
        let text = self.row(row);
        measure(face, text.get(..at.saturating_sub(start).min(text.len())).unwrap_or(text))
    }

    /// Position in a line closest to a horizontal place.
    pub fn at_x(&self, face: &Face, row: usize, x: i32) -> usize {
        let start = self.range(row).0;
        let text = self.row(row);
        let (mut end, mut pen, mut groups) = (0, 0, Groups::Empty);
        let mut group = 0;
        for ch in text.chars() {
            let wide = if ch == '\t' { tab_width(face) - pen % tab_width(face) } else { face.advance(ch) };
            if groups.starts(ch) {
                if pen + wide / 2 > x {
                    return start + end;
                }
                pen += wide;
                group = end;
            }
            end += ch.len_utf8();
        }
        // A wrapped line shares its end with the start of the next one.
        let wrapped = row + 1 < self.lines && !self.as_str().get(..self.range(row).1).unwrap_or_default().ends_with('\n');
        start + if wrapped { group } else { end }
    }

    pub fn draw_row(&self, g: &mut Canvas, face: &Face, ink: &Ink, row: usize, x: i32, y: i32, color: u32) {
        let mut pen = 0;
        for (i, part) in self.row(row).split(|c| c == '\t').enumerate() {
            if i != 0 {
                pen += tab_width(face) - pen % tab_width(face);
            }
            pen = face.draw(g, ink, x + pen, y, part, color) - x;
        }
    }

    /// Area of a range on one displayed line, if they meet.
    pub fn mark(&self, face: &Face, row: usize, from: usize, to: usize, tail: i32) -> Option<(i32, i32)> {
        let (start, end) = self.range(row);
        if from >= end.max(start + 1) || to <= start || from == to {
            return None;
        }
        let a = self.x_of(face, row, from.max(start));
        let b = self.x_of(face, row, to.min(end));
        let broken = to >= end && end > start && self.as_bytes().get(end - 1) == Some(&b'\n');
        Some((a, (b - a) + if broken { tail } else { 0 }))
    }

    /// Start and end of the paragraph around the caret.
    pub fn home(&mut self, extend: bool) {
        self.go(line_start(self.as_bytes(), self.caret), extend);
    }

    pub fn end(&mut self, extend: bool) {
        self.go(line_end(self.as_bytes(), self.caret), extend);
    }
}

fn in_word(byte: u8) -> bool {
    byte >= 128 || byte.is_ascii_alphanumeric() || byte == b'_'
}

fn tab_width(face: &Face) -> i32 {
    (face.advance(' ') * 8).max(1)
}

fn measure(face: &Face, text: &str) -> i32 {
    let mut pen = 0;
    for (i, part) in text.split(|c| c == '\t').enumerate() {
        if i != 0 {
            pen += tab_width(face) - pen % tab_width(face);
        }
        pen += face.width(part);
    }
    pen
}

/// Character at a position of checked text, and its size.
fn character(text: &[u8], at: usize) -> (char, usize) {
    let mut decoder = Decoder::EMPTY;
    for (i, &byte) in text.get(at..).unwrap_or_default().iter().take(4).enumerate() {
        if let Ok(Some(ch)) = decoder.feed(byte) {
            return (ch, i + 1);
        }
    }
    (' ', 1)
}

/// Text this editor can show and save without changing it.
pub fn plain(bytes: &[u8]) -> bool {
    let mut decoder = Decoder::EMPTY;
    bytes.iter().all(|&byte| match decoder.feed(byte) {
        Ok(Some(ch)) => printable(ch) || matches!(ch, '\n' | '\t' | '\r'),
        Ok(None) => true,
        Err(()) => false,
    }) && decoder.complete()
}

/// Visible rows of a page at a scroll offset.
pub fn visible(page: Rect, clip: Rect, offset: i32, line: i32, lines: usize) -> core::ops::Range<usize> {
    let line = line.max(1);
    let top = (clip.y.max(page.y) - page.y + offset).max(0) / line;
    let bottom = (clip.bottom().min(page.bottom()) - page.y + offset + line - 1).max(0) / line;
    (top as usize).min(lines)..(bottom as usize).min(lines)
}

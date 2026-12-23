//! What a terminal shows: a sheet of cells with a cursor, and how the output
//! of programs changes it. The text console paints a sheet, and the Terminal
//! window of the desktop shows the same one. Nothing here knows a display, so
//! tests run every part of it on any computer.
use crate::{
    font,
    grid::{self, Shape, CELLS, LINES, STRIDE},
    term::{Command, Look, Parser},
    text::{Decoder, Groups},
};

#[derive(Clone, Copy)]
pub struct Cell {
    pub glyph: u16,
    pub groups: Groups,
    pub look: Look,
}

/// An empty cell. One that nobody ever wrote holds zeros and is empty too.
pub const BLANK: Cell = Cell { glyph: b' ' as u16, groups: Groups::Empty, look: Look { ink: 0, paper: 0 } };
const NOTHING: Cell = Cell { glyph: 0, groups: Groups::Empty, look: Look { ink: 0, paper: 0 } };

impl Cell {
    /// No letter and no color of its own.
    pub fn empty(&self) -> bool {
        (self.glyph == 0 || self.glyph == BLANK.glyph) && self.look.paper == 0
    }
}

/// Everything starts as zeros, so a sheet that the kernel keeps for good adds
/// nothing to its image.
pub struct Sheet {
    pub cells: [Cell; CELLS],
    /// The screen that is not shown. Programs that draw the whole screen use
    /// a second one and leave the first as it was.
    other: [Cell; CELLS],
    /// Room for laying the text out again in another size.
    spare: [Cell; CELLS],
    pub cols: usize,
    pub rows: usize,
    /// The cursor. It may wait behind the last column for the next letter.
    pub x: usize,
    pub y: usize,
    /// Colors for the next letters.
    look: Look,
    /// First row of the part that scrolls.
    top: usize,
    /// One more than its last row, or zero for the last row of the sheet.
    end: usize,
    /// Cursor that a program asked to remember.
    saved: (usize, usize),
    /// The second screen is shown.
    pub second: bool,
    /// Size and cursor of the first screen in the meantime.
    first: Shape,
    /// The program hides the cursor.
    pub hide: bool,
    /// The cursor keys send their second form.
    pub arrows: bool,
    /// A letter behind the last column stays there and does not go on in the
    /// next row.
    stay: bool,
    /// Letters push the rest of their row to the right.
    insert: bool,
    /// The text comes from the system itself. Then Backspace at the first
    /// column goes to the row above, because the shell edits long lines this
    /// way. Programs expect the cursor to stay.
    own: bool,
    /// The letter that was written last, for programs that ask for more of it.
    last: char,
    /// One bit for each row that changed since someone took them.
    pub dirty: u128,
    parser: Parser,
    decoder: Decoder,
}

impl Sheet {
    pub const NEW: Self = Self {
        cells: [NOTHING; CELLS],
        other: [NOTHING; CELLS],
        spare: [NOTHING; CELLS],
        cols: 0,
        rows: 0,
        x: 0,
        y: 0,
        look: Look { ink: 0, paper: 0 },
        top: 0,
        end: 0,
        saved: (0, 0),
        second: false,
        first: Shape { cols: 0, rows: 0, x: 0, y: 0 },
        hide: false,
        arrows: false,
        stay: false,
        insert: false,
        own: false,
        last: '\0',
        dirty: 0,
        parser: Parser::NEW,
        decoder: Decoder::EMPTY,
    };

    /// An empty sheet of this size, with nothing left of what was before.
    pub fn start(&mut self, cols: usize, rows: usize) {
        self.calm();
        self.cells.fill(BLANK);
        (self.cols, self.rows) = (cols.clamp(1, STRIDE), rows.clamp(1, LINES));
        (self.x, self.y, self.saved, self.dirty) = (0, 0, (0, 0), u128::MAX);
    }

    /// The visible cells of one row.
    pub fn row(&self, y: usize) -> &[Cell] {
        let from = y.wrapping_mul(STRIDE);
        self.cells.get(from..from.wrapping_add(self.cols.min(STRIDE))).unwrap_or_default()
    }

    /// The rows that changed since the last call.
    pub fn changed(&mut self) -> u128 {
        core::mem::take(&mut self.dirty)
    }

    fn touch(&mut self, y: usize) {
        if y < 128 {
            self.dirty |= 1u128.wrapping_shl(y as u32);
        }
    }

    /// Change the size without losing text or the cursor.
    pub fn reshape(&mut self, cols: usize, rows: usize) {
        if self.second {
            // A program that draws the whole screen draws it again when it
            // hears of the new size. The first screen is fitted on its return.
            (self.cols, self.rows) = (cols.clamp(1, STRIDE), rows.clamp(1, LINES));
            (self.x, self.y) = (self.x.min(self.cols), self.y.min(self.rows.saturating_sub(1)));
            let mut place = 0usize;
            for cell in self.cells.iter_mut() {
                if place % STRIDE >= self.cols || place / STRIDE >= self.rows {
                    *cell = BLANK;
                }
                place = place.wrapping_add(1);
            }
        } else {
            self.refit(Shape { cols: self.cols, rows: self.rows, x: self.x, y: self.y }, cols, rows);
        }
        (self.top, self.end, self.dirty) = (0, 0, u128::MAX);
    }

    /// Lay the text of a sheet of another size into this many columns and rows.
    fn refit(&mut self, old: Shape, cols: usize, rows: usize) {
        let new = grid::refit(&mut self.cells, &mut self.spare, BLANK, Cell::empty, old, cols, rows);
        (self.cols, self.rows, self.x, self.y) = (new.cols, new.rows, new.x, new.y);
    }

    /// A command begins or has ended. Whatever a program left behind ends
    /// here: the second screen, a hidden cursor, colors, a part that scrolls
    /// and half a sequence. True if anything was left.
    pub fn calm(&mut self) -> bool {
        let left = self.second || self.hide || self.arrows || self.stay || self.insert || self.top != 0 || self.end != 0
            || self.look != (Look { ink: 0, paper: 0 }) || !self.parser.idle() || !self.decoder.complete();
        self.second(false);
        (self.look, self.top, self.end) = (Look { ink: 0, paper: 0 }, 0, 0);
        (self.hide, self.arrows, self.stay, self.insert, self.last) = (false, false, false, false, '\0');
        self.parser = Parser::NEW;
        self.decoder = Decoder::EMPTY;
        left
    }

    /// Nothing but the cursor in the first cell.
    pub fn clear(&mut self) {
        self.calm();
        self.cells.fill(BLANK);
        (self.x, self.y, self.dirty) = (0, 0, u128::MAX);
    }

    /// Take text. That of the system itself starts a new line with every line
    /// feed. Programs say whether a line feed also returns to the first
    /// column, and they get answers to their questions through `reply`.
    pub fn write(&mut self, bytes: &[u8], own: bool, returns: bool, reply: &mut impl FnMut(&[u8])) {
        // The parser is at work while its commands change everything else.
        let mut parser = core::mem::replace(&mut self.parser, Parser::NEW);
        self.own = own;
        for &byte in bytes {
            let scalar = match self.decoder.feed(byte) {
                Ok(Some(c)) => c,
                Ok(None) => continue,
                Err(()) => '\u{fffd}',
            };
            if scalar == '\n' && returns {
                parser.feed('\r', &mut |command| self.act(command, reply));
            }
            parser.feed(scalar, &mut |command| self.act(command, reply));
        }
        self.parser = parser;
    }

    fn set(&mut self, x: usize, y: usize, cell: Cell) {
        if let Some(place) = self.cells.get_mut(y.wrapping_mul(STRIDE).wrapping_add(x)) {
            *place = cell;
        }
        self.touch(y);
    }

    /// An empty cell in the paper of the pen, as programs expect of erasing.
    fn blank(&self) -> Cell {
        Cell { look: Look { ink: 0, paper: self.look.paper }, ..BLANK }
    }

    /// First and last row of the part that scrolls.
    fn edges(&self) -> (usize, usize) {
        let last = self.rows.saturating_sub(1);
        let bottom = if self.end == 0 { last } else { self.end.wrapping_sub(1).min(last) };
        (self.top.min(bottom), bottom)
    }

    fn roll(&mut self, top: usize, bottom: usize, count: usize, up: bool) {
        let blank = self.blank();
        grid::roll(&mut self.cells, self.cols, top, bottom, count, up, blank);
        for y in top..bottom.saturating_add(1) {
            self.touch(y);
        }
    }

    fn wipe(&mut self, from: (usize, usize), to: (usize, usize)) {
        let blank = self.blank();
        grid::wipe(&mut self.cells, self.cols, from, to, blank);
        for y in from.1..to.1.min(self.rows).saturating_add(1) {
            self.touch(y);
        }
    }

    fn shift(&mut self, x: usize, count: usize, open: bool) {
        let blank = self.blank();
        grid::shift(&mut self.cells, self.cols, self.y, x, count, open, blank);
        self.touch(self.y);
    }

    /// One row down. The last row of the part that scrolls makes room.
    fn linefeed(&mut self) {
        let (top, bottom) = self.edges();
        if self.y == bottom {
            self.roll(top, bottom, 1, true);
        } else if self.y.saturating_add(1) < self.rows {
            self.y = self.y.saturating_add(1);
        }
    }

    /// Show the other of the two screens. The second one starts empty, and
    /// the first one returns as it was.
    fn second(&mut self, on: bool) {
        if self.second == on {
            return;
        }
        self.second = on;
        for (here, there) in self.cells.iter_mut().zip(self.other.iter_mut()) {
            core::mem::swap(here, there);
        }
        if on {
            self.first = Shape { cols: self.cols, rows: self.rows, x: self.x, y: self.y };
            self.cells.fill(BLANK);
        } else {
            // The window may have another size by now.
            let (cols, rows) = (self.cols, self.rows);
            self.refit(self.first, cols, rows);
        }
        (self.top, self.end, self.dirty) = (0, 0, u128::MAX);
    }

    /// A letter, or one of the controls that every output has.
    fn text(&mut self, scalar: char) {
        // Derive grouping from the visible predecessor so Backspace,
        // wrapping and scrolling cannot leave stale composition state.
        let mut groups = Groups::Empty;
        if self.x > 0 {
            let x = self.x.saturating_sub(1);
            if let Some(before) = self.cells.get(self.y.wrapping_mul(STRIDE).wrapping_add(x)).copied() {
                groups = before.groups;
                if !groups.starts(scalar) {
                    return self.set(x, self.y, Cell { glyph: font::combine(before.glyph, scalar), groups, look: before.look });
                }
            }
        } else {
            groups.starts(scalar);
        }
        let ch = font::glyph_id(scalar);
        let edge = self.cols.saturating_sub(1);
        match ch {
            13 => self.x = 0,
            10..=12 => self.linefeed(),
            8 if self.own => {
                if self.x == 0 && self.y > 0 {
                    self.y = self.y.saturating_sub(1);
                    self.x = self.cols;
                }
                self.x = self.x.saturating_sub(1);
                if self.x == 0 && self.y > 0 {
                    self.y = self.y.saturating_sub(1);
                    self.x = self.cols;
                }
            }
            // A cursor that waits behind the last column counts as on it.
            8 => self.x = self.x.min(edge).saturating_sub(1),
            // Tabs stand every eight cells.
            9 => self.x = (self.x.min(edge) | 7).saturating_add(1).min(edge),
            32..=126 | 128..=u16::MAX => {
                // Delay wrapping until another printable character arrives.
                if self.x >= self.cols {
                    if self.stay {
                        self.x = edge;
                    } else {
                        self.x = 0;
                        self.linefeed();
                    }
                }
                if self.insert {
                    self.shift(self.x, 1, true);
                }
                self.set(self.x, self.y, Cell { glyph: ch, groups, look: self.look });
                // Where letters must not wrap, the cursor never waits for a wrap.
                self.x = self.x.saturating_add(1).min(if self.stay { edge } else { self.cols });
                self.last = scalar;
            }
            _ => {}
        }
    }

    /// Do what a program asked of the terminal.
    fn act(&mut self, command: Command, reply: &mut impl FnMut(&[u8])) {
        let last = self.rows.saturating_sub(1);
        let edge = self.cols.saturating_sub(1);
        let (top, bottom) = self.edges();
        // A cursor that waits behind the last column counts as on it.
        let x = self.x.min(edge);
        match command {
            Command::Text(ch) => self.text(ch),
            Command::Repeat(count) => {
                let ch = self.last;
                for _ in 0..if ch == '\0' { 0 } else { count.min(CELLS) } {
                    self.text(ch);
                }
            }
            Command::Up(count) => {
                let stop = if self.y >= top { top } else { 0 };
                (self.x, self.y) = (x, self.y.saturating_sub(count).max(stop));
            }
            Command::Down(count) => {
                let stop = if self.y <= bottom { bottom } else { last };
                (self.x, self.y) = (x, self.y.saturating_add(count).min(stop));
            }
            Command::Right(count) => self.x = x.saturating_add(count).min(edge),
            Command::Left(count) => self.x = x.saturating_sub(count),
            Command::LinesDown(count) => (self.x, self.y) = (0, self.y.saturating_add(count).min(last)),
            Command::LinesUp(count) => (self.x, self.y) = (0, self.y.saturating_sub(count)),
            Command::To(row, column) => {
                self.y = row.map_or(self.y, |row| row.min(last));
                self.x = column.map_or(x, |column| column.min(edge));
            }
            Command::BackTab(count) => {
                let mut at = x;
                for _ in 0..count.min(STRIDE) {
                    at = at.saturating_sub(1) & !7;
                }
                self.x = at;
            }
            Command::EraseScreen(part) => match part {
                0 => self.wipe((x, self.y), (0, self.rows)),
                1 => self.wipe((0, 0), (x.saturating_add(1), self.y)),
                2 => self.wipe((0, 0), (0, self.rows)),
                // Rows that scrolled away are not kept, so there are none to erase.
                _ => {}
            },
            Command::EraseLine(part) => match part {
                0 => self.wipe((x, self.y), (self.cols, self.y)),
                1 => self.wipe((0, self.y), (x.saturating_add(1), self.y)),
                _ => self.wipe((0, self.y), (self.cols, self.y)),
            },
            Command::InsertLines(count) | Command::DeleteLines(count) => {
                if (top..bottom.saturating_add(1)).contains(&self.y) {
                    self.roll(self.y, bottom, count, matches!(command, Command::DeleteLines(_)));
                    self.x = 0;
                }
            }
            Command::InsertCells(count) => self.shift(x, count, true),
            Command::DeleteCells(count) => self.shift(x, count, false),
            Command::EraseCells(count) => self.wipe((x, self.y), (x.saturating_add(count).min(self.cols), self.y)),
            Command::ScrollUp(count) => self.roll(top, bottom, count, true),
            Command::ScrollDown(count) => self.roll(top, bottom, count, false),
            Command::Region(first, end) => {
                let end = end.min(last);
                (self.top, self.end) = if first < end { (first, if end == last { 0 } else { end.saturating_add(1) }) } else { (0, 0) };
                (self.x, self.y) = (0, 0);
            }
            Command::Pen(look) => self.look = look,
            Command::Mode { number, dec: true, on } => match number {
                1 => self.arrows = on,
                7 => self.stay = !on,
                25 => self.hide = !on,
                47 | 1047 | 1049 => self.second(on),
                // Blinking, the mouse and marks around pasted text do not exist here.
                _ => {}
            },
            Command::Mode { number: 4, dec: false, on } => self.insert = on,
            Command::Mode { .. } => {}
            Command::Save => self.saved = (x, self.y),
            Command::Restore => (self.x, self.y) = (self.saved.0.min(edge), self.saved.1.min(last)),
            Command::Index => self.linefeed(),
            Command::ReverseIndex => {
                if self.y == top {
                    self.roll(top, bottom, 1, false);
                } else {
                    self.y = self.y.saturating_sub(1);
                }
            }
            // A file that someone shows must not type into the shell.
            Command::Ask(_) if self.own => {}
            Command::Ask(5) => reply(b"\x1b[0n"),
            Command::Ask(6) => {
                // Row and column, counted from one.
                let mut text = [0u8; 16];
                let mut used = 0usize;
                for part in [Err(b"\x1b[".as_slice()), Ok(self.y.saturating_add(1)), Err(b";"), Ok(x.saturating_add(1)), Err(b"R")] {
                    let digits = part.map(|value| [value / 100 % 10, value / 10 % 10, value % 10].map(|digit| b'0'.wrapping_add(digit as u8)));
                    let bytes = match &digits {
                        Ok(digits) => digits.get(usize::from(part.is_ok_and(|v| v < 100)).wrapping_add(usize::from(part.is_ok_and(|v| v < 10)))..).unwrap_or_default(),
                        Err(bytes) => bytes,
                    };
                    for &byte in bytes {
                        if let Some(place) = text.get_mut(used) {
                            *place = byte;
                            used = used.wrapping_add(1);
                        }
                    }
                }
                reply(text.get(..used).unwrap_or_default());
            }
            Command::Ask(0) => reply(b"\x1b[?6c"),
            Command::Ask(_) => reply(b"\x1b[>0;0;0c"),
            Command::Reset => {
                self.calm();
                self.cells.fill(BLANK);
                (self.x, self.y, self.saved, self.dirty) = (0, 0, (0, 0), u128::MAX);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::term::{BOLD, SWAPPED, UNDERLINED};

    fn sheet(cols: usize, rows: usize) -> Box<Sheet> {
        let mut sheet = Box::new(Sheet::NEW);
        sheet.start(cols, rows);
        sheet
    }

    /// What a program wrote, and what it was told in return.
    fn run(sheet: &mut Sheet, text: &str) -> String {
        let mut answers = Vec::new();
        sheet.write(text.as_bytes(), false, true, &mut |bytes| answers.extend_from_slice(bytes));
        String::from_utf8(answers).unwrap()
    }

    fn own(sheet: &mut Sheet, text: &str) {
        sheet.write(text.as_bytes(), true, true, &mut |_| panic!("the system asks nothing"));
    }

    /// The rows as text, without the empty ones at the end.
    fn rows(sheet: &Sheet) -> Vec<String> {
        // Nothing may linger outside the visible part.
        for (place, cell) in sheet.cells.iter().enumerate() {
            assert!(cell.empty() || (place % STRIDE < sheet.cols && place / STRIDE < sheet.rows), "cell {place}");
        }
        let text = |row: &[Cell]| row.iter().map(|cell| char::from_u32(cell.glyph.max(32).into()).unwrap()).collect::<String>().trim_end().to_string();
        let mut rows: Vec<String> = (0..sheet.rows).map(|y| text(sheet.row(y))).collect();
        while rows.last().is_some_and(String::is_empty) {
            rows.pop();
        }
        rows
    }

    fn look(sheet: &Sheet, x: usize, y: usize) -> (u8, u8) {
        let cell = sheet.row(y)[x];
        (cell.look.ink, cell.look.paper)
    }

    #[test]
    fn text_of_the_system_wraps_scrolls_and_steps_back() {
        let mut s = sheet(6, 3);
        own(&mut s, "one\ntwo\r\nabcdefgh");
        assert_eq!(rows(&s), ["two", "abcdef", "gh"]);
        assert_eq!((s.x, s.y), (2, 2));
        // The shell rubs out across the start of a row.
        own(&mut s, "\x08 \x08\x08 \x08\x08 \x08");
        assert_eq!(rows(&s), ["two", "abcde"]);
        assert_eq!((s.x, s.y), (5, 1));
        // The last column is written without a new row. The next letter makes one.
        own(&mut s, "f");
        assert_eq!((s.x, s.y), (6, 1));
        own(&mut s, "g\nh\ni");
        assert_eq!(rows(&s), ["g", "h", "i"]);
        // A file with sequences in it types nothing into the shell.
        own(&mut s, "\x1b[6n\x1b[c\x1b[5n");
        s.clear();
        assert!(rows(&s).is_empty() && (s.x, s.y) == (0, 0));
    }

    #[test]
    fn programs_decide_about_returns_and_backspace() {
        let mut s = sheet(8, 4);
        // Without the return, a line feed keeps the column.
        s.write(b"ab\ncd\r\nef", false, false, &mut |_| ());
        assert_eq!(rows(&s), ["ab", "  cd", "ef"]);
        // With it every line starts at the left, also after a return of its own.
        let mut s = sheet(8, 4);
        run(&mut s, "ab\ncd\r\nef");
        assert_eq!(rows(&s), ["ab", "cd", "ef"]);
        // Backspace stops at the first column and never climbs.
        run(&mut s, "\r\x08\x08X");
        assert_eq!(rows(&s), ["ab", "cd", "Xf"]);
        // Behind the last column it counts as standing on it.
        run(&mut s, "\r\n12345678\x08Z");
        assert_eq!(rows(&s), ["ab", "cd", "Xf", "123456Z8"]);
        // Tabs stand every eight cells and stop at the last column.
        let mut s = sheet(20, 2);
        run(&mut s, "a\tb\t\tc\x1b[Zd\x1b[2Ze");
        assert_eq!(rows(&s), ["a       e       d  c"]);
    }

    #[test]
    fn the_cursor_goes_where_programs_send_it() {
        let mut s = sheet(10, 5);
        run(&mut s, "\x1b[3;4Hx\x1b[Ay\x1b[2Bz\x1b[5Dw\x1b[Hh\x1b[99;99He\x1b[2Gg\x1b[2dd\x1b[1;1H\x1b[3Cc\x1b[Bb");
        assert_eq!(rows(&s), ["h  c", "  d b", "   x", " w   z", " g       e"]);
        // Past the edges it stops.
        run(&mut s, "\x1b[H\x1b[9A\x1b[9D1\x1b[99B\x1b[99C2");
        assert_eq!(rows(&s), ["1  c", "  d b", "   x", " w   z", " g       2"]);
        // Remembered and restored, also by the other pair of sequences.
        run(&mut s, "\x1b[3;2H\x1b7\x1b[H\x1b8S\x1b[s\x1b[5;1H\x1b[uT");
        assert_eq!(rows(&s)[2], " STx");
        // Next line and the lines above and below.
        run(&mut s, "\x1b[2;5H\x1bEn\x1b[2Fp\x1b[3Eq");
        assert_eq!(rows(&s), ["p  c", "  d b", "nSTx", "qw   z", " g       2"]);
    }

    #[test]
    fn erasing_takes_the_right_cells() {
        let full = |s: &mut Sheet| {
            s.clear();
            run(s, "aaaaaa\r\nbbbbbb\r\ncccccc");
        };
        let mut s = sheet(6, 3);
        for (sequence, expected) in [
            ("\x1b[2;3H\x1b[K", vec!["aaaaaa", "bb", "cccccc"]),
            ("\x1b[2;3H\x1b[1K", vec!["aaaaaa", "   bbb", "cccccc"]),
            ("\x1b[2;3H\x1b[2K", vec!["aaaaaa", "", "cccccc"]),
            ("\x1b[2;3H\x1b[J", vec!["aaaaaa", "bb"]),
            ("\x1b[2;3H\x1b[1J", vec!["", "   bbb", "cccccc"]),
            ("\x1b[2;3H\x1b[2J", vec![]),
            ("\x1b[2;3H\x1b[3J", vec!["aaaaaa", "bbbbbb", "cccccc"]),
            ("\x1b[2;3H\x1b[2X", vec!["aaaaaa", "bb  bb", "cccccc"]),
            ("\x1b[2;3H\x1b[99X", vec!["aaaaaa", "bb", "cccccc"]),
            ("\x1b[2;3H\x1b[P", vec!["aaaaaa", "bbbbb", "cccccc"]),
            ("\x1b[2;3H\x1b[2@x", vec!["aaaaaa", "bbx bb", "cccccc"]),
            ("\x1b[2;3H\x1b[4hxy\x1b[4lz", vec!["aaaaaa", "bbxyzb", "cccccc"]),
        ] {
            full(&mut s);
            run(&mut s, sequence);
            assert_eq!(rows(&s), expected, "{sequence:?}");
        }
        // Erasing does not move the cursor.
        full(&mut s);
        run(&mut s, "\x1b[2;3H\x1b[2J\x1b[K!");
        assert_eq!(rows(&s), ["", "  !"]);
    }

    #[test]
    fn a_part_of_the_screen_scrolls_alone() {
        let mut s = sheet(4, 5);
        run(&mut s, "top\r\n1\r\n2\r\n3\r\nend\x1b[2;4r");
        assert_eq!((s.x, s.y), (0, 0));
        // A line feed on the last row of the part rolls only the part.
        run(&mut s, "\x1b[4;1H\n4");
        assert_eq!(rows(&s), ["top", "2", "3", "4", "end"]);
        // The other way at its first row.
        run(&mut s, "\x1b[2;1H\x1bM0");
        assert_eq!(rows(&s), ["top", "0", "2", "3", "end"]);
        // Lines open and close inside it.
        run(&mut s, "\x1b[3;2H\x1b[Lnew");
        assert_eq!(rows(&s), ["top", "0", "new", "2", "end"]);
        run(&mut s, "\x1b[2;1H\x1b[2M");
        assert_eq!(rows(&s), ["top", "2", "", "", "end"]);
        run(&mut s, "\x1b[T\x1b[2;1Ha");
        assert_eq!(rows(&s), ["top", "a", "2", "", "end"]);
        run(&mut s, "\x1b[S");
        assert_eq!(rows(&s), ["top", "2", "", "", "end"]);
        // Outside the part, the cursor moves and nothing rolls.
        run(&mut s, "\x1b[5;1H\nx\x1b[1;1H\x1bMy\x1b[L");
        assert_eq!(rows(&s), ["yop", "2", "", "", "xnd"]);
        // Up and down stop at its edges when they start inside.
        run(&mut s, "\x1b[3;1H\x1b[9Au\x1b[9Bd");
        assert_eq!(rows(&s), ["yop", "u", "", " d", "xnd"]);
        // The whole screen again.
        run(&mut s, "\x1b[r\x1b[5;1H\nz");
        assert_eq!(rows(&s), ["u", "", " d", "xnd", "z"]);
    }

    #[test]
    fn colors_stay_with_their_cells() {
        let mut s = sheet(8, 3);
        run(&mut s, "\r\na\x1b[31mb\x1b[1;44mc\x1b[0;4md\x1b[m\x1b[7me\x1b[m");
        assert_eq!([look(&s, 0, 1), look(&s, 1, 1), look(&s, 2, 1)], [(0, 0), (2, 0), (10 | BOLD, 5)]);
        assert_eq!([look(&s, 3, 1), look(&s, 4, 1)], [(UNDERLINED, 0), (SWAPPED, SWAPPED)]);
        // Erased cells take the paper of the pen, and scrolling keeps colors.
        run(&mut s, "\x1b[42m\x1b[K\x1b[m\r\n\n");
        assert_eq!([look(&s, 4, 0), look(&s, 5, 0), look(&s, 7, 0)], [(SWAPPED, SWAPPED), (0, 3), (0, 3)]);
        assert_eq!(look(&s, 5, 1), (0, 0));
        // A row of colored blanks survives another size.
        s.reshape(6, 4);
        assert_eq!([look(&s, 5, 0), look(&s, 1, 1), look(&s, 2, 1)], [(0, 3), (0, 3), (0, 0)]);
    }

    #[test]
    fn the_second_screen_leaves_the_first_alone() {
        let mut s = sheet(12, 4);
        run(&mut s, "$ vi notes\r\n");
        run(&mut s, "\x1b[?1049h\x1b[H\x1b[2Jfirst line\r\n~\r\n~\x1b[4;1H\x1b[7m notes \x1b[m\x1b[?25l");
        assert_eq!(rows(&s), ["first line", "~", "~", " notes"]);
        assert!(s.second && s.hide);
        // The window changes while the program draws.
        s.reshape(8, 3);
        assert_eq!((s.cols, s.rows), (8, 3));
        run(&mut s, "\x1b[H\x1b[2Jsmall");
        assert_eq!(rows(&s), ["small"]);
        run(&mut s, "\x1b[?25h\x1b[?1049l");
        assert_eq!(rows(&s), ["$ vi not", "es"]);
        assert_eq!((s.x, s.y, s.second, s.hide), (0, 2, false, false));
        // A program that ends without tidying up is tidied up after.
        run(&mut s, "\x1b[?1049h\x1b[?25l\x1b[?1h\x1b[2;3r\x1b[41mstuck\x1b[");
        assert!(s.calm());
        assert_eq!(rows(&s), ["$ vi not", "es"]);
        assert!(!s.second && !s.hide && !s.arrows);
        own(&mut s, "ok");
        assert_eq!((rows(&s), look(&s, 0, 2)), (vec!["$ vi not".to_string(), "es".into(), "ok".into()], (0, 0)));
        assert!(!s.calm());
    }

    #[test]
    fn questions_get_answers() {
        let mut s = sheet(120, 40);
        assert_eq!(run(&mut s, "\x1b[6n"), "\x1b[1;1R");
        assert_eq!(run(&mut s, "\x1b[40;120H\x1b[6n"), "\x1b[40;120R");
        assert_eq!(run(&mut s, "\x1b[12;7H\x1b[6n\x1b[5n\x1b[c\x1b[>c"), "\x1b[12;7R\x1b[0n\x1b[?6c\x1b[>0;0;0c");
        // The size, as programs find it out that cannot ask the system.
        assert_eq!(run(&mut s, "\x1b[999;999H\x1b[6n"), "\x1b[40;120R");
        // Behind the last column the cursor reports that column.
        assert_eq!(run(&mut s, "\x1b[1;120Hx\x1b[6n"), "\x1b[1;120R");
    }

    #[test]
    fn the_last_column_waits_and_repeats_work() {
        let mut s = sheet(5, 3);
        run(&mut s, "abcde");
        assert_eq!((s.x, s.y), (5, 0));
        run(&mut s, "\r\nf");
        assert_eq!(rows(&s), ["abcde", "f"]);
        // Letters that must not wrap pile up in the last column.
        run(&mut s, "\x1b[?7l\x1b[1;1H1234567\x1b[?7h89");
        assert_eq!(rows(&s), ["12348", "9"]);
        // More of the last letter, and lines drawn with letters.
        let mut s = sheet(8, 3);
        run(&mut s, "-\x1b[4b|\x1b[18b");
        assert_eq!(rows(&s), ["-----|||", "||||||||", "||||||||"]);
        let mut s = sheet(8, 3);
        run(&mut s, "\x1b(0lqqk\x1b(B\r\n\x1b(0x\x1b(B  \x1b(0x\x1b(B\r\n\x1b(0mqqj\x1b(B");
        assert_eq!(rows(&s), ["┌──┐", "│  │", "└──┘"]);
    }

    #[test]
    fn any_bytes_keep_the_cursor_inside() {
        let mut s = sheet(20, 6);
        let mut state = 0x9e37_79b9_7f4a_7c15u64;
        let mut chunk = [0u8; 64];
        for round in 0..30_000 {
            for byte in &mut chunk {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                // Mostly what sequences are made of.
                *byte = match state >> 60 {
                    0..=2 => 27,
                    3..=5 => b"[?;0123456789HJKLMPSTXZ@ABCDEFGrmhlnsubdc"[(state >> 20) as usize % 41],
                    _ => (state >> 16) as u8,
                };
            }
            s.write(&chunk, round % 3 == 0, round % 2 == 0, &mut |bytes| assert!(bytes.len() <= 16));
            if round % 500 == 0 {
                s.reshape(1 + (state >> 8) as usize % 170, 1 + (state >> 24) as usize % 90);
            }
            assert!(s.x <= s.cols && s.y < s.rows && (1..=STRIDE).contains(&s.cols) && (1..=LINES).contains(&s.rows));
        }
        s.calm();
        rows(&s);
    }
}

//! The language of terminals: what the bytes of a program mean besides letters.
//! The parser turns them into commands for whoever owns the screen. It knows
//! the sequences that xterm and the Linux console share and swallows all others
//! whole, so that no part of a sequence is ever shown as text.

/// Colors of a letter and of its cell. Zero is the usual color, 1 to 16 are the
/// sixteen colors of a terminal, and 17 is the usual color of the other side:
/// the background as ink, or the text as paper, when a program swaps them.
/// The ink also says whether the letter is bold or underlined.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Look {
    pub ink: u8,
    pub paper: u8,
}

pub const SWAPPED: u8 = 17;
/// The bits of an ink that hold its color, and those for the kind of letter.
pub const COLOR: u8 = 0x1f;
pub const BOLD: u8 = 0x40;
pub const UNDERLINED: u8 = 0x80;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Command {
    /// A letter, or one of the controls that every output has: return, line
    /// feed, backspace, tab and bell.
    Text(char),
    /// The cursor moves by this many cells and stops at the edges.
    Up(usize),
    Down(usize),
    Right(usize),
    Left(usize),
    /// To the start of a line this far below or above.
    LinesDown(usize),
    LinesUp(usize),
    /// Row and column, counted from zero. None keeps the old one.
    To(Option<usize>, Option<usize>),
    /// Back by this many tabs.
    BackTab(usize),
    /// The letter before, this many times more.
    Repeat(usize),
    /// 0 from the cursor to the end, 1 from the start to the cursor, 2 all.
    EraseScreen(u8),
    EraseLine(u8),
    InsertLines(usize),
    DeleteLines(usize),
    InsertCells(usize),
    DeleteCells(usize),
    EraseCells(usize),
    ScrollUp(usize),
    ScrollDown(usize),
    /// First and last row of the part that scrolls, from zero. The last one
    /// may lie below the screen and then means its last row.
    Region(usize, usize),
    /// Colors for the letters that follow.
    Pen(Look),
    /// A switch of the terminal. Those of DEC have a question mark in front.
    Mode { number: u16, dec: bool, on: bool },
    /// Remember the cursor and the colors, and bring them back.
    Save,
    Restore,
    /// One line down or up. The edge of the scrolling part scrolls.
    Index,
    ReverseIndex,
    /// The program asks: 5 whether the terminal works, 6 where the cursor
    /// is, 0 and 1 what kind of terminal this is.
    Ask(u8),
    /// Everything as it was at the start.
    Reset,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
struct Pen {
    ink: u8,
    paper: u8,
    bold: bool,
    faint: bool,
    underlined: bool,
    swapped: bool,
}

const USUAL: Pen = Pen { ink: 0, paper: 0, bold: false, faint: false, underlined: false, swapped: false };

impl Pen {
    /// What a cell gets. Bold letters take the bright color of their row in
    /// the table, as terminals have always shown them. Faint ones without a
    /// color of their own are gray.
    fn look(self) -> Look {
        let ink = match (self.ink, self.bold, self.faint) {
            (1..=8, true, _) => self.ink.wrapping_add(8),
            (0, false, true) => 9,
            (ink, _, _) => ink,
        };
        let kind = if self.bold { BOLD } else { 0 } | if self.underlined { UNDERLINED } else { 0 };
        if self.swapped {
            let side = |color: u8| if color == 0 { SWAPPED } else { color };
            Look { ink: side(self.paper) | kind, paper: side(ink) }
        } else {
            Look { ink: ink | kind, paper: self.paper }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum State {
    Text,
    Escape,
    /// After the bracket: numbers, then one letter.
    Numbers,
    /// One more byte belongs to the sequence and means nothing here.
    Skip,
    /// The first of the four sets of letters is chosen by the next byte.
    Set,
    /// A title or another text for the terminal. It ends with a bell or with
    /// an escape and a backslash.
    Words,
    WordsEscape,
}

const NUMBERS: usize = 16;

pub struct Parser {
    state: State,
    numbers: [u16; NUMBERS],
    /// How many numbers have begun.
    count: usize,
    /// The mark in front of the numbers, or zero.
    mark: u8,
    /// A byte between the numbers and the letter. Such sequences are skipped.
    between: bool,
    pen: Pen,
    saved: Pen,
    /// The program draws lines with the letters j to x.
    lines: bool,
    saved_lines: bool,
    /// Pen of the first screen while a program draws on the second one.
    first: Pen,
    first_lines: bool,
}

/// What letters mean after a program asked for the set of drawing signs.
/// Signs that the system has no picture of become the nearest one it has.
fn drawn(byte: u8) -> Option<char> {
    Some(match byte {
        b'j' => '┘',
        b'k' => '┐',
        b'l' => '┌',
        b'm' => '└',
        b'n' => '┼',
        b'o'..=b's' => '─',
        b't' => '├',
        b'u' => '┤',
        b'v' => '┴',
        b'w' => '┬',
        b'x' => '│',
        b'a' | b'h' => '▒',
        b'0' => '█',
        b'`' => '◆',
        b'~' => '·',
        b'f' => '°',
        b'g' => '±',
        b'{' => 'π',
        b'}' => '£',
        b'y' | b',' => '<',
        b'z' | b'+' => '>',
        b'|' => '=',
        b'-' => '^',
        b'.' => 'v',
        b'_' => ' ',
        _ => return None,
    })
}

/// The sixteen colors as programs expect them, for finding the nearest one.
const SIXTEEN: [(u8, u8, u8); 16] = [
    (0, 0, 0), (205, 0, 0), (0, 205, 0), (205, 205, 0), (0, 0, 238), (205, 0, 205), (0, 205, 205), (229, 229, 229),
    (127, 127, 127), (255, 0, 0), (0, 255, 0), (255, 255, 0), (92, 92, 255), (255, 0, 255), (0, 255, 255), (255, 255, 255),
];

/// Number of the color among the sixteen that is nearest to these parts.
fn nearest(red: u16, green: u16, blue: u16) -> u8 {
    let mut best = (u32::MAX, 0u8);
    let mut index = 0u8;
    for (r, g, b) in SIXTEEN {
        let apart = |a: u16, b: u8| {
            let d = u32::from(a.min(255)).abs_diff(u32::from(b));
            d.wrapping_mul(d)
        };
        // Green weighs most for the eye, blue least.
        let distance = apart(red, r).wrapping_mul(3).wrapping_add(apart(green, g).wrapping_mul(4)).wrapping_add(apart(blue, b).wrapping_mul(2));
        if distance < best.0 {
            best = (distance, index);
        }
        index = index.wrapping_add(1);
    }
    best.1.wrapping_add(1)
}

/// One of the 256 colors of newer terminals, as one of the sixteen.
fn of_256(number: u16) -> u8 {
    match number {
        0..=15 => (number as u8).wrapping_add(1),
        16..=231 => {
            let cube = number.wrapping_sub(16);
            let part = |step: u16| if step == 0 { 0 } else { step.wrapping_mul(40).wrapping_add(55) };
            nearest(part(cube / 36), part(cube / 6 % 6), part(cube % 6))
        }
        _ => {
            let gray = number.wrapping_sub(232).min(23).wrapping_mul(10).wrapping_add(8);
            nearest(gray, gray, gray)
        }
    }
}

impl Parser {
    pub const NEW: Self = Self {
        state: State::Text,
        numbers: [0; NUMBERS],
        count: 0,
        mark: 0,
        between: false,
        pen: USUAL,
        saved: USUAL,
        lines: false,
        saved_lines: false,
        first: USUAL,
        first_lines: false,
    };

    /// Between sequences, with the usual pen and the usual letters.
    pub fn idle(&self) -> bool {
        self.state == State::Text && !self.lines && self.pen == USUAL
    }

    /// A number of the sequence, or what it means when it is left out.
    fn number(&self, index: usize, usual: usize) -> usize {
        match self.numbers.get(index) {
            Some(&value) if index < self.count && value != 0 => value as usize,
            _ => usual,
        }
    }

    /// Take one character of the output. Most give one command, the inside of
    /// a sequence gives none, and a few sequences give several.
    pub fn feed(&mut self, ch: char, act: &mut impl FnMut(Command)) {
        let byte = if ch.is_ascii() { ch as u8 } else { 0 };
        match self.state {
            State::Text => match byte {
                27 => self.state = State::Escape,
                // Shift out and in choose a set that nobody uses any more.
                14 | 15 => {}
                _ if self.lines => act(Command::Text(drawn(byte).unwrap_or(ch))),
                _ => act(Command::Text(ch)),
            },
            State::Escape => {
                self.state = State::Text;
                match byte {
                    b'[' => {
                        (self.numbers, self.count, self.mark, self.between) = ([0; NUMBERS], 0, 0, false);
                        self.state = State::Numbers;
                    }
                    b']' | b'P' | b'^' | b'_' | b'X' => self.state = State::Words,
                    b'(' => self.state = State::Set,
                    b')' | b'*' | b'+' | b'#' | b'%' | b' ' => self.state = State::Skip,
                    b'7' => {
                        (self.saved, self.saved_lines) = (self.pen, self.lines);
                        act(Command::Save);
                    }
                    b'8' => {
                        (self.pen, self.lines) = (self.saved, self.saved_lines);
                        act(Command::Restore);
                        act(Command::Pen(self.pen.look()));
                    }
                    b'D' => act(Command::Index),
                    b'M' => act(Command::ReverseIndex),
                    b'E' => {
                        // The next line scrolls at the last row, unlike the sequence with a count.
                        act(Command::Text('\r'));
                        act(Command::Index);
                    }
                    b'c' => {
                        *self = Self::NEW;
                        act(Command::Reset);
                    }
                    27 => self.state = State::Escape,
                    // The keypad and everything unknown.
                    _ => {}
                }
            }
            State::Skip => self.state = State::Text,
            State::Set => {
                self.lines = byte == b'0';
                self.state = State::Text;
            }
            State::Words => match byte {
                7 | 24 | 26 => self.state = State::Text,
                27 => self.state = State::WordsEscape,
                _ => {}
            },
            State::WordsEscape => self.state = if byte == 27 { State::WordsEscape } else if byte == b'\\' { State::Text } else { State::Words },
            State::Numbers => match byte {
                b'0'..=b'9' => {
                    self.count = self.count.max(1);
                    if let Some(number) = self.numbers.get_mut(self.count.wrapping_sub(1)) {
                        *number = number.saturating_mul(10).saturating_add(u16::from(byte.wrapping_sub(b'0'))).min(9999);
                    }
                }
                b';' | b':' => self.count = self.count.max(1).saturating_add(1).min(NUMBERS.wrapping_add(1)),
                b'?' | b'>' | b'=' | b'<' if self.count == 0 => self.mark = byte,
                b' '..=b'/' => self.between = true,
                0x40..=0x7e => {
                    self.state = State::Text;
                    if !self.between {
                        self.finish(byte, act);
                    }
                }
                27 => self.state = State::Escape,
                24 | 26 => self.state = State::Text,
                // Returns and line feeds inside a sequence still happen.
                8 | 9 | 10 | 13 => act(Command::Text(ch)),
                _ => {}
            },
        }
    }

    /// The letter at the end says what the numbers were for.
    fn finish(&mut self, letter: u8, act: &mut impl FnMut(Command)) {
        let count = self.number(0, 1);
        let first = self.number(0, 0);
        match (self.mark, letter) {
            (0, b'A') => act(Command::Up(count)),
            (0, b'B' | b'e') => act(Command::Down(count)),
            (0, b'C' | b'a') => act(Command::Right(count)),
            (0, b'D') => act(Command::Left(count)),
            (0, b'E') => act(Command::LinesDown(count)),
            (0, b'F') => act(Command::LinesUp(count)),
            (0, b'G' | b'`') => act(Command::To(None, Some(count.wrapping_sub(1)))),
            (0, b'd') => act(Command::To(Some(count.wrapping_sub(1)), None)),
            (0, b'H' | b'f') => act(Command::To(Some(count.wrapping_sub(1)), Some(self.number(1, 1).wrapping_sub(1)))),
            (0, b'I') => {
                for _ in 0..count.min(32) {
                    act(Command::Text('\t'));
                }
            }
            (0, b'Z') => act(Command::BackTab(count)),
            (0, b'b') => act(Command::Repeat(count)),
            (0 | b'?', b'J') => act(Command::EraseScreen(first.min(255) as u8)),
            (0 | b'?', b'K') => act(Command::EraseLine(first.min(255) as u8)),
            (0, b'L') => act(Command::InsertLines(count)),
            (0, b'M') => act(Command::DeleteLines(count)),
            (0, b'@') => act(Command::InsertCells(count)),
            (0, b'P') => act(Command::DeleteCells(count)),
            (0, b'X') => act(Command::EraseCells(count)),
            (0, b'S') => act(Command::ScrollUp(count)),
            (0, b'T') if self.count <= 1 => act(Command::ScrollDown(count)),
            (0, b'r') => act(Command::Region(count.wrapping_sub(1), self.number(1, usize::MAX).wrapping_sub(1))),
            (0, b'm') => {
                self.colors();
                act(Command::Pen(self.pen.look()));
            }
            (0 | b'?', b'h' | b'l') => {
                let (dec, on) = (self.mark == b'?', letter == b'h');
                for index in 0..self.count.min(NUMBERS) {
                    let number = self.numbers.get(index).copied().unwrap_or(0);
                    match (dec, number, on) {
                        // Another way to remember the cursor and the colors.
                        (true, 1048, true) => {
                            (self.saved, self.saved_lines) = (self.pen, self.lines);
                            act(Command::Save);
                        }
                        (true, 1048, false) => {
                            (self.pen, self.lines) = (self.saved, self.saved_lines);
                            act(Command::Restore);
                            act(Command::Pen(self.pen.look()));
                        }
                        // The second screen starts with the usual pen, and the
                        // first one gets its own back.
                        (true, 1049, true) => {
                            (self.first, self.first_lines) = (self.pen, self.lines);
                            act(Command::Mode { number, dec, on });
                        }
                        (true, 1049, false) => {
                            (self.pen, self.lines) = (self.first, self.first_lines);
                            act(Command::Mode { number, dec, on });
                            act(Command::Pen(self.pen.look()));
                        }
                        _ => act(Command::Mode { number, dec, on }),
                    }
                }
            }
            (0, b'n') if matches!(first, 5 | 6) => act(Command::Ask(first as u8)),
            (0, b'c') if first == 0 => act(Command::Ask(0)),
            (b'>', b'c') if first == 0 => act(Command::Ask(1)),
            (0, b's') => {
                (self.saved, self.saved_lines) = (self.pen, self.lines);
                act(Command::Save);
            }
            (0, b'u') => {
                (self.pen, self.lines) = (self.saved, self.saved_lines);
                act(Command::Restore);
                act(Command::Pen(self.pen.look()));
            }
            _ => {}
        }
    }

    /// The numbers of a sequence that ends in m change the pen one by one.
    fn colors(&mut self) {
        let mut index = 0usize;
        let count = self.count.clamp(1, NUMBERS);
        while index < count {
            let number = self.numbers.get(index).copied().unwrap_or(0);
            index = index.wrapping_add(1);
            match number {
                0 => self.pen = USUAL,
                1 => self.pen.bold = true,
                2 => self.pen.faint = true,
                4 | 21 => self.pen.underlined = true,
                7 => self.pen.swapped = true,
                22 => (self.pen.bold, self.pen.faint) = (false, false),
                24 => self.pen.underlined = false,
                27 => self.pen.swapped = false,
                30..=37 => self.pen.ink = (number as u8).wrapping_sub(29),
                39 => self.pen.ink = 0,
                40..=47 => self.pen.paper = (number as u8).wrapping_sub(39),
                49 => self.pen.paper = 0,
                90..=97 => self.pen.ink = (number as u8).wrapping_sub(81),
                100..=107 => self.pen.paper = (number as u8).wrapping_sub(91),
                38 | 48 => {
                    // One of 256 colors after a 5, or red, green and blue after a 2.
                    // Anything else ends the sequence, because the rest has no meaning.
                    let at = |place: usize| {
                        let place = index.wrapping_add(place);
                        self.numbers.get(place).copied().filter(|_| place < count)
                    };
                    let (color, used) = match (at(0), at(1), at(2), at(3)) {
                        (Some(5), Some(number), _, _) => (of_256(number), 2),
                        (Some(2), Some(red), Some(green), Some(blue)) => (nearest(red, green, blue), 4),
                        _ => (0, count),
                    };
                    index = index.wrapping_add(used);
                    if color != 0 && number == 38 {
                        self.pen.ink = color;
                    } else if color != 0 {
                        self.pen.paper = color;
                    }
                }
                // Slanted, blinking, hidden and crossed out letters look as usual.
                _ => {}
            }
        }
    }
}

/// Keys that are no letters, as the keyboard and the desktop number them.
pub const UP: u8 = 1;
pub const DOWN: u8 = 2;
pub const RIGHT: u8 = 3;
pub const LEFT: u8 = 4;
pub const HOME: u8 = 5;
pub const END: u8 = 6;
pub const INSERT: u8 = 7;
pub const DELETE: u8 = 8;
pub const PAGE_UP: u8 = 9;
pub const PAGE_DOWN: u8 = 10;

/// What a terminal sends for such a key. Programs that draw the whole screen
/// ask for the second form of the cursor keys.
pub fn key(number: u8, application: bool) -> &'static [u8] {
    match (number, application) {
        (UP, false) => b"\x1b[A",
        (DOWN, false) => b"\x1b[B",
        (RIGHT, false) => b"\x1b[C",
        (LEFT, false) => b"\x1b[D",
        (HOME, false) => b"\x1b[H",
        (END, false) => b"\x1b[F",
        (UP, true) => b"\x1bOA",
        (DOWN, true) => b"\x1bOB",
        (RIGHT, true) => b"\x1bOC",
        (LEFT, true) => b"\x1bOD",
        (HOME, true) => b"\x1bOH",
        (END, true) => b"\x1bOF",
        (INSERT, _) => b"\x1b[2~",
        (DELETE, _) => b"\x1b[3~",
        (PAGE_UP, _) => b"\x1b[5~",
        (PAGE_DOWN, _) => b"\x1b[6~",
        _ => b"",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(text: &str) -> Vec<Command> {
        let mut parser = Parser::NEW;
        let mut seen = Vec::new();
        assert!(parser.idle());
        for ch in text.chars() {
            parser.feed(ch, &mut |command| seen.push(command));
        }
        seen
    }

    fn letters(text: &str) -> String {
        all(text).into_iter().filter_map(|command| if let Command::Text(ch) = command { Some(ch) } else { None }).collect()
    }

    #[test]
    fn letters_pass_and_sequences_never_show() {
        assert_eq!(letters("a\u{e9}\u{d55c}\r\n"), "a\u{e9}\u{d55c}\r\n");
        // Titles, unknown sequences, sequences with a byte in between, and a mouse report.
        assert_eq!(letters("x\x1b]0;a title\x07y\x1b]2;more\x1b\\z"), "xyz");
        assert_eq!(letters("a\x1b[?2004hb\x1b[2 qc\x1b[!pd\x1b[<0;1;2Me\x1b=f\x1b>g\x1b(Bh"), "abcdefgh");
        assert_eq!(letters("a\x1bPq#0;2;0;0;0\x1b\\b\x1b[38;2;1;2;3;4;5;6;7;8;9;10;11;12;13;14;15;16;17;18mc"), "abc");
        // A broken sequence ends at the next one or at a cancel, and a line
        // feed inside one still counts.
        assert_eq!(letters("a\x1b[12\x1b[1mb\x1b[3\nmc\x1b[5\x18d"), "ab\ncd");
    }

    #[test]
    fn movement_and_numbers() {
        assert_eq!(all("\x1b[A\x1b[0B\x1b[7C\x1b[12D"), [Command::Up(1), Command::Down(1), Command::Right(7), Command::Left(12)]);
        assert_eq!(all("\x1b[H\x1b[5;9H\x1b[;4f\x1b[3d\x1b[8G"), [
            Command::To(Some(0), Some(0)), Command::To(Some(4), Some(8)), Command::To(Some(0), Some(3)),
            Command::To(Some(2), None), Command::To(None, Some(7))]);
        assert_eq!(all("\x1b[2J\x1b[K\x1b[1K\x1b[3L\x1b[M\x1b[2@\x1b[P\x1b[4X\x1b[S\x1b[2T"), [
            Command::EraseScreen(2), Command::EraseLine(0), Command::EraseLine(1), Command::InsertLines(3),
            Command::DeleteLines(1), Command::InsertCells(2), Command::DeleteCells(1), Command::EraseCells(4),
            Command::ScrollUp(1), Command::ScrollDown(2)]);
        assert_eq!(all("\x1b[3;20r\x1b[r"), [Command::Region(2, 19), Command::Region(0, usize::MAX - 1)]);
        assert_eq!(all("\x1b[99999999999A"), [Command::Up(9999)]);
        assert_eq!(all("\x1b[Z\x1b[3Z\x1b[2Ix\x1b[7b"), [
            Command::BackTab(1), Command::BackTab(3), Command::Text('\t'), Command::Text('\t'), Command::Text('x'), Command::Repeat(7)]);
        assert_eq!(all("\x1bD\x1bM\x1bE\x1b[2E\x1b[F"), [
            Command::Index, Command::ReverseIndex, Command::Text('\r'), Command::Index, Command::LinesDown(2), Command::LinesUp(1)]);
    }

    #[test]
    fn switches_and_questions() {
        assert_eq!(all("\x1b[?1049h\x1b[?25l\x1b[?1;7h\x1b[4h"), [
            Command::Mode { number: 1049, dec: true, on: true }, Command::Mode { number: 25, dec: true, on: false },
            Command::Mode { number: 1, dec: true, on: true }, Command::Mode { number: 7, dec: true, on: true },
            Command::Mode { number: 4, dec: false, on: true }]);
        assert_eq!(all("\x1b[6n\x1b[5n\x1b[c\x1b[>c\x1b[0c\x1b[7n\x1b[>1c"), [
            Command::Ask(6), Command::Ask(5), Command::Ask(0), Command::Ask(1), Command::Ask(0)]);
        assert_eq!(all("\x1bc"), [Command::Reset]);
    }

    fn pens(text: &str) -> Vec<Look> {
        all(text).into_iter().filter_map(|command| if let Command::Pen(look) = command { Some(look) } else { None }).collect()
    }

    #[test]
    fn colors() {
        let look = |ink, paper| Look { ink, paper };
        assert_eq!(pens("\x1b[31m\x1b[1m\x1b[42m\x1b[0m\x1b[m"), [look(2, 0), look(10 | BOLD, 0), look(10 | BOLD, 3), look(0, 0), look(0, 0)]);
        assert_eq!(pens("\x1b[1;34;47m\x1b[22;39m\x1b[49m"), [look(13 | BOLD, 8), look(0, 8), look(0, 0)]);
        assert_eq!(pens("\x1b[97;100m\x1b[90m"), [look(16, 9), look(9, 9)]);
        // Bold without a color keeps the usual one, so that a row can tint it.
        // Faint letters are gray unless they have a color, and bold wins.
        assert_eq!(pens("\x1b[1m\x1b[2m\x1b[22;2m\x1b[33m\x1b[0;4m\x1b[1m\x1b[24m\x1b[21m"), [
            look(BOLD, 0), look(BOLD, 0), look(9, 0), look(4, 0), look(UNDERLINED, 0), look(UNDERLINED | BOLD, 0),
            look(BOLD, 0), look(UNDERLINED | BOLD, 0)]);
        // A sequence that only looks like colors is none.
        assert_eq!(pens("\x1b[>4;2m\x1b[?4m"), []);
        // Swapped colors, also for the usual ones.
        assert_eq!(pens("\x1b[7m\x1b[31m\x1b[44m\x1b[27m"), [look(SWAPPED, SWAPPED), look(SWAPPED, 2), look(5, 2), look(2, 5)]);
        assert_eq!(pens("\x1b[0;1;4;7m\x1b[32m"), [look(SWAPPED | BOLD | UNDERLINED, SWAPPED), look(SWAPPED | BOLD | UNDERLINED, 11)]);
        // 256 colors and colors by their parts become the nearest of sixteen.
        assert_eq!(pens("\x1b[38;5;1m\x1b[38;5;196m\x1b[48;5;21m\x1b[38;5;232m\x1b[38;5;255m\x1b[38;5;231m"), [
            look(2, 0), look(10, 0), look(10, 5), look(1, 5), look(8, 5), look(16, 5)]);
        assert_eq!(pens("\x1b[38;2;250;10;10m\x1b[48;2;0;0;0m\x1b[38:5:46m"), [look(10, 0), look(10, 1), look(11, 1)]);
        // A color that is cut short changes nothing and shows nothing.
        assert_eq!(pens("\x1b[38;5m\x1b[38m"), [look(0, 0), look(0, 0)]);
    }

    #[test]
    fn saved_pen_and_drawn_lines() {
        assert_eq!(all("\x1b[32m\x1b7\x1b[0m\x1b8"), [
            Command::Pen(Look { ink: 3, paper: 0 }), Command::Save, Command::Pen(Look::default()), Command::Restore,
            Command::Pen(Look { ink: 3, paper: 0 })]);
        assert_eq!(letters("q\x1b(0lqqk x mqqj\x1b(Bq"), "q┌──┐ │ └──┘q");
        assert_eq!(letters("\x1b(0a`~\x0e\x0f\x1b(B"), "▒◆·");
        assert_eq!(letters("\x1b(0fg{}yz|0_A1\x1b(Bfg"), "°±π£<>=█ A1fg");
        // A program that draws on the second screen leaves the pen of the
        // first one alone, whatever it remembers in between.
        let look = |ink| Command::Pen(Look { ink, paper: 0 });
        let (on, off) = (Command::Mode { number: 1049, dec: true, on: true }, Command::Mode { number: 1049, dec: true, on: false });
        assert_eq!(all("\x1b[33m\x1b[?1049h\x1b[35m\x1b7\x1b[?1049l"), [look(4), on, look(6), Command::Save, off, look(4)]);
        assert_eq!(all("\x1b[36m\x1b[?1048h\x1b[m\x1b[?1048l"), [look(7), Command::Save, look(0), Command::Restore, look(7)]);
    }

    #[test]
    fn keys() {
        assert_eq!(key(UP, false), b"\x1b[A");
        assert_eq!(key(UP, true), b"\x1bOA");
        assert_eq!(key(DELETE, true), b"\x1b[3~");
        assert_eq!(key(PAGE_DOWN, false), b"\x1b[6~");
        assert_eq!(key(0, false), b"");
        assert_eq!(key(99, true), b"");
    }

    #[test]
    fn any_bytes_are_safe() {
        // A stream of every byte value in changing order never leaves the tables.
        let mut parser = Parser::NEW;
        let mut state = 0x2545_f491_4f6c_dd1du64;
        let mut count = 0usize;
        for _ in 0..400_000 {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let byte = if state & 0x700 == 0 { 27 } else { (state >> 16) as u8 & 0x7f };
            parser.feed(byte as char, &mut |command| {
                if let Command::Pen(look) = command {
                    assert!(look.ink & COLOR <= SWAPPED && look.paper <= SWAPPED && look.ink & !(COLOR | BOLD | UNDERLINED) == 0);
                }
                count += 1;
            });
        }
        assert!(count > 100_000);
    }
}

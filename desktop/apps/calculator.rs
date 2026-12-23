//! Standard calculator on exact decimals, and a 64-bit programmer mode.
use crate::{
    decimal::{Decimal, Fault},
    edit::Text,
    gfx::{rect, Rect},
    icons::Icon,
    keys::Key,
    shared::Shared,
    typeface::Align,
    ui::{Kind, Ui},
};

const PLACES: usize = 16;

#[derive(Clone, Copy, PartialEq)]
enum Op {
    Add,
    Subtract,
    Multiply,
    Divide,
    And,
    Or,
    Xor,
    Left,
    Right,
}

impl Op {
    fn sign(self) -> &'static str {
        match self {
            Self::Add => " + ",
            Self::Subtract => " - ",
            Self::Multiply => " x ",
            Self::Divide => " / ",
            Self::And => " AND ",
            Self::Or => " OR ",
            Self::Xor => " XOR ",
            Self::Left => " << ",
            Self::Right => " >> ",
        }
    }
}

pub struct Calculator {
    coding: bool,
    entry: Text,
    /// Typing starts a new number instead of extending the shown one.
    fresh: bool,
    /// A value arrived after the last operator, so the next one resolves it.
    operand: bool,
    value: Decimal,
    left: Option<(Decimal, Op)>,
    note: Text,
    tape: [Text; 4],
    fault: Option<&'static str>,
    word: u64,
    word_left: Option<(u64, Op)>,
    base: u64,
}

impl Calculator {
    pub const fn new() -> Self {
        Self {
            coding: false,
            entry: Text::EMPTY,
            fresh: true,
            operand: false,
            value: Decimal::ZERO,
            left: None,
            note: Text::EMPTY,
            tape: [Text::EMPTY; 4],
            fault: None,
            word: 0,
            word_left: None,
            base: 10,
        }
    }

    fn clear(&mut self) {
        self.entry.clear();
        self.fresh = true;
        self.operand = false;
        self.value = Decimal::ZERO;
        self.left = None;
        self.note.clear();
        self.fault = None;
        self.word = 0;
        self.word_left = None;
    }

    fn shown(&self) -> Text {
        if self.entry.is_empty() { self.value.show(PLACES) } else { self.entry }
    }

    fn set(&mut self, result: Result<Decimal, Fault>) {
        match result {
            Ok(value) => self.value = value,
            Err(fault) => {
                self.clear();
                self.fault = Some(fault.message());
            }
        }
        self.entry.clear();
        self.fresh = true;
        self.operand = true;
    }

    fn apply(a: Decimal, op: Op, b: Decimal) -> Result<Decimal, Fault> {
        match op {
            Op::Add => a.add(b),
            Op::Subtract => a.subtract(b),
            Op::Multiply => a.multiply(b),
            _ => a.divide(b),
        }
    }

    fn record(&mut self, line: Text) {
        for i in (1..self.tape.len()).rev() {
            if let Some(before) = self.tape.get(i - 1).copied() {
                if let Some(slot) = self.tape.get_mut(i) {
                    *slot = before;
                }
            }
        }
        self.tape[0] = line;
    }

    fn digit(&mut self, text: &str) {
        self.fault = None;
        self.operand = true;
        if self.fresh {
            self.entry.clear();
            self.fresh = false;
            if self.left.is_none() {
                self.note.clear();
            }
        }
        let point = self.entry.as_bytes().iter().any(|&b| b == b'.');
        let digits = self.entry.as_bytes().iter().filter(|b| b.is_ascii_digit()).count();
        if (text == "." && point) || (text != "." && digits >= PLACES) {
            return;
        }
        if text == "." && self.entry.is_empty() {
            self.entry.push("0");
        }
        if self.entry.as_str() == "0" && text != "." {
            self.entry.clear();
        }
        self.entry.push(text);
        self.value = Decimal::parse(self.entry.as_str()).unwrap_or(self.value);
    }

    fn operate(&mut self, op: Op) {
        self.fault = None;
        // A second operator right after the first just replaces it.
        if let (Some((left, pending)), true) = (self.left, self.operand) {
            self.set(Self::apply(left, pending, self.value));
            if self.fault.is_some() {
                return;
            }
        }
        self.left = Some((self.value, op));
        self.note = self.value.show(PLACES);
        self.note.push(op.sign());
        self.entry.clear();
        self.fresh = true;
        self.operand = false;
    }

    fn equals(&mut self) {
        let Some((left, op)) = self.left.take() else {
            self.fresh = true; // the next digit starts a new number
            return;
        };
        let mut line = left.show(PLACES);
        line.push(op.sign()).push(self.value.show(PLACES).as_str()).push(" = ");
        self.set(Self::apply(left, op, self.value));
        if self.fault.is_none() {
            self.note = line;
            line.push(self.value.show(PLACES).as_str());
            self.record(line);
        }
    }

    fn standard(&mut self, key: &str) {
        match key {
            "clear" => self.clear(),
            "entry" => {
                self.fault = None;
                self.set(Ok(Decimal::ZERO));
            }
            "back" if !self.fresh => {
                let shown = self.entry;
                let text = shown.as_str();
                let rest = text.get(..text.len().saturating_sub(1)).unwrap_or_default();
                self.entry = Text::from(if rest == "-" { "" } else { rest });
                self.value = Decimal::parse(self.entry.as_str()).unwrap_or(Decimal::ZERO);
            }
            "back" => {}
            "+/-" if self.value.is_zero() => {}
            "+/-" => {
                self.value = self.value.negate();
                self.operand = true;
                let shown = self.entry;
                self.entry.clear();
                if !self.fresh {
                    match shown.as_str().strip_prefix('-') {
                        Some(rest) => self.entry.push(rest),
                        None => self.entry.push("-").push(shown.as_str()),
                    };
                }
            }
            "%" => {
                // A percentage of the left operand for sums, else a hundredth.
                let hundredth = Decimal::from_int(1).divide(Decimal::from_int(100));
                let part = hundredth.and_then(|h| self.value.multiply(h));
                self.set(match self.left {
                    Some((left, Op::Add | Op::Subtract)) => part.and_then(|p| left.multiply(p)),
                    _ => part,
                });
            }
            "root" => {
                let mut line = Text::from("sqrt(");
                line.push(self.value.show(PLACES).as_str()).push(") = ");
                self.set(self.value.root());
                if self.fault.is_none() && self.left.is_none() {
                    self.note = line;
                }
            }
            "square" => self.set(self.value.multiply(self.value)),
            "1/x" => self.set(Decimal::from_int(1).divide(self.value)),
            "+" => self.operate(Op::Add),
            "-" => self.operate(Op::Subtract),
            "x" => self.operate(Op::Multiply),
            "/" => self.operate(Op::Divide),
            "=" => self.equals(),
            _ => self.digit(key),
        }
    }

    fn programmer(&mut self, key: &str) {
        self.fault = None;
        if let Some(digit) = hex(key).filter(|&d| d < self.base) {
            if core::mem::take(&mut self.fresh) {
                self.word = 0;
            }
            self.operand = true;
            if let Some(next) = self.word.checked_mul(self.base).and_then(|n| n.checked_add(digit)) {
                self.word = next;
            }
            return;
        }
        let op = match key {
            "+" => Op::Add,
            "-" => Op::Subtract,
            "x" => Op::Multiply,
            "/" => Op::Divide,
            "AND" => Op::And,
            "OR" => Op::Or,
            "XOR" => Op::Xor,
            "<<" => Op::Left,
            ">>" => Op::Right,
            "=" => {
                if let Some((left, op)) = self.word_left.take() {
                    self.resolve(left, op);
                }
                return;
            }
            "NOT" => {
                self.word = !self.word;
                self.fresh = true;
                self.operand = true;
                return;
            }
            "clear" => return self.clear(),
            "back" => {
                if !self.fresh {
                    self.word /= self.base.max(2);
                }
                return;
            }
            _ => return,
        };
        if let (Some((left, pending)), true) = (self.word_left, self.operand) {
            self.resolve(left, pending);
            if self.fault.is_some() {
                return;
            }
        }
        self.word_left = Some((self.word, op));
        self.note = self.digits(self.word, self.base);
        self.note.push(op.sign());
        self.fresh = true;
        self.operand = false;
    }

    fn resolve(&mut self, left: u64, op: Op) {
        let right = self.word;
        // Results wrap at 64 bits, as machine arithmetic does.
        let result = match op {
            Op::Add => Some(left.wrapping_add(right)),
            Op::Subtract => Some(left.wrapping_sub(right)),
            Op::Multiply => Some(left.wrapping_mul(right)),
            Op::Divide => left.checked_div(right),
            Op::And => Some(left & right),
            Op::Or => Some(left | right),
            Op::Xor => Some(left ^ right),
            Op::Left => Some(if right < 64 { left << right } else { 0 }),
            Op::Right => Some(if right < 64 { left >> right } else { 0 }),
        };
        self.fresh = true;
        self.operand = true;
        self.note.clear();
        match result {
            Some(value) => self.word = value,
            None => {
                self.clear();
                self.fault = Some(Fault::DivideByZero.message());
            }
        }
    }

    fn digits(&self, value: u64, base: u64) -> Text {
        let base = base.max(2);
        let mut place = 1u64;
        while value / place.max(1) >= base {
            place *= base;
        }
        let mut out = Text::EMPTY;
        while place != 0 {
            let digit = (value / place.max(1) % base) as usize;
            out.push("0123456789ABCDEF".get(digit..digit + 1).unwrap_or("?"));
            place /= base;
        }
        out
    }

    pub fn run(&mut self, ui: &mut Ui, shared: &mut Shared, area: Rect) {
        let look = ui.look;
        let c = look.c;
        let mut area = area.shrink(look.u(12));
        let mode = ui.segments(area.cut_top(look.u(30)), &["Standard", "Programmer"], self.coding as usize) == 1;
        if mode != self.coding {
            self.coding = mode;
            self.clear();
            ui.touch();
        }
        area.cut_top(look.u(8));

        // Display.
        let screen = area.cut_top(look.u(if self.coding { 146 } else { 112 }));
        ui.card(screen, c.field);
        let mut inner = screen.shrink(look.u(10));
        if self.coding {
            let (text, color) = self.fault.map_or((self.note.as_str(), c.muted), |fault| (fault, c.accent));
            ui.styled(&look.small, inner.cut_top(look.u(14)), text, color, Align::Right);
            for (name, base) in [("HEX", 16), ("DEC", 10), ("OCT", 8), ("BIN", 2)] {
                let line = inner.cut_top(look.u(28));
                let reply = ui.row(line, self.base == base);
                if reply.clicked {
                    self.base = base;
                    self.fresh = true;
                }
                ui.styled(&look.small, rect(line.x + look.u(8), line.y, look.u(36), line.h), name, c.muted, Align::Left);
                let value = self.digits(self.word, base);
                let mut text = value;
                if base == 2 && value.as_bytes().len() > 24 {
                    // Show the low bits when the full pattern cannot fit.
                    text = Text::from("..");
                    text.push(value.as_str().get(value.as_bytes().len() - 24..).unwrap_or_default());
                }
                let face = if self.base == base { &look.bold } else { &look.body };
                ui.styled(face, rect(line.x + look.u(44), line.y, line.w - look.u(52), line.h), text.as_str(), c.text, Align::Right);
            }
        } else {
            // The newest entry repeats a finished note, so start below it.
            let skip = self.note.as_str().ends_with("= ") as usize;
            for i in [skip + 1, skip] {
                let line = self.tape.get(i).copied().unwrap_or(Text::EMPTY);
                ui.styled(&look.small, inner.cut_top(look.u(16)), line.as_str(), crate::gfx::blend(c.field, c.muted, 170), Align::Right);
            }
            ui.styled(&look.body, inner.cut_top(look.u(20)), self.note.as_str(), c.muted, Align::Right);
            let shown = self.shown();
            let (text, color) = match self.fault {
                Some(fault) => (fault, c.accent),
                None => (shown.as_str(), c.text),
            };
            let face = if look.big.width(text) <= inner.w { &look.big } else if look.title.width(text) <= inner.w { &look.title } else { &look.body };
            ui.styled(face, inner, text, color, Align::Right);
        }
        area.cut_top(look.u(10));

        let (keys, columns): (&[(&str, &str)], i32) = if self.coding { (&PROGRAMMER, 5) } else { (&STANDARD, 4) };
        let rows = keys.len() as i32 / columns;
        let mut pressed: Option<&str> = None;
        for (i, &(label, action)) in keys.iter().enumerate() {
            let (column, row) = (i as i32 % columns, i as i32 / columns);
            if action.is_empty() {
                continue; // covered by the wide equals key before it
            }
            let wide = keys.get(i + 1).is_some_and(|next| next.1.is_empty());
            let span = if wide { 2 } else { 1 };
            let (x, y) = (area.x + area.w * column / columns, area.y + area.h * row / rows);
            let cell = rect(x, y, area.w * (column + span) / columns - (x - area.x), area.h * (row + 1) / rows - (y - area.y)).shrink(look.u(2));
            // Digits outside the chosen base stay visible but inactive.
            let usable = !self.coding || hex(action).map_or(true, |d| d < self.base);
            let kind = if action == "=" { Kind::Primary } else { Kind::Plain };
            let icon = if action == "back" { Some(Icon::Back) } else { None };
            if ui.button(cell, icon, label, kind, usable) {
                pressed = Some(action);
            }
            if action == "root" && ui.painting() {
                // The root sign is drawn because the font does not include it.
                let size = look.u(18);
                let spot = cell.middle(size, size);
                crate::typeface::stroke(ui.g, "0,9 2.6,9 5,14 8.4,2 16,2 / 10,6 15,13 / 15,6 10,13", spot.x as f32, spot.y as f32, size as f32 / 16.0, 1.5, c.text);
            }
        }
        if let Some(press) = ui.key() {
            let action = match press.key {
                Key::Enter => "=",
                Key::Escape => "clear",
                Key::Backspace => "back",
                Key::Delete => "entry",
                _ => press.typed().map_or("", typed),
            };
            if press.ctrl(b'c') {
                let shown = if self.coding { self.digits(self.word, self.base) } else { self.shown() };
                ui.clip.set(shown.as_str());
                shared.toast(crate::shared::Tone::Good, &["Copied ", shown.as_str()]);
                ui.handled = true;
            }
            if !action.is_empty() {
                pressed = Some(action);
                ui.handled = true;
                ui.touch();
            }
        }
        if let Some(action) = pressed {
            if self.coding { self.programmer(action) } else if hex(action).map_or(true, |d| d < 10) { self.standard(action) }
        }
    }
}

/// Value of a single hexadecimal digit key.
fn hex(action: &str) -> Option<u64> {
    let byte = action.bytes().next().filter(|_| action.len() == 1)?;
    (byte as char).to_digit(16).map(u64::from)
}

/// Keypad action for a typed character.
fn typed(ch: char) -> &'static str {
    const DIGITS: [&str; 16] = ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "A", "B", "C", "D", "E", "F"];
    match ch {
        '+' => "+",
        '-' => "-",
        '*' => "x",
        '/' => "/",
        '%' => "%",
        '=' => "=",
        '.' | ',' => ".",
        '&' => "AND",
        '|' => "OR",
        '^' => "XOR",
        '~' => "NOT",
        '<' => "<<",
        '>' => ">>",
        _ => ch.to_digit(16).and_then(|d| DIGITS.get(d as usize)).copied().unwrap_or(""),
    }
}

/// Label and action of each key, row by row.
const STANDARD: [(&str, &str); 24] = [
    ("%", "%"), ("CE", "entry"), ("C", "clear"), ("", "back"),
    ("1/x", "1/x"), ("x\u{b2}", "square"), ("", "root"), ("/", "/"),
    ("7", "7"), ("8", "8"), ("9", "9"), ("x", "x"),
    ("4", "4"), ("5", "5"), ("6", "6"), ("-", "-"),
    ("1", "1"), ("2", "2"), ("3", "3"), ("+", "+"),
    ("+/-", "+/-"), ("0", "0"), (".", "."), ("=", "="),
];
const PROGRAMMER: [(&str, &str); 30] = [
    ("A", "A"), ("AND", "AND"), ("OR", "OR"), ("XOR", "XOR"), ("", "back"),
    ("B", "B"), ("NOT", "NOT"), ("<<", "<<"), (">>", ">>"), ("Clear", "clear"),
    ("C", "C"), ("7", "7"), ("8", "8"), ("9", "9"), ("/", "/"),
    ("D", "D"), ("4", "4"), ("5", "5"), ("6", "6"), ("x", "x"),
    ("E", "E"), ("1", "1"), ("2", "2"), ("3", "3"), ("-", "-"),
    ("F", "F"), ("0", "0"), ("=", "="), ("", ""), ("+", "+"),
];

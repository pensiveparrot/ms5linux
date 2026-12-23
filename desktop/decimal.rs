//! Exact decimal arithmetic with 32 significant digits. Results that need
//! more digits round half to even. No binary fractions are involved.
use crate::edit::Text;

pub const DIGITS: usize = 32;
/// Room for a full product or an aligned sum before rounding.
const WIDE: usize = 2 * DIGITS + 4;
/// Largest accepted power of ten, positive or negative.
const REACH: i32 = 99;

/// Value = digits * 10^exponent. Digits run from least to most significant.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Decimal {
    negative: bool,
    digits: [u8; DIGITS],
    exponent: i32,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Fault {
    DivideByZero,
    TooLarge,
    NegativeRoot,
}

impl Fault {
    pub fn message(self) -> &'static str {
        match self {
            Self::DivideByZero => "Cannot divide by zero",
            Self::TooLarge => "Result is too large",
            Self::NegativeRoot => "Root of a negative number",
        }
    }
}

type Wide = [u8; WIDE];

fn digit(digits: &[u8], at: usize) -> u8 {
    digits.get(at).copied().unwrap_or(0)
}

fn length(digits: &[u8]) -> usize {
    digits.iter().rposition(|&d| d != 0).map_or(0, |i| i + 1)
}

impl Decimal {
    pub const ZERO: Self = Self { negative: false, digits: [0; DIGITS], exponent: 0 };

    pub fn from_int(value: u32) -> Self {
        let mut out = Self::ZERO;
        let mut rest = value;
        for slot in &mut out.digits {
            *slot = (rest % 10) as u8;
            rest /= 10;
        }
        out.tidy()
    }

    pub fn is_zero(&self) -> bool {
        length(&self.digits) == 0
    }

    pub fn negate(mut self) -> Self {
        self.negative = !self.negative && !self.is_zero();
        self
    }

    /// Drop trailing zeros so equal values share one representation.
    fn tidy(mut self) -> Self {
        if self.is_zero() {
            return Self::ZERO;
        }
        while self.digits[0] == 0 {
            for i in 1..DIGITS {
                let next = digit(&self.digits, i);
                if let Some(slot) = self.digits.get_mut(i - 1) {
                    *slot = next;
                }
            }
            self.digits[DIGITS - 1] = 0;
            self.exponent += 1;
        }
        self
    }

    fn pack(negative: bool, wide: &Wide, exponent: i32, sticky: bool) -> Result<Self, Fault> {
        Self::round(negative, wide, exponent, sticky, DIGITS)
    }

    /// Keep the leading digits of a wide result and round half to even.
    /// Sticky marks nonzero digits already lost below the array.
    fn round(negative: bool, wide: &Wide, exponent: i32, sticky: bool, places: usize) -> Result<Self, Fault> {
        let places = places.min(DIGITS).max(1);
        let drop = length(wide).saturating_sub(places);
        let mut out = Self { negative, digits: [0; DIGITS], exponent: exponent + drop as i32 };
        for (i, slot) in out.digits.iter_mut().enumerate() {
            *slot = digit(wide, i + drop);
        }
        if drop != 0 {
            let half = digit(wide, drop - 1);
            let rest = sticky || wide.iter().take(drop - 1).any(|&d| d != 0);
            let mut carry = (half > 5 || (half == 5 && (rest || out.digits[0] % 2 == 1))) as u8;
            for slot in &mut out.digits {
                *slot += carry;
                carry = *slot / 10;
                *slot %= 10;
            }
            if carry != 0 {
                // Every digit was nine and is now zero.
                out.digits[DIGITS - 1] = 1;
                out.exponent += 1;
            }
        }
        let out = out.tidy();
        if out.is_zero() || out.magnitude() < -REACH {
            return Ok(Self::ZERO);
        }
        if out.magnitude() > REACH { Err(Fault::TooLarge) } else { Ok(out) }
    }

    /// Power of ten of the leading digit.
    fn magnitude(&self) -> i32 {
        length(&self.digits) as i32 - 1 + self.exponent
    }

    /// Compare absolute values.
    fn below(&self, other: &Self) -> bool {
        if self.is_zero() || other.is_zero() {
            return !other.is_zero();
        }
        if self.magnitude() != other.magnitude() {
            return self.magnitude() < other.magnitude();
        }
        let (a, b) = (length(&self.digits), length(&other.digits));
        for i in 1..=DIGITS {
            let left = if i <= a { digit(&self.digits, a - i) } else { 0 };
            let right = if i <= b { digit(&other.digits, b - i) } else { 0 };
            if left != right {
                return left < right;
            }
        }
        false
    }

    pub fn add(self, other: Self) -> Result<Self, Fault> {
        if self.is_zero() {
            return Ok(other);
        }
        if other.is_zero() {
            return Ok(self);
        }
        let (big, small) = if self.below(&other) { (other, self) } else { (self, other) };
        // Align to the smaller exponent unless the small value is far below.
        let base = small.exponent.max(big.magnitude() - (WIDE as i32 - 2)).min(big.exponent);
        let mut wide = [0u8; WIDE];
        let lift = (big.exponent - base) as usize;
        for (i, &d) in big.digits.iter().enumerate() {
            if let Some(slot) = wide.get_mut(i + lift) {
                *slot = d;
            }
        }
        let subtract = big.negative != small.negative;
        let shift = small.exponent - base;
        let mut carry = 0i8;
        let mut lost = false;
        for (i, &d) in small.digits.iter().enumerate() {
            if (i as i32) + shift < 0 && d != 0 {
                lost = true;
            }
        }
        for (i, slot) in wide.iter_mut().enumerate() {
            let from = i as i32 - shift;
            let d = if from >= 0 { digit(&small.digits, from as usize) as i8 } else { 0 };
            let mut value = *slot as i8 + if subtract { -d - carry } else { d + carry };
            carry = 0;
            if value < 0 {
                value += 10;
                carry = 1;
            } else if value > 9 {
                value -= 10;
                carry = 1;
            }
            *slot = value as u8;
        }
        Self::pack(big.negative, &wide, base, lost)
    }

    pub fn subtract(self, other: Self) -> Result<Self, Fault> {
        self.add(other.negate())
    }

    pub fn multiply(self, other: Self) -> Result<Self, Fault> {
        let mut wide = [0u32; WIDE];
        for (i, &a) in self.digits.iter().enumerate() {
            for (j, &b) in other.digits.iter().enumerate() {
                if let Some(slot) = wide.get_mut(i + j) {
                    *slot += a as u32 * b as u32;
                }
            }
        }
        let mut digits = [0u8; WIDE];
        let mut carry = 0;
        for (slot, value) in digits.iter_mut().zip(wide) {
            let total = value + carry;
            *slot = (total % 10) as u8;
            carry = total / 10;
        }
        Self::pack(self.negative != other.negative, &digits, self.exponent + other.exponent, false)
    }

    pub fn divide(self, other: Self) -> Result<Self, Fault> {
        if other.is_zero() {
            return Err(Fault::DivideByZero);
        }
        if self.is_zero() {
            return Ok(self);
        }
        // Schoolbook division, one digit past the precision for rounding.
        let divisor = other.digits;
        let mut rest = [0u8; DIGITS + 1];
        let mut quotient = [0u8; WIDE];
        let used = length(&self.digits);
        let places = DIGITS + 2 + length(&divisor);
        for step in 0..used + places {
            for i in (1..rest.len()).rev() {
                let lower = digit(&rest, i - 1);
                if let Some(slot) = rest.get_mut(i) {
                    *slot = lower;
                }
            }
            rest[0] = if step < used { digit(&self.digits, used - 1 - step) } else { 0 };
            let mut count = 0;
            while !less(&rest, &divisor) {
                take(&mut rest, &divisor);
                count += 1;
            }
            for i in (1..WIDE).rev() {
                let lower = digit(&quotient, i - 1);
                if let Some(slot) = quotient.get_mut(i) {
                    *slot = lower;
                }
            }
            quotient[0] = count;
            // Stop once enough digits exist, before the array can overflow.
            if step + 1 >= used && length(&quotient) > DIGITS {
                let exponent = self.exponent - other.exponent - (step + 1 - used) as i32;
                return Self::pack(self.negative != other.negative, &quotient, exponent, rest.iter().any(|&d| d != 0));
            }
            if step + 1 >= used && rest.iter().all(|&d| d == 0) {
                let exponent = self.exponent - other.exponent - (step + 1 - used) as i32;
                return Self::pack(self.negative != other.negative, &quotient, exponent, false);
            }
        }
        Self::pack(self.negative != other.negative, &quotient, self.exponent - other.exponent - places as i32, true)
    }

    pub fn root(self) -> Result<Self, Fault> {
        if self.negative {
            return Err(Fault::NegativeRoot);
        }
        if self.is_zero() {
            return Ok(self);
        }
        // Newton's method from a power of ten near the answer. The error
        // roughly squares each round once the guess is close.
        let mut guess = Self { negative: false, digits: [0; DIGITS], exponent: self.magnitude().div_euclid(2) };
        guess.digits[0] = 3;
        let half = Self { negative: false, digits: { let mut d = [0; DIGITS]; d[0] = 5; d }, exponent: -1 };
        for _ in 0..12 {
            let next = guess.add(self.divide(guess)?)?.multiply(half)?;
            if next == guess {
                break;
            }
            guess = next;
        }
        // Prefer a shorter exact root over a value one unit away.
        let rounded = guess.round_to(DIGITS - 3)?;
        if rounded.multiply(rounded)? == self { Ok(rounded) } else { Ok(guess) }
    }

    /// Keep at most this many significant digits.
    pub fn round_to(self, places: usize) -> Result<Self, Fault> {
        let mut wide = [0u8; WIDE];
        for (slot, &d) in wide.iter_mut().zip(&self.digits) {
            *slot = d;
        }
        Self::round(self.negative, &wide, self.exponent, false, places)
    }

    /// Parse what the keypad can produce: digits with at most one point.
    pub fn parse(text: &str) -> Option<Self> {
        let (negative, body) = match text.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, text),
        };
        let mut out = Self::ZERO;
        let mut point = false;
        let mut any = false;
        for byte in body.bytes() {
            match byte {
                b'.' if !point => point = true,
                b'0'..=b'9' => {
                    any = true;
                    if out.digits[DIGITS - 1] != 0 {
                        return None;
                    }
                    for i in (1..DIGITS).rev() {
                        let lower = digit(&out.digits, i - 1);
                        if let Some(slot) = out.digits.get_mut(i) {
                            *slot = lower;
                        }
                    }
                    out.digits[0] = byte - b'0';
                    out.exponent -= point as i32;
                }
                _ => return None,
            }
        }
        out.negative = negative;
        let zero = out.is_zero();
        let mut out = out.tidy();
        out.negative &= !zero;
        any.then_some(out)
    }

    /// Plain digits when they fit, otherwise scientific notation.
    pub fn show(self, places: usize) -> Text {
        let value = self.round_to(places).unwrap_or(self);
        let mut out = Text::EMPTY;
        if value.negative {
            out.push("-");
        }
        let used = length(&value.digits);
        let high = value.magnitude();
        if used == 0 {
            out.push("0");
            return out;
        }
        if high >= places as i32 || high < -8 {
            for i in (0..used).rev() {
                out.number(digit(&value.digits, i) as u64);
                if i + 1 == used && used > 1 {
                    out.push(".");
                }
            }
            out.push("e").push(if high < 0 { "-" } else { "" }).number(high.unsigned_abs() as u64);
            return out;
        }
        let mut place = high.max(0);
        while place >= value.exponent.min(0) {
            if place == -1 {
                out.push(".");
            }
            let at = place - value.exponent;
            out.number(if at >= 0 { digit(&value.digits, at as usize) as u64 } else { 0 });
            place -= 1;
        }
        out
    }
}

fn less(a: &[u8], b: &[u8]) -> bool {
    for i in (0..a.len().max(b.len())).rev() {
        let (x, y) = (digit(a, i), digit(b, i));
        if x != y {
            return x < y;
        }
    }
    false
}

fn take(a: &mut [u8], b: &[u8]) {
    let mut borrow = 0;
    for (i, slot) in a.iter_mut().enumerate() {
        let need = digit(b, i) + borrow;
        borrow = (*slot < need) as u8;
        *slot = *slot + 10 * borrow - need;
    }
}

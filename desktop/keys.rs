//! Turns raw scan code events into named keys with modifiers.
use crate::abi;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Key {
    Char(char),
    Jamo(u8),
    Enter,
    Escape,
    Backspace,
    Delete,
    Tab,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
    F(u8),
    Super,
    Menu,
    None,
}

#[derive(Clone, Copy, PartialEq, Default, Debug)]
pub struct Mods {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub logo: bool,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Press {
    pub key: Key,
    pub mods: Mods,
    /// Letter on the key regardless of layout, for shortcuts.
    pub letter: u8,
    /// Event code the console shell expects, or zero.
    pub code: u32,
}

/// Physical US letters and digits by scan code.
const PLAIN: &[u8; 58] = b"\0\01234567890-=\0\0qwertyuiop[]\0\0asdfghjkl;'`\0\\zxcvbnm,./\0*\0 ";
const KEYPAD: &[u8; 13] = b"789-456+1230.";

#[derive(Default)]
pub struct Keyboard {
    pub mods: Mods,
    /// Super opens the menu only when released without another key.
    pub tapped: bool,
}

pub enum Change {
    Press(Press),
    /// A modifier or the logo key came up.
    Release(Key),
    Nothing,
}

impl Keyboard {
    pub fn feed(&mut self, event: u64) -> Change {
        let down = event & 255 == abi::KEY_DOWN;
        let scan = (event >> 8) as u8;
        let extended = event & abi::KEY_EXTENDED != 0;
        let code = (event >> 32) as u32;
        let flag = match (scan, extended) {
            (0x2a | 0x36, false) => &mut self.mods.shift,
            (0x2a | 0x36, true) => return Change::Nothing, // fake shift prefix
            (0x1d, _) => &mut self.mods.ctrl,
            (0x38, _) => {
                self.mods.alt = down;
                return if down { Change::Nothing } else { Change::Release(Key::None) };
            }
            (0x5b | 0x5c, true) => {
                self.mods.logo = down;
                if down {
                    self.tapped = true;
                    return Change::Nothing;
                }
                return if core::mem::take(&mut self.tapped) { Change::Release(Key::Super) } else { Change::Nothing };
            }
            _ => {
                if !down {
                    return Change::Nothing;
                }
                self.tapped = false;
                return Change::Press(self.press(scan, extended, code));
            }
        };
        *flag = down;
        Change::Nothing
    }

    fn press(&self, scan: u8, extended: bool, code: u32) -> Press {
        let plain = PLAIN.get(scan as usize).copied().unwrap_or(0);
        let key = match (scan, extended) {
            (0x01, false) => Key::Escape,
            (0x0e, false) => Key::Backspace,
            (0x0f, false) => Key::Tab,
            (0x1c, _) => Key::Enter,
            (0x3b..=0x44, false) => Key::F(scan - 0x3a),
            (0x57 | 0x58, false) => Key::F(scan - 0x4c),
            (0x47, true) => Key::Home,
            (0x48, true) => Key::Up,
            (0x49, true) => Key::PageUp,
            (0x4b, true) => Key::Left,
            (0x4d, true) => Key::Right,
            (0x4f, true) => Key::End,
            (0x50, true) => Key::Down,
            (0x51, true) => Key::PageDown,
            (0x53, true) => Key::Delete,
            (0x5d, true) => Key::Menu,
            (0x35, true) => Key::Char('/'),
            (0x47..=0x53, false) => {
                Key::Char(KEYPAD.get(scan as usize - 0x47).copied().unwrap_or(b'0') as char)
            }
            _ if (512..640).contains(&code) => Key::Jamo((code - 512) as u8),
            _ => character(code).map_or(Key::None, Key::Char),
        };
        // The keypad has no console code of its own.
        let code = match key {
            Key::Char(ch) if code == 0 => ch as u32,
            _ => code,
        };
        Press { key, mods: self.mods, letter: plain, code }
    }
}

/// Unpack the kernel's little-endian UTF-8 event into a printable scalar.
fn character(code: u32) -> Option<char> {
    let bytes = code.to_le_bytes();
    let used = bytes.iter().position(|&b| b == 0).unwrap_or(4);
    let ch = crate::typeface::text_of(bytes.get(..used)?).chars().next()?;
    crate::utf8::printable(ch).then_some(ch)
}

impl Press {
    /// True for Ctrl with the given US letter and no other modifier but Shift.
    pub fn ctrl(&self, letter: u8) -> bool {
        self.mods.ctrl && !self.mods.alt && !self.mods.logo && self.letter == letter
    }

    pub fn typed(&self) -> Option<char> {
        match self.key {
            Key::Char(ch) if !self.mods.ctrl && !self.mods.alt && !self.mods.logo => Some(ch),
            _ => None,
        }
    }
}

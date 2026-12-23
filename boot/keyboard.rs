//! Decode the translated PS/2 keyboard on the VirtualBox PC profile.
use crate::term;
use core::arch::asm;

static mut SHIFT: u8 = 0;
static mut CAPS: bool = false;
static mut CAPS_DOWN: bool = false;

#[derive(Clone, Copy)]
pub enum Layout {
    Us,
    Uk,
    Dvorak,
    Greek,
    Korean,
}

static mut LAYOUT: Layout = Layout::Us;
static mut EXT: bool = false;
static mut ALT: bool = false;
// F2 starts a physical-key hexadecimal sequence independent of the layout.
static mut COMPOSE: Option<(u32, u8)> = None;

fn read(port: u16) -> u8 {
    let value;
    unsafe {
        asm!("in al, dx",in("dx")port,out("al")value,options(nomem,nostack));
    }
    value
}

pub fn send(port: u16, byte: u8) -> bool {
    for _ in 0..100000 {
        if read(0x64) & 2 == 0 {
            unsafe {
                asm!("out dx, al", in("dx")port,in("al")byte,options(nomem,nostack));
            }
            return true;
        }
    }
    false
}

pub fn init() -> bool {
    // Enable the keyboard clock and translated scan set 1, with IRQs masked.
    if !send(0x64, 0xad) || !send(0x64, 0xa7) {
        return false;
    }
    for _ in 0..64 {
        if read(0x64) & 1 == 0 {
            break;
        }
        read(0x60);
    }
    send(0x64, 0x60) && send(0x60, 0x64) && send(0x64, 0xae) && send(0x60, 0xf4)
}

const KEYS: &[u8] = b"\0\x1b1234567890-=\x08\tqwertyuiop[]\r\0asdfghjkl;'`\0\\zxcvbnm,./\0*\0 ";
const UPPER: &[u8] = b"\0\x1b!@#$%^&*()_+\x08\tQWERTYUIOP{}\r\0ASDFGHJKL:\"~\0|ZXCVBNM<>?\0*\0 ";

const DVORAK: &[u8] =
    b"\0\x1b1234567890[]\x08\t',.pyfgcrl/=\r\0aoeuidhtns-\x60\0\\;qjkxbmwvz\0*\0 ";
const DVORAK_SHIFT: &[u8] =
    b"\0\x1b!@#$%^&*(){}\x08\t\"<>PYFGCRL?+\r\0AOEUIDHTNS_~\0|:QJKXBMWVZ\0*\0 ";
const _: () = assert!(DVORAK.len() == KEYS.len() && DVORAK_SHIFT.len() == KEYS.len());

impl Layout {
    fn key(self, scan: u8, shift: bool, caps: bool) -> Option<char> {
        let i = scan as usize;
        let (plain, upper) = match self {
            Self::Dvorak => (*DVORAK.get(i)?, *DVORAK_SHIFT.get(i)?),
            Self::Uk => match scan {
                0x03 => (b'2', b'"'),
                0x04 => (b'3', 0xa3),
                0x28 => (b'\'', b'@'),
                0x29 => (b'\x60', 0xac),
                0x2b => (b'#', b'~'),
                0x56 => (b'\\', b'|'),
                _ => (*KEYS.get(i)?, *UPPER.get(i)?),
            },
            Self::Greek => {
                // Physical US letter positions. Enter combining marks after the vowel.
                let key = *KEYS.get(i)?;
                if key == b';' {
                    return Some(if shift { '\u{308}' } else { '\u{301}' });
                }
                if key == b'q' {
                    return Some(if shift { ':' } else { ';' });
                }
                if key.is_ascii_lowercase() {
                    let letters = if shift ^ caps {
                        "ΑΒΨΔΕΦΓΗΙΞΚΛΜΝΟΠ ΡΣΤΘΩΣΧΥΖ"
                    } else {
                        "αβψδεφγηιξκλμνοπ ρστθωςχυζ"
                    };
                    return letters.chars().nth(key.wrapping_sub(b'a') as usize);
                }
                (key, *UPPER.get(i)?)
            }
            Self::Us | Self::Korean => (*KEYS.get(i)?, *UPPER.get(i)?),
        };
        let byte = if shift ^ (caps && plain.is_ascii_lowercase()) {
            upper
        } else {
            plain
        };
        (byte != 0).then_some(byte as char)
    }
}

impl Layout {
    pub fn parse(name: &[u8]) -> Option<Self> {
        match name {
            b"us" => Some(Self::Us),
            b"uk" => Some(Self::Uk),
            b"korean" => Some(Self::Korean),
            b"greek" => Some(Self::Greek),
            b"dvorak" => Some(Self::Dvorak),
            _ => None,
        }
    }

    pub fn record(self) -> &'static [u8] {
        match self {
            Self::Us => b"MS5LAYOUT1 us",
            Self::Uk => b"MS5LAYOUT1 uk",
            Self::Korean => b"MS5LAYOUT1 korean",
            Self::Greek => b"MS5LAYOUT1 greek",
            Self::Dvorak => b"MS5LAYOUT1 dvorak",
        }
    }

    pub fn decode(record: &[u8]) -> Option<Self> {
        Self::parse(record.strip_prefix(b"MS5LAYOUT1 ")?)
    }

    // Shell dispatch and IRQ1 are serialized on the boot CPU.
    pub fn current() -> Self {
        unsafe { LAYOUT }
    }

    pub fn select(self) {
        unsafe { LAYOUT = self; }
        self.report();
    }

    /// Stable numbering shared with the desktop settings page.
    pub fn index(self) -> u32 {
        self as u32
    }

    pub fn from_index(index: usize) -> Option<Self> {
        [Self::Us, Self::Uk, Self::Dvorak, Self::Greek, Self::Korean].get(index).copied()
    }

    pub fn apply(self) {
        unsafe { LAYOUT = self; }
    }

    pub fn report(self) {
        crate::serial::print(b"layout: ");
        crate::serial::print(self.record().strip_prefix(b"MS5LAYOUT1 ").unwrap_or_default());
        crate::serial::print(b"\r\n");
    }
}

pub fn enable_irq() -> bool {
    // Consume the enable-scanning ACK before unmasking the keyboard.
    for _ in 0..100000 {
        if read(0x64) & 1 != 0 {
            return read(0x60) == 0xfa && send(0x64, 0x60) && send(0x60, 0x65);
        }
    }
    false
}

pub enum Key {
    Text(char),
    Korean(u8),
    Commit,
    /// A key that is no letter, by its number in term.rs.
    Other(u8),
}

/// Does the controller hold a byte that nobody has fetched?
pub fn waiting() -> bool {
    let status = read(0x64);
    status != 0xff && status & 1 != 0
}

/// One byte from the controller and whether the pointer port produced it.
/// Bytes with a parity or timeout error are consumed and skipped.
pub fn poll() -> Option<(u8, bool)> {
    for _ in 0..32 {
        let status = read(0x64);
        if status == 0xff || status & 1 == 0 {
            return None;
        }
        let byte = read(0x60);
        if status & 0xc0 == 0 {
            return Some((byte, status & 0x20 != 0));
        }
    }
    None
}

/// A Shift key is held down.
pub fn shifted() -> bool {
    unsafe { SHIFT != 0 }
}

/// True after an extended prefix, until the next scan code arrives.
pub fn extended() -> bool {
    unsafe { EXT }
}

/// Feed one scan code. The loop only lets the arms below finish early.
pub fn decode(scan: u8) -> Option<Key> {
    for _ in 0..1 {
        unsafe {
            let compose = COMPOSE;
            if scan & 0x7f == 0x38 {
                ALT = scan == 0x38; // either Alt key
            }
            if scan == 0xe0 {
                EXT = true;
                continue;
            }
            if EXT {
                EXT = false;
                if compose.is_none() {
                    match scan {
                        0x1c => return Some(Key::Text('\r')),
                        0x47 => return Some(Key::Other(term::HOME)),
                        0x48 => return Some(Key::Other(term::UP)),
                        0x49 => return Some(Key::Other(term::PAGE_UP)),
                        0x4b => return Some(Key::Other(term::LEFT)),
                        0x4d => return Some(Key::Other(term::RIGHT)),
                        0x4f => return Some(Key::Other(term::END)),
                        0x50 => return Some(Key::Other(term::DOWN)),
                        0x51 => return Some(Key::Other(term::PAGE_DOWN)),
                        0x52 => return Some(Key::Other(term::INSERT)),
                        0x53 => return Some(Key::Other(term::DELETE)),
                        _ => {}
                    }
                }
                continue;
            }
            match scan {
                0x2a => SHIFT |= 1,
                0x36 => SHIFT |= 2,
                0xaa => SHIFT &= !1,
                0xb6 => SHIFT &= !2,
                0x3a if !CAPS_DOWN => {
                    CAPS_DOWN = true;
                    CAPS = !CAPS;
                }
                0xba => CAPS_DOWN = false,
                // Alt+F4 and other window keys must not change the layout.
                0x3b | 0x3d | 0x3e if !ALT => {
                    let finish = matches!(LAYOUT, Layout::Korean);
                    COMPOSE = None;
                    LAYOUT = if scan == 0x3b {
                        Layout::Us
                    } else if scan == 0x3e {
                        Layout::Korean
                    } else {
                        Layout::Greek
                    };
                    CAPS = false;
                    CAPS_DOWN = false;
                    SHIFT = 0;
                    if finish {
                        return Some(Key::Commit);
                    }
                }
                // Plain F2 renames in the desktop. Alt+F2 starts a scalar there.
                0x3c if ALT || !crate::desktop::active() => COMPOSE = Some((0, 0)),
                _ if scan & 0x80 != 0 => {}
                _ if compose.is_some() => {
                    if let Some((value, digits)) = COMPOSE {
                        COMPOSE = match scan {
                            0x01 => None,
                            0x0e => Some((value >> 4, digits.saturating_sub(1))),
                            0x1c => {
                                COMPOSE = None;
                                if let Some(ch) =
                                    char::from_u32(value).filter(|&c| crate::text::printable(c))
                                {
                                    return Some(Key::Text(ch));
                                }
                                continue;
                            }
                            _ => KEYS
                                .get(scan as usize)
                                .and_then(|&c| (c as char).to_digit(16))
                                .filter(|_| digits < 6)
                                .map(|digit| ((value << 4) | digit, digits.saturating_add(1)))
                                .or(compose),
                        }
                    }
                }
                0x40 => return Some(Key::Text('\x0c')), // F6, like serial Ctrl-L
                0x41 => return Some(Key::Text('\x17')), // F7, like serial Ctrl-W
                0x3f => return Some(Key::Text('\x07')), // F5, like serial Ctrl-G
                0x01 => return Some(Key::Text('\x1b')), // Esc outside composition
                _ => {
                    let korean = matches!(LAYOUT, Layout::Korean);
                    if let Some(ch) = LAYOUT.key(scan, SHIFT != 0, CAPS && !korean) {
                        if korean && ch.is_ascii_alphabetic() {
                            return Some(Key::Korean(ch as u8));
                        }
                        return Some(Key::Text(ch));
                    }
                }
            }
        }
    }
    None
}

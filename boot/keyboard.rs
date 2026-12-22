//! Decode the translated PS/2 keyboard on the VirtualBox PC profile.
use core::arch::asm;

static mut SHIFT: u8 = 0;
static mut CAPS: bool = false;
static mut EXT: bool = false;

fn read(port: u16) -> u8 {
    let value;
    unsafe {
        asm!("in al, dx",in("dx")port,out("al")value,options(nomem,nostack));
    }
    value
}

fn send(port: u16, byte: u8) -> bool {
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

pub fn enable_irq() -> bool {
    // Consume the enable-scanning ACK before unmasking the keyboard.
    for _ in 0..100000 {
        if read(0x64) & 1 != 0 {
            return read(0x60) == 0xfa && send(0x64, 0x60) && send(0x60, 0x65);
        }
    }
    false
}

pub fn receive() -> Option<u8> {
    for _ in 0..32 {
        let status = read(0x64);
        if status == 0xff || status & 1 == 0 {
            break;
        }
        let scan = read(0x60);
        if status & 0xe0 != 0 {
            continue;
        }
        unsafe {
            if scan == 0xe0 {
                EXT = true;
                continue;
            }
            if EXT {
                EXT = false;
                if scan == 0x1c {
                    return Some(13);
                }
                continue;
            }
            match scan {
                0x2a => SHIFT |= 1,
                0x36 => SHIFT |= 2,
                0xaa => SHIFT &= !1,
                0xb6 => SHIFT &= !2,
                0x3a => CAPS = !CAPS,
                _ => {
                    let i = scan as usize;
                    let Some(&c) = KEYS.get(i) else {
                        continue;
                    };
                    if c == 0 {
                        continue;
                    }
                    return if (SHIFT != 0) ^ (CAPS && c.is_ascii_lowercase()) {
                        UPPER.get(i).copied()
                    } else {
                        Some(c)
                    };
                }
            }
        }
    }
    None
}

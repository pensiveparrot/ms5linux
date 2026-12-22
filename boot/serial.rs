use core::arch::asm;

fn send(reg: u16, value: u8) {
    unsafe { asm!("out dx, al", in("dx") 0x3f8 + reg, in("al") value, options(nostack, nomem)) }
}

fn read(reg: u16) -> u8 {
    let value;
    unsafe { asm!("in al, dx", in("dx") 0x3f8 + reg, out("al") value, options(nostack, nomem)) }
    value
}

static mut PRESENT: bool = false;

pub fn init() {
    if read(5) == 0xff {
        return;
    }
    unsafe {
        PRESENT = true;
    }
    for (reg, value) in [(1, 0), (3, 128), (0, 1), (1, 0), (3, 3), (2, 7), (4, 3)] {
        send(reg, value);
    }
}

pub fn print(bytes: &[u8]) {
    crate::console::output(bytes);
    transmit(bytes);
}

pub fn clear() {
    crate::console::clear();
    transmit(b"\x1b[2J\x1b[H");
}

fn transmit(bytes: &[u8]) {
    if !unsafe { PRESENT } {
        return;
    }
    for &byte in bytes {
        for _ in 0..100000 {
            if read(5) & 32 != 0 {
                send(0, byte);
                break;
            }
        }
    }
}

pub fn poll() -> Option<u8> {
    if !unsafe { PRESENT } {
        return crate::keyboard::poll();
    }
    let status = read(5);
    (status != 0xff && status & 1 != 0)
        .then(|| read(0))
        .or_else(crate::keyboard::poll)
}

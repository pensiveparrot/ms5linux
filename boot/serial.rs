use core::arch::asm;

fn send(reg: u16, value: u8) {
    unsafe { asm!("out dx, al", in("dx") 0x3f8 + reg, in("al") value, options(nostack, nomem)) }
}

fn read(reg: u16) -> u8 {
    let value;
    unsafe { asm!("in al, dx", in("dx") 0x3f8 + reg, out("al") value, options(nostack, nomem)) }
    value
}

pub fn init() {
    for (reg, value) in [(1, 0), (3, 128), (0, 1), (1, 0), (3, 3), (2, 7), (4, 3)] {
        send(reg, value);
    }
}

pub fn print(bytes: &[u8]) {
    for &byte in bytes {
        for _ in 0..100000 {
            if read(5) & 32 != 0 {
                send(0, byte);
                break;
            }
        }
    }
}

pub fn input() -> u8 {
    while read(5) & 1 == 0 {
        core::hint::spin_loop();
    }
    read(0)
}

//! First user task. No runtime, direct ports or disk access.
#![no_std]
#![no_main]

use core::arch::asm;

fn call(number: usize, ptr: usize, size: usize) -> usize {
    let result;
    unsafe {
        asm!("int 0x80", in("rcx") number, in("rdx") ptr, in("r8") size,
             lateout("rax") result, clobber_abi("win64"));
    }
    result
}

fn print(bytes: &[u8]) {
    call(1, bytes.as_ptr() as usize, bytes.len());
}

#[panic_handler]
fn stop(_: &core::panic::PanicInfo) -> ! {
    call(4, 0, 0);
    loop {
        core::hint::spin_loop();
    }
}

#[no_mangle]
pub extern "win64" fn shell() -> ! {
    // Check unknown operations, supervisor pointers and a crossing end address.
    if call(99, 0, 0) != usize::MAX
        || call(1, 0x100000, 1) != usize::MAX
        || call(2, 0x100004fff, 2) != usize::MAX
        || call(1, usize::MAX, 2) != usize::MAX
        || call(1, 0x100004000, 113) != usize::MAX
        || call(2, 0x100004000, 0) != usize::MAX
    {
        print(b"FAIL syscall-bounds\r\n");
        call(4, 0, 0);
    }
    print(b"MS5 user-shell abi=1 bounds=ok\r\n");
    let before = call(3, 0, 0);
    for _ in 0..1000000 {
        if call(3, 0, 0) != before {
            break;
        }
        core::hint::spin_loop();
    }
    if call(3, 0, 0) == before {
        print(b"FAIL timer-stalled\r\n");
        call(4, 0, 0);
    }
    print(b"MS5 timer=advancing\r\n");
    loop {
        print(b"ms5> ");
        let mut line = [0u8; 112];
        let mut n = 0;
        let mut overflow = false;
        loop {
            let c = call(0, 0, 0);
            match c {
                13 | 10 => break,
                8 | 127 if n > 0 => {
                    n -= 1;
                    print(b"\x08 \x08");
                }
                32..=126 if n < line.len() => {
                    line[n] = c as u8;
                    n += 1;
                    print(&[c as u8]);
                }
                32..=126 => overflow = true,
                _ => core::hint::spin_loop(),
            }
        }
        print(b"\r\n");
        if overflow {
            print(b"error: line too long\r\n");
            continue;
        }
        match line.get(..n).unwrap_or_default() {
            b"" => {}
            b"help" => print(b"pwd ls write NAME TEXT cat NAME rm NAME ticks halt\r\n"),
            b"pwd" => print(b"/ (ahci)\r\n"),
            b"ticks" => {
                let ticks = call(3, 0, 0);
                let mut digits = [0u8; 16];
                for (i, d) in digits.iter_mut().rev().enumerate() {
                    let digit = ((ticks >> (i * 4)) & 15) as u8;
                    *d = if digit < 10 {
                        b'0' + digit
                    } else {
                        b'a' + digit - 10
                    };
                }
                print(&digits);
                print(b"\r\n");
            }
            b"halt" => {
                call(4, 0, 0);
            }
            command => {
                call(2, command.as_ptr() as usize, n);
            }
        }
    }
}

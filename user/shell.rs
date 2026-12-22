//! Shell and scheduler test worker. No runtime, direct ports or disk access.
#![no_std]
#![no_main]

use core::arch::asm;

mod abi;
use abi::{call, print};

#[panic_handler]
fn stop(_: &core::panic::PanicInfo) -> ! {
    call(4, 0, 0);
    loop {
        core::hint::spin_loop();
    }
}

// Both tasks address this unused word at the bottom of their private stack.
const SENTINEL: *mut u64 = 0x100004000usize as *mut u64;

fn worker(mode: usize) -> ! {
    let clean = unsafe { core::ptr::read_volatile(SENTINEL) == 0 };
    unsafe {
        core::ptr::write_volatile(SENTINEL, 0x22);
    }
    // Wait for timer preemption and subsequent restoration. The status call
    // never yields, so cooperative scheduling cannot satisfy this test.
    while call(7, 0, 0) == 0 {
        core::hint::spin_loop();
    }
    let restored = unsafe { core::ptr::read_volatile(SENTINEL) == 0x22 };
    let restricted = call(4, 0, 0) == usize::MAX
        && call(6, 1, 0) == usize::MAX
        && call(2, b"ls".as_ptr() as usize, 2) == usize::MAX;
    if clean && restored && restricted {
        match mode {
            1 => {
                call(8, 0, 0);
            }
            2 => unsafe {
                asm!("mov rax, [rcx]",in("rcx") 0x100003000usize,out("rax") _);
            },
            3 => unsafe {
                asm!("ud2");
            },
            4 => unsafe {
                asm!("hlt");
            },
            _ => {}
        }
    }
    if mode != 1 || !clean || !restored || !restricted {
        call(8, 1, 0);
    }
    loop {
        core::hint::spin_loop();
    }
}

fn launch(args: &[u8]) {
    if call(10, args.as_ptr() as usize, args.len()) != 0 {
        print(b"error: program unavailable\r\n");
        return;
    }
    loop {
        match call(7, 0, 0) {
            0 => core::hint::spin_loop(),
            1 => return,
            _ => {
                print(b"error: program failed\r\n");
                return;
            }
        }
    }
}

fn probe() {
    for (mode, expected) in [(1, 1), (2, 14), (3, 6), (4, 13)] {
        unsafe {
            core::ptr::write_volatile(SENTINEL, 0x11);
        }
        if call(6, mode, 0) != 0 {
            print(b"FAIL spawn\r\n");
            return;
        }
        let mut result = 0;
        for _ in 0..10000000 {
            result = call(7, 0, 0);
            if result != 0 {
                break;
            }
            core::hint::spin_loop();
        }
        if result != expected || unsafe { core::ptr::read_volatile(SENTINEL) } != 0x11 {
            print(b"FAIL scheduler-probe\r\n");
            return;
        }
    }
    print(b"MS5 preemption=ok stacks=private faults=14,6,13\r\n");
}

#[no_mangle]
pub extern "win64" fn shell() -> ! {
    let mode = call(5, 0, 0);
    if mode != 0 {
        worker(mode);
    }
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
            b"help" => {
                print(b"clear pwd ls write NAME TEXT cat NAME rm NAME cp mv append apps run APP ARGS ");
                print(b"ticks probe probe-restart halt shutdown\r\n")
            }
            b"pwd" => print(b"/ (ahci)\r\n"),
            b"calc" => print(b"usage: calc INTEGER +|-|*|/|% INTEGER\r\n"),
            b"clear" => {call(12,0,0);}
            b"apps" => {call(11,0,0);}
            [b'r',b'u',b'n',b' ',args @ ..] => launch(args),
            cmd @ ([b'c',b'a',b'l',b'c',b' ',..] | [b'w',b'c',b' ',..] | [b'g',b'r',b'e',b'p',b' ',..]) => launch(cmd),
            b"probe" => probe(),
            b"probe-restart" => unsafe {
                asm!("ud2", options(noreturn));
            },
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
            b"shutdown" => {
                call(13, 0, 0);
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

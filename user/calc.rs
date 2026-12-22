//! Standalone text calculator. Arguments arrive in the bottom of the private stack.
#![no_std]
#![no_main]
mod abi;
use abi::{call, print};

fn exit(status: usize) -> ! {
    call(8, status, 0);
    loop {
        core::hint::spin_loop();
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    exit(1)
}

fn integer(bytes: &[u8]) -> Option<i64> {
    let negative = bytes.first() == Some(&b'-');
    let digits = bytes.get(usize::from(negative)..)?;
    if digits.is_empty() {
        return None;
    }
    let mut number = 0i64;
    for &digit in digits {
        if !digit.is_ascii_digit() {
            return None;
        }
        let value = i64::from(digit - b'0');
        number = number.checked_mul(10)?.checked_sub(value)?;
    }
    if negative {
        Some(number)
    } else {
        number.checked_neg()
    }
}

fn evaluate(line: &[u8]) -> Result<i64, &'static [u8]> {
    let mut words = line.split(|&c| c == b' ').filter(|w| !w.is_empty());
    let usage: &[u8] = b"usage: calc INTEGER +|-|*|/|% INTEGER\r\n";
    let a = words.next().and_then(integer).ok_or(usage)?;
    let op = words.next().ok_or(usage)?;
    let b = words.next().and_then(integer).ok_or(usage)?;
    if words.next().is_some() {
        return Err(usage);
    }
    match op {
        b"+" => a.checked_add(b),
        b"-" => a.checked_sub(b),
        b"*" => a.checked_mul(b),
        b"/" | b"%" if b == 0 => return Err(b"error: division by zero\r\n"),
        b"/" => a.checked_div(b),
        b"%" => a.checked_rem(b),
        _ => return Err(usage),
    }
    .ok_or(b"error: integer overflow\r\n")
}

#[no_mangle]
pub extern "win64" fn calc() -> ! {
    let args = unsafe { core::slice::from_raw_parts(0x100004000usize as *const u8, 113) };
    let Some(line) = args.get(1..=usize::from(args[0])) else {
        exit(1)
    };
    match evaluate(line) {
        Err(message) => print(message),
        Ok(value) => {
            let mut magnitude = value.unsigned_abs();
            let mut digits = [0u8; 20];
            let mut first = 20;
            for (i, digit) in digits.iter_mut().enumerate().rev() {
                *digit = b'0' + (magnitude % 10) as u8;
                first = i;
                magnitude /= 10;
                if magnitude == 0 {
                    break;
                }
            }
            if value < 0 {
                print(b"-");
            }
            print(digits.get(first..).unwrap_or_default());
            print(b"\r\n");
        }
    }
    exit(0)
}

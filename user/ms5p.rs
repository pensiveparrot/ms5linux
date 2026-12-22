//! Inspect one small MS5P frame saved as hexadecimal text. Never print its payload.
#![no_std]
#![no_main]

mod abi;
mod app;
#[allow(dead_code, unused_attributes)]
#[path = "../protocol/ms5p/lib.rs"]
mod wire;

use abi::print;
use app::exit;
use wire::Frame;

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    exit(1)
}

fn nibble(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    }
}

fn number(n: u32) {
    if n >= 10 {
        number(n / 10);
    }
    print(&[b'0' + (n % 10) as u8]);
}

struct Relay {
    elapsed: core::time::Duration,
    limit: usize,
}

fn decimal(text: &[u8]) -> Option<u32> {
    if text.is_empty() {
        return None;
    }
    text.iter().try_fold(0u32, |n, &c| {
        let digit = c.checked_sub(b'0')?;
        if digit > 9 {
            return None;
        }
        n.checked_mul(10)?.checked_add(digit.into())
    })
}

fn options(args: &[u8]) -> Option<Option<Relay>> {
    let mut fields = args.split(|&c| c == b' ');
    if fields.next()?.is_empty() {
        return None;
    }
    let Some(command) = fields.next() else {
        return Some(None);
    };
    let ms = decimal(fields.next()?)?;
    let limit = decimal(fields.next()?)? as usize;
    if command != b"relay" || fields.next().is_some() || !(1..=wire::MAX_PAYLOAD).contains(&limit) {
        return None;
    }
    Some(Some(Relay {
        elapsed: core::time::Duration::from_millis(ms.into()),
        limit,
    }))
}

fn inspect(text: &[u8], relay: Option<Relay>) -> Option<()> {
    let mut raw = [0u8; 120];
    if text.len() % 2 != 0 {
        return None;
    }
    let bytes = raw.get_mut(..text.len() / 2)?;
    for (dst, pair) in bytes.iter_mut().zip(text.chunks_exact(2)) {
        *dst = nibble(pair[0])? << 4 | nibble(pair[1])?;
    }
    let serial = bytes.first() == Some(&0);
    let frame = if serial {
        let (frame, tail) = Frame::serial(bytes, wire::MAX_PAYLOAD).ok()??;
        if !tail.is_empty() {
            return None;
        }
        frame
    } else {
        Frame::decode(bytes, wire::MAX_PAYLOAD).ok()?
    };
    if let Some(request) = relay {
        match frame.forwarded(request.elapsed, request.limit) {
            Ok(next) => {
                print(b"Relay preview hops=");
                number(next.hops.into());
                print(b" ttl=");
                number(next.lifetime);
                print(b"s datagram=");
                number((wire::HEADER + next.payload.len()) as u32);
                print(b" serial=");
                number((wire::HEADER + next.payload.len() + 4) as u32);
                print(b" bytes\r\nOffline preview only. Nothing sent.\r\n");
            }
            Err(wire::Error::Limit) => print(b"Relay blocked: payload exceeds link limit\r\n"),
            Err(wire::Error::Hops) => print(b"Relay blocked: no hops left\r\n"),
            Err(wire::Error::Expired) => print(b"Relay blocked: lifetime exhausted\r\n"),
            Err(_) => return None,
        }
        return Some(());
    }
    print(if serial { b"MS5P serial " } else { b"MS5P datagram " });
    print(match frame.kind {
        1 => b"HELLO",
        2 => b"CAPABILITIES",
        3 => b"ROUTE",
        4 => b"DATA",
        5 => b"HOP_ACK",
        6 => b"RECEIPT",
        7 => b"CANCEL",
        _ => b"ERROR",
    });
    print(b" index=");
    number(frame.index.into());
    print(b" count=");
    number(frame.count.into());
    print(b" bytes=");
    number(frame.payload.len() as u32);
    print(b" hops=");
    number(frame.hops.into());
    print(b" ttl=");
    number(frame.lifetime);
    print(b"s\r\nOffline inspection only. Identity and delivery unverified.\r\n");
    Some(())
}

#[no_mangle]
pub extern "win64" fn ms5p() -> ! {
    let (args, file) = app::input();
    let Some(relay) = options(args) else {
        print(b"usage: run ms5p NAME [relay ELAPSED_MS PAYLOAD_LIMIT]\r\n");
        exit(0);
    };
    if file.is_empty() {
        print(b"error: absent\r\n");
    } else if inspect(file, relay).is_none() {
        print(b"error: invalid MS5P hex frame\r\n");
    }
    exit(0)
}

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

fn inspect(text: &[u8]) -> Option<()> {
    let mut raw = [0u8; 120];
    if text.len() % 2 != 0 {
        return None;
    }
    let bytes = raw.get_mut(..text.len() / 2)?;
    for (dst, pair) in bytes.iter_mut().zip(text.chunks_exact(2)) {
        *dst = nibble(pair[0])? << 4 | nibble(pair[1])?;
    }
    let frame = if bytes.first() == Some(&0) {
        let (frame, tail) = Frame::serial(bytes, wire::MAX_PAYLOAD).ok()??;
        if !tail.is_empty() {
            return None;
        }
        print(b"MS5P serial ");
        frame
    } else {
        let frame = Frame::decode(bytes, wire::MAX_PAYLOAD).ok()?;
        print(b"MS5P datagram ");
        frame
    };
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
    if args.is_empty() || args.iter().any(|&c| c == b' ') {
        print(b"usage: run ms5p NAME (file with one hex frame)\r\n");
    } else if file.is_empty() {
        print(b"error: absent\r\n");
    } else if inspect(file).is_none() {
        print(b"error: invalid MS5P hex frame\r\n");
    }
    exit(0)
}

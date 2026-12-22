//! Host check linked with the same freestanding toolchain as the guest.
//! A nonzero exit code identifies the failed decoder invariant.
#![no_std]
#![no_main]
#[path = "../boot/text.rs"]
mod text;
#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    loop {}
}
#[no_mangle]
pub extern "win64" fn check() -> u32 {
    for n in 0..=0x10ffff {
        let Some(c) = char::from_u32(n) else { continue };
        let mut buf = [0; 4];
        let bytes = c.encode_utf8(&mut buf).as_bytes();
        if text::valid(bytes) == c.is_control() {
            return 1;
        }
        let mut d = text::Decoder::EMPTY;
        let mut value = None;
        for &b in bytes {
            if value.is_some() {
                return 2;
            }
            let Ok(result) = d.feed(b) else { return 3 };
            value = result;
        }
        if value != Some(c) || !d.complete() {
            return 4;
        }
    }
    // Two printable ASCII bytes or a single printable two-byte scalar.
    for n in 0..=65535u16 {
        let b = n.to_be_bytes();
        let expected = matches!(
            b,
            [32..=126, 32..=126] | [0xc2, 0xa0..=0xbf] | [0xc3..=0xdf, 0x80..=0xbf]
        );
        if text::valid(&b) != expected {
            return 5;
        }
    }
    0
}

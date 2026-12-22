//! Single-line literal matching against the file selected by the caller.
#![no_std]
#![no_main]
mod abi;
mod app;
use abi::print;
use app::exit;

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    exit(1)
}

#[no_mangle]
pub extern "win64" fn grep() -> ! {
    let (args, input) = app::input();
    let mut fields = args.splitn(2, |&c| c == b' ');
    let name = fields.next().unwrap_or_default();
    let pattern = fields.next().unwrap_or_default();
    if name.is_empty() || pattern.is_empty() {
        print(b"usage: grep NAME TEXT\r\n");
    } else if input.is_empty() {
        print(b"error: absent\r\n");
    } else if input
        .windows(pattern.len())
        .any(|w| w.iter().eq(pattern.iter()))
    {
        for chunk in input.chunks(112) {
            print(chunk);
        }
        print(b"\r\n");
    } else {
        print(b"no match\r\n");
    }
    exit(0)
}

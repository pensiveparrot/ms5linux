//! Count space-separated words and stored ASCII bytes in a single text file.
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

fn number(n: u8) {
    if n >= 100 {
        print(&[b'0' + n / 100]);
    }
    if n >= 10 {
        print(&[b'0' + (n / 10) % 10]);
    }
    print(&[b'0' + n % 10]);
}

#[no_mangle]
pub extern "win64" fn wc() -> ! {
    let (args, input) = app::input();
    if args.is_empty() || args.iter().any(|&c| c == b' ') {
        print(b"usage: wc NAME\r\n");
    } else if input.is_empty() {
        print(b"error: absent\r\n");
    } else {
        let mut words = 0u8;
        let mut space = true;
        for &c in input {
            if space && c != b' ' {
                words = words.saturating_add(1);
            }
            space = c == b' ';
        }
        number(words);
        print(b" words, ");
        number(input.len() as u8);
        print(b" bytes\r\n");
    }
    exit(0)
}

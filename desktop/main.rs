//! Graphical desktop: one ring-3 task in its own address space. It draws into
//! a private buffer and asks the kernel to copy finished rectangles.
#![no_std]
#![no_main]

#[allow(dead_code)] // the kernel uses the rest
mod abi;
mod apps;
#[allow(dead_code)] // the kernel converts its clock
mod date;
mod decimal;
mod desk;
mod document;
mod emblem;
mod edit;
#[path = "../boot/font.rs"]
mod font;
mod gfx;
mod glyphs;
mod icons;
mod keys;
#[path = "../user/korean.rs"]
mod korean;
mod listing;
#[path = "../boot/memory.rs"]
mod memory;
mod path;
mod picture;
mod rt;
mod shared;
mod sky;
mod sys;
mod tty;
mod typeface;
mod ui;
#[allow(dead_code)] // file checks stay in the kernel
#[path = "../boot/text.rs"]
mod utf8;
#[path = "../boot/search.rs"]
#[allow(dead_code)]
mod search;
mod wallpaper;

use core::{arch::asm, ptr::addr_of_mut};
use utf8 as text;

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    unsafe { asm!("ud2", options(noreturn)) }
}

static mut DESK: desk::Desk = desk::Desk::new();

#[no_mangle]
pub extern "win64" fn desktop() -> ! {
    let desk = unsafe { &mut *addr_of_mut!(DESK) };
    let (mut layers, ink, documents) = unsafe { sys::memory(&sys::info()) };
    desk.start(&mut layers, ink, documents);
    desk.flush(&mut layers);
    sys::log("ready");
    loop {
        let wake = sys::wait(desk.patience(), desk.watching());
        loop {
            match sys::event() {
                0 => break,
                event => desk.event(event, &mut layers),
            }
        }
        if wake & abi::WAKE_CONSOLE != 0 {
            desk.console_changed();
        }
        desk.tick();
        desk.flush(&mut layers);
    }
}

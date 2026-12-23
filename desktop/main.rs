//! Graphical desktop: one ring-3 task in its own address space. It draws into
//! a private buffer and asks the kernel to copy finished rectangles.
#![no_std]
#![no_main]

#[allow(dead_code)] // the kernel uses the rest
mod abi;
mod apps;
mod decimal;
mod desk;
mod dragon;
mod edit;
#[path = "../boot/font.rs"]
mod font;
mod gfx;
mod glyphs;
mod icons;
mod keys;
#[path = "../user/korean.rs"]
mod korean;
#[path = "../boot/memory.rs"]
mod memory;
mod rt;
mod shared;
mod sys;
mod typeface;
mod ui;
#[allow(dead_code)] // file checks stay in the kernel
#[path = "../boot/text.rs"]
mod utf8;
mod wallpaper;

use core::{
    arch::{asm, global_asm},
    ptr::addr_of_mut,
};

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    unsafe { asm!("ud2", options(noreturn)) }
}

// The compiler calls this before it reserves RAX bytes of stack, when that is
// a page or more. Reading every page in order makes an overflow hit the
// unmapped guard page. All registers keep their values.
global_asm!(
    r#"
.globl ___chkstk_ms
___chkstk_ms:
    push rcx
    push rax
    lea rcx, [rsp + 24]
1:
    cmp rax, 4096
    jb 2f
    sub rcx, 4096
    test byte ptr [rcx], 0
    sub rax, 4096
    jmp 1b
2:
    sub rcx, rax
    test byte ptr [rcx], 0
    pop rax
    pop rcx
    ret
"#
);

static mut DESK: desk::Desk = desk::Desk::new();

#[no_mangle]
pub extern "win64" fn desktop() -> ! {
    let desk = unsafe { &mut *addr_of_mut!(DESK) };
    let (mut layers, ink) = unsafe { sys::memory(&sys::info()) };
    desk.start(&mut layers, ink);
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

//! Exercise anonymous pages from a disk program with no file access.
#![no_std]
#![no_main]

mod abi;
mod app;
use abi::{call, print};
use app::exit;

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    exit(1)
}

fn check(ok: bool) {
    if !ok {
        exit(1);
    }
}

fn state(index: usize) -> usize {
    call(19, index, 0)
}

#[no_mangle]
pub extern "win64" fn vmem() -> ! {
    let (args, _) = app::input();
    if !args.is_empty() && args != b"stale" {
        print(b"usage: run vmem [stale]\r\n");
        exit(0);
    }
    check(state(16) == usize::MAX);
    for i in 0..16 {
        check(state(i) == 0);
        check(call(16, i, 0) == 0x100006000 + i * 4096);
        check(state(i) == 1);
    }
    // Read the final word of the first eight pages. The other eight
    // receive a write as their first access.
    for i in 0..8 {
        let p = (0x100006ff8 + i * 4096) as *const usize;
        check(unsafe { p.read_volatile() } == 0 && state(i) == 2);
    }
    for i in 0..16 {
        let p = (0x100006ff8 + i * 4096) as *mut usize;
        check(state(i) == if i < 8 { 2 } else { 1 });
        unsafe {
            p.write_volatile(i + 1);
        }
        check(state(i) == 3);
    }
    for i in 0..16 {
        let p = (0x100006ff8 + i * 4096) as *const usize;
        check(unsafe { p.read_volatile() } == i + 1);
        check(call(17, i, 0) == 0x100006000 + i * 4096 && state(i) == 0);
    }
    if args == b"stale" {
        // This deliberate access must terminate the child with fault 14.
        unsafe {
            core::arch::asm!("mov rax, [rcx]",in("rcx") 0x100015ff8usize,out("rax") _);
        }
        exit(0);
    }
    print(
        b"vmem: 16 reserved, 8 zero-page reads, 8 copy-on-write, 8 direct writes, 16 released\r\n",
    );
    exit(0)
}

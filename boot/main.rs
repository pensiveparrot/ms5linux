#![no_std]
#![no_main]

#[cfg(not(live))]
mod buffer;
mod clock;
mod console;
mod crc;
#[path = "../desktop/date.rs"]
mod date;
mod desktop;
mod disk;
#[path = "../desktop/emblem.rs"]
mod emblem;
mod facts;
mod folders;
mod font;
mod foreign;
mod frames;
mod fs;
mod grid;
mod handles;
mod home;
mod input;
#[cfg(any(installer, recovery))]
mod install;
#[cfg(all(recovery, any(installer, not(live))))]
compile_error!("recovery requires the RAM-only live backend and excludes installation");
mod irq;
mod kernel;
mod keyboard;
mod linux;
mod loader;
mod memory;
mod mouse;
mod names;
mod page;
mod paging;
#[path = "../desktop/path.rs"]
mod path;
mod power;
mod process;
mod schedule;
mod search;
mod serial;
mod sheet;
mod signal;
mod task;
mod term;
mod text;
mod traps;
#[path = "../desktop/tty.rs"]
mod tty;
mod vfs;
mod win32;
mod vmmdev;
mod volume;

use core::{arch::asm, panic::PanicInfo};
use desktop::abi;

#[panic_handler]
fn panic(_: &PanicInfo) -> ! {
    serial::print(b"FAIL panic\r\n");
    halt()
}

fn halt() -> ! {
    // A stopped machine must show why, even if the desktop owned the screen.
    unsafe { console::attach(false) };
    loop {
        unsafe { asm!("cli", "hlt") }
    }
}

// x64 UEFI table layout. Unused fields are opaque, pointer-sized slots.
#[repr(C)]
struct System {
    header: [u64; 3],
    vendor_to_stdin: [usize; 3],
    stdin: *mut usize,
    stdout_handle: usize,
    stdout: *mut Console,
    stderr_and_runtime: [usize; 3],
    boot: *const Services,
    config_count: usize,
    config: *const power::Config,
}

#[repr(C)]
struct Console {
    reset: usize,
    output: extern "efiapi" fn(*mut Console, *const u16) -> usize,
}

#[repr(C)]
struct Services {
    header: [u64; 3],
    before_map: [usize; 4],
    map: extern "efiapi" fn(*mut usize, *mut u8, *mut usize, *mut usize, *mut u32) -> usize,
    before_protocol: [usize; 11],
    protocol: extern "efiapi" fn(usize, *const u32, *mut *mut u8) -> usize,
    before_handles: [usize; 2],
    handles: extern "efiapi" fn(u32, *const u32, usize, *mut usize, *mut usize) -> usize,
    before_exit: [usize; 6],
    exit: extern "efiapi" fn(usize, usize) -> usize,
    before_locate: [usize; 10],
    locate: console::Locate,
}

#[repr(align(16))]
struct Map([u8; 131072]);
static mut MAP: Map = Map([0; 131072]);

#[no_mangle]
#[cfg_attr(installer, allow(unreachable_code))]
unsafe extern "efiapi" fn efi_main(image: usize, system: *const System) -> usize {
    serial::init();
    serial::print(b"MS5 EFI\r\n");
    let console = (*system).stdout;
    if !console.is_null() {
        let mut line = [0u16; 64];
        for (out, ch) in line
            .iter_mut()
            .zip(b"ms5linux experimental - COM1 115200 8N1\r\n")
        {
            *out = *ch as u16;
        }
        ((*console).output)(console, line.as_ptr());
    }
    #[cfg(installer)]
    let _ = image;
    let bs = &*(*system).boot;
    #[cfg(installer)]
    install::run(&*system, bs);
    #[cfg(recovery)]
    install::recover(&*system, bs);
    console::discover(bs.locate);
    power::init((*system).config, (*system).config_count);
    let (mut key, mut stride, mut version) = (0, 0, 0);
    for _ in 0..3 {
        let mut size = 131072;
        let map = core::ptr::addr_of_mut!(MAP.0).cast::<u8>();
        if (bs.map)(&mut size, map, &mut key, &mut stride, &mut version) != 0
            || stride < 40
            || size > 131072
            || size % stride != 0
            || version != 1
        {
            serial::print(b"FAIL memory-map\r\n");
            halt();
        }
        match (bs.exit)(image, key) {
            0 => {
                asm!("cli");
                paging::enter(core::slice::from_raw_parts(map, size), stride);
                serial::print(b"FAIL paging\r\n");
                halt();
            }
            0x8000000000000002 => continue, // stale map key
            _ => break,
        }
    }
    serial::print(b"FAIL exit-boot-services\r\n");
    halt()
}

//! Native extension fixture. Its first four TLS bytes come from echo.tls.
#![no_std]
#![no_main]

mod abi;
mod app;

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    app::exit(1)
}

#[no_mangle]
pub extern "win64" fn echo() -> ! {
    let (args, file) = app::input();
    let initial: u64;
    unsafe {
        core::arch::asm!("mov {}, fs:[0]", "mov qword ptr fs:[0], 0",
                         out(reg) initial, options(nostack, preserves_flags));
    }
    if initial != u32::from_le_bytes(*b"echo") as u64 || !file.is_empty() {
        app::exit(1);
    }
    if !args.is_empty() {
        abi::print(args);
    }
    abi::print(b"\r\n");
    app::exit(0)
}

//! One small program, built once each for Linux, macOS and Windows. It uses only
//! the calls of its own system, so it shows that ms5linux runs such files as
//! they are. The Windows build also runs on Windows, the Linux build on Linux.
#![no_std]
#![no_main]

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    system::exit(101)
}

/// The compiler turns a loop that looks for a zero into a call of this.
#[no_mangle]
unsafe extern "C" fn strlen(text: *const i8) -> usize {
    let mut length = 0;
    while core::ptr::read_volatile(text.add(length)) != 0 {
        length += 1;
    }
    length
}

/// Linux and macOS: the kernel is called directly.
#[cfg(any(linux, mac))]
mod system {
    use core::arch::{asm, global_asm};

    #[cfg(linux)]
    pub const NAME: &[u8] = b"Linux";
    #[cfg(linux)]
    const NUMBERS: [usize; 6] = [0, 1, 2, 3, 60, 9];
    #[cfg(linux)]
    const APPEND: usize = 0o2101;
    #[cfg(linux)]
    const ANONYMOUS: usize = 0x22;
    #[cfg(mac)]
    pub const NAME: &[u8] = b"macOS";
    #[cfg(mac)]
    const NUMBERS: [usize; 6] = [0x200_0003, 0x200_0004, 0x200_0005, 0x200_0006, 0x200_0001, 0x200_00c5];
    #[cfg(mac)]
    const APPEND: usize = 0x209;
    #[cfg(mac)]
    const ANONYMOUS: usize = 0x1002;

    // Both systems start a program with its arguments on the stack.
    global_asm!(".globl start", "start:", "mov rcx, rsp", "and rsp, -16", "sub rsp, 32", "call {main}", "ud2", main = sym main);

    unsafe extern "win64" fn main(stack: *const usize) -> ! {
        let mut arguments = [&b""[..]; 8];
        for (index, slot) in arguments.iter_mut().enumerate().take(*stack) {
            let text = *stack.add(1 + index) as *const u8;
            *slot = core::slice::from_raw_parts(text, crate::strlen(text.cast()));
        }
        super::run(&arguments)
    }

    fn call(which: usize, a: usize, b: usize, c: usize, d: usize) -> isize {
        let mut result = NUMBERS[which % 6] as isize;
        let failed: u8;
        unsafe {
            asm!("syscall", "setc {}", out(reg_byte) failed, inlateout("rax") result, in("rdi") a, in("rsi") b, inlateout("rdx") c => _,
                 in("r10") d, in("r8") usize::MAX, in("r9") 0, out("rcx") _, out("r11") _, options(nostack));
        }
        // macOS marks errors with the carry flag, Linux with small negative results.
        if cfg!(mac) && failed != 0 { -result } else { result }
    }

    pub fn exit(code: u32) -> ! {
        call(4, code as usize, 0, 0, 0);
        loop {}
    }
    pub fn print(text: &[u8]) {
        call(1, 1, text.as_ptr() as usize, text.len(), 0);
    }
    pub fn read(line: &mut [u8]) -> usize {
        call(0, 0, line.as_mut_ptr() as usize, line.len(), 0).max(0) as usize
    }
    /// Add text to a file. The name ends with a zero.
    pub fn append(name: &[u8], text: &[&[u8]]) -> bool {
        let file = call(2, name.as_ptr() as usize, APPEND, 0o644, 0);
        let mut fine = file >= 0;
        for part in text {
            fine &= call(1, file as usize, part.as_ptr() as usize, part.len(), 0) == part.len() as isize;
        }
        fine && call(3, file as usize, 0, 0, 0) == 0
    }
    pub fn memory(size: usize) -> *mut u8 {
        let place = call(5, 0, size, 3, ANONYMOUS);
        if place < 0 { core::ptr::null_mut() } else { place as *mut u8 }
    }
}

/// Windows: functions of kernel32.dll, resolved when the program starts.
#[cfg(windows_program)]
mod system {
    use core::ptr::{null, null_mut};
    pub const NAME: &[u8] = b"Windows";
    extern "system" {
        fn ExitProcess(code: u32) -> !;
        fn GetStdHandle(which: i32) -> usize;
        fn WriteFile(file: usize, data: *const u8, size: u32, done: *mut u32, _: *mut u8) -> i32;
        fn ReadFile(file: usize, data: *mut u8, size: u32, done: *mut u32, _: *mut u8) -> i32;
        fn CreateFileA(name: *const u8, access: u32, share: u32, _: *const u8, how: u32, flags: u32, _: usize) -> usize;
        fn CloseHandle(file: usize) -> i32;
        fn GetCommandLineA() -> *const u8;
        fn VirtualAlloc(place: *mut u8, size: usize, kind: u32, rights: u32) -> *mut u8;
    }

    #[no_mangle]
    unsafe extern "system" fn start() -> ! {
        // Split the command line at spaces. Quotes keep spaces inside a word.
        let line = GetCommandLineA();
        let mut rest = core::slice::from_raw_parts(line, crate::strlen(line.cast()));
        let mut arguments = [&b""[..]; 8];
        for slot in &mut arguments {
            let end = if let Some(quoted) = rest.strip_prefix(b"\"") { rest = quoted; b'"' } else { b' ' };
            let size = rest.iter().position(|&byte| byte == end).unwrap_or(rest.len());
            let (word, later) = rest.split_at_checked(size).unwrap_or((rest, b""));
            *slot = word;
            rest = later.strip_prefix(&[end]).unwrap_or(later).trim_ascii_start();
        }
        super::run(&arguments)
    }

    pub fn exit(code: u32) -> ! {
        unsafe { ExitProcess(code) }
    }
    pub fn print(text: &[u8]) {
        let mut done = 0;
        unsafe { WriteFile(GetStdHandle(-11), text.as_ptr(), text.len() as u32, &mut done, null_mut()) };
    }
    pub fn read(line: &mut [u8]) -> usize {
        let mut done = 0;
        unsafe { ReadFile(GetStdHandle(-10), line.as_mut_ptr(), line.len() as u32, &mut done, null_mut()) };
        done as usize
    }
    pub fn append(name: &[u8], text: &[&[u8]]) -> bool {
        unsafe {
            let file = CreateFileA(name.as_ptr(), 4, 3, null(), 4, 0x80, 0);
            let mut fine = file != usize::MAX;
            for part in text {
                let mut done = 0;
                fine &= WriteFile(file, part.as_ptr(), part.len() as u32, &mut done, null_mut()) != 0 && done as usize == part.len();
            }
            fine && CloseHandle(file) != 0
        }
    }
    pub fn memory(size: usize) -> *mut u8 {
        unsafe { VirtualAlloc(null_mut(), size, 0x3000, 4) }
    }
}

fn run(arguments: &[&[u8]; 8]) -> ! {
    use system::{append, exit, memory, print, read, NAME};
    match arguments[1] {
        b"" => {}
        b"exit" => exit(7),
        b"loop" => loop {
            core::hint::spin_loop()
        },
        // Work that goes on for a while, says how far it is and ends by
        // itself, to try Ctrl+Z, bg and fg with.
        b"count" => {
            print(b"Counting to eight billion. Ctrl+Z pauses me.\n");
            for name in [&b"1"[..], b"2", b"3", b"4", b"5", b"6", b"7", b"8"] {
                for number in 0..1_000_000_000u64 {
                    core::hint::black_box(number);
                }
                print(name);
                print(b" billion\n");
            }
            print(b"Counted to eight billion.\n");
            exit(0)
        }
        // Three ways to go wrong. Only this program may suffer.
        b"crash" => unsafe { core::ptr::write_volatile(0x10_0000 as *mut u8, 1) },
        b"divide" => unsafe { core::arch::asm!("xor ecx, ecx", "div ecx", out("eax") _, out("ecx") _, out("edx") _) },
        b"halt" => unsafe { core::arch::asm!("hlt") },
        b"memory" => {
            const SIZE: usize = 48 << 20;
            let place = memory(SIZE);
            let mut sum = 0u64;
            if !place.is_null() {
                for at in (0..SIZE).step_by(4096) {
                    unsafe { place.add(at).cast::<u64>().write_volatile(at as u64) };
                }
                for at in (0..SIZE).step_by(4096) {
                    sum += unsafe { place.add(at).cast::<u64>().read_volatile() };
                }
            }
            print(if sum == 309_212_479_488 { b"48 MiB of memory hold what was written.\n" } else { b"Memory failed.\n" });
            exit((sum != 309_212_479_488) as u32)
        }
        // What the terminal shows besides plain letters: sixteen colors, bold,
        // underlined and reversed letters, lines of frames that meet, and
        // text that the cursor was sent to. Every system prints the same bytes.
        b"colors" => {
            print(b"Colors of the terminal\n");
            for (first, bright) in [(&b"\x1b[4"[..], &b"\x1b[0m "[..]), (b"\x1b[10", b"\x1b[0m\n")] {
                for number in b'0'..=b'7' {
                    for part in [first, &[number], b"m  "] {
                        print(part);
                    }
                }
                print(bright);
            }
            const NAMES: [&[u8]; 7] = [b"red", b"green", b"yellow", b"blue", b"magenta", b"cyan", b"white"];
            for bold in [&b""[..], b"1;"] {
                for (number, name) in (b'1'..).zip(NAMES) {
                    for part in [&b"\x1b["[..], bold, b"3", &[number], b"m", name, b"\x1b[0m "] {
                        print(part);
                    }
                }
                print(b"\n");
            }
            print("┌────────────┬────────────┐\n│ \x1b[1mbold\x1b[0m       │ \x1b[4munderlined\x1b[0m │\n".as_bytes());
            print("├────────────┼────────────┤\n│\x1b[7m reversed \x1b[0m  │ ░░▒▒▓▓██   │\n".as_bytes());
            print("└────────────┴────────────┘\n".as_bytes());
            // Five rows up and to the right of the frame, then back below it.
            print(b"\x1b[5A\x1b[29Cplaced by\x1b[1B\x1b[9Dthe cursor\x1b[4B\r");
            exit(0)
        }
        _ => {
            print(b"Arguments:");
            for word in arguments.iter().skip(1).take_while(|word| !word.is_empty()) {
                for part in [&b" ["[..], word, b"]"] {
                    print(part);
                }
            }
            print(b"\n");
            exit(0)
        }
    }
    for part in [&b"Hello! I am a program for "[..], NAME, b".\nWhat is your name? "] {
        print(part);
    }
    let mut line = [0; 80];
    let size = read(&mut line);
    let name = line.get(..size).unwrap_or_default().trim_ascii();
    let saved = append(b"guests.txt\0", &[name, b" was here, says ", NAME, b".\n"]);
    for part in [&b"Welcome, "[..], name, b"!\n", if saved { b"You are in guests.txt now.\n" } else { b"guests.txt cannot be written.\n" }] {
        print(part);
    }
    exit(!saved as u32)
}

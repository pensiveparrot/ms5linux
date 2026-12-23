//! Exercises the Linux calls of ms5linux from inside a Linux program. Only the
//! tests use it. Prints one line per failed check and a summary.
#![no_std]
#![no_main]
use core::{arch::{asm, global_asm}, ffi::c_void};

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    exit(101)
}

/// The compiler calls these for larger pieces of memory.
#[no_mangle]
unsafe extern "C" fn memset(to: *mut c_void, value: i32, size: usize) -> *mut c_void {
    asm!("rep stosb", inout("rdi") to => _, inout("rcx") size => _, in("al") value as u8, options(nostack));
    to
}
#[no_mangle]
unsafe extern "C" fn memcmp(a: *const c_void, b: *const c_void, size: usize) -> i32 {
    for at in 0..size {
        let (x, y) = (core::ptr::read_volatile(a.cast::<u8>().add(at)), core::ptr::read_volatile(b.cast::<u8>().add(at)));
        if x != y {
            return x as i32 - y as i32;
        }
    }
    0
}

global_asm!(".globl start", "start:", "mov rcx, rsp", "and rsp, -16", "sub rsp, 32", "call {main}", "ud2", main = sym main);

fn call(number: usize, a: [usize; 6]) -> isize {
    let mut result = number as isize;
    unsafe {
        asm!("syscall", inlateout("rax") result, in("rdi") a[0], in("rsi") a[1], in("rdx") a[2], in("r10") a[3],
             in("r8") a[4], in("r9") a[5], out("rcx") _, out("r11") _, options(nostack));
    }
    result
}
macro_rules! sys {
    ($n:expr $(, $a:expr)*) => {{
        let mut a = [0usize; 6];
        let mut i = 0;
        $( if let Some(slot) = a.get_mut(i) { *slot = $a as usize; } i += 1; )*
        let _ = i;
        call($n, a)
    }};
}
fn exit(code: usize) -> ! {
    sys!(231, code);
    loop {}
}
fn print(text: &[u8]) {
    sys!(1, 1, text.as_ptr(), text.len());
}
static mut COUNTS: (u32, u32) = (0, 0);
static BLOCK: [u8; 5000] = [7; 5000];
static mut BACK: [u8; 9100] = [1; 9100];
fn check(name: &[u8], fine: bool) {
    unsafe { if fine { COUNTS.0 += 1 } else { COUNTS.1 += 1 } }
    if !fine {
        for part in [&b"WRONG "[..], name, b"\n"] {
            print(part);
        }
    }
}
fn number(mut value: u32) {
    let mut digits = [b'0'; 4];
    for slot in digits.iter_mut().rev() {
        *slot = b'0' + (value % 10) as u8;
        value /= 10;
    }
    print(&digits);
}
fn word(data: &[u8], at: usize) -> u64 {
    data.get(at..).and_then(<[u8]>::first_chunk).map_or(0, |b| u64::from_le_bytes(*b))
}

unsafe extern "win64" fn main(stack: *const usize) -> ! {
    // Arguments, environment and the table of facts end with zeros.
    check(b"argument count", *stack == 3 && *stack.add(4) == 0);
    check(b"stack alignment", stack as usize % 16 == 0);
    let mut at = 5;
    while *stack.add(at) != 0 {
        at += 1;
    }
    let facts = |wanted: usize| (0..40).map(|i| at + 1 + 2 * i).take_while(|&i| *stack.add(i) != 0).find(|&i| *stack.add(i) == wanted).map(|i| *stack.add(i + 1));
    check(b"page size fact", facts(6) == Some(4096));
    check(b"header fact", facts(3).is_some_and(|table| *(table as *const u32) == 1) && facts(4) == Some(56));
    check(b"random fact", facts(25).is_some_and(|seed| *(seed as *const u64) != 0));

    // Files: create, write at places, read back, describe, rename and delete.
    let name = b"check.dat\0".as_ptr();
    let file = sys!(2, name, 0o102 | 0o1000, 0o644);
    check(b"create", file >= 3);
    check(b"write", sys!(1, file, BLOCK.as_ptr(), 5000) == 5000);
    check(b"seek", sys!(8, file, 10, 0) == 10 && sys!(8, file, -5isize, 1) == 5 && sys!(8, file, 0, 2) == 5000);
    check(b"seek before start", sys!(8, file, -1isize, 0) == -22);
    sys!(8, file, 4094, 0);
    check(b"overwrite", sys!(1, file, b"abcd".as_ptr(), 4) == 4);
    sys!(8, file, 9000, 0);
    check(b"write behind the end", sys!(1, file, b"end".as_ptr(), 3) == 3);
    let back = &mut *core::ptr::addr_of_mut!(BACK);
    check(b"pread", sys!(17, file, back.as_mut_ptr(), 9100, 0) == 9003);
    check(b"contents", back.get(4092..4100) == Some(&b"\x07\x07abcd\x07\x07"[..]) && back.get(5000..9003).is_some_and(|b| b.iter().take(4000).all(|&x| x == 0) && b.ends_with(b"end")));
    let mut facts = [0u8; 144];
    check(b"fstat", sys!(5, file, facts.as_mut_ptr()) == 0 && word(&facts, 48) == 9003 && word(&facts, 24) as u32 & 0o170000 == 0o100000);
    check(b"stat time", word(&facts, 88) > 1_700_000_000);
    check(b"close", sys!(3, file) == 0 && sys!(3, file) == -9);
    check(b"read only", {
        let file = sys!(2, name, 0);
        let refused = sys!(1, file, b"x".as_ptr(), 1) == -9;
        sys!(3, file);
        refused
    });
    check(b"pwrite and ftruncate", {
        let file = sys!(2, name, 2);
        let fine = sys!(18, file, b"PP".as_ptr(), 2, 100) == 2 && sys!(8, file, 0, 1) == 0 && sys!(77, file, 9003) == 0 && sys!(77, file, 9500) == 0;
        let grown = sys!(5, file, facts.as_mut_ptr()) == 0 && word(&facts, 48) == 9500;
        let cut = sys!(77, file, 9003) == 0 && sys!(17, file, back.as_mut_ptr(), 4, 99) == 4 && back.starts_with(b"\x07PP\x07");
        sys!(3, file);
        fine && grown && cut
    });
    check(b"utimensat", {
        let times = [0u64, 0, 1_000_000_000, 0];
        sys!(280, -100isize, name, times.as_ptr(), 0) == 0 && sys!(4, name, facts.as_mut_ptr()) == 0 && word(&facts, 88) == 1_000_000_000
    });
    check(b"exclusive", sys!(2, name, 0o302, 0o644) == -17);
    check(b"append", {
        let file = sys!(2, name, 0o2001);
        let fine = sys!(1, file, b"!".as_ptr(), 1) == 1;
        sys!(3, file);
        fine && sys!(4, name, facts.as_mut_ptr()) == 0 && word(&facts, 48) == 9004
    });
    let folder = b"check folder\0".as_ptr();
    check(b"mkdir", sys!(83, folder, 0o755) == 0 && sys!(83, folder, 0o755) == -17);
    check(b"rename", sys!(82, name, b"check folder/moved\0".as_ptr()) == 0 && sys!(21, name, 0) == -2);
    check(b"rmdir full", sys!(84, folder) == -39);
    check(b"chdir", sys!(80, folder) == 0 && sys!(21, b"moved\0".as_ptr(), 0) == 0);
    let mut path = [0u8; 64];
    check(b"getcwd", sys!(79, path.as_mut_ptr(), 64) == 19 && path.starts_with(b"/home/check folder\0"));
    check(b"getdents", {
        let folder = sys!(257, -100isize, b".\0".as_ptr(), 0o200000);
        let (mut total, mut names) = (0, 0);
        // A tiny buffer has to take several calls and see every name once.
        loop {
            let size = sys!(217, folder, back.as_mut_ptr(), 32);
            if size <= 0 {
                break total == 3 && names == 1 && size == 0;
            }
            total += 1;
            names += back.get(19..24).is_some_and(|n| n == b"moved") as i32;
        }
    });
    check(b"unlink", sys!(87, b"moved\0".as_ptr()) == 0 && sys!(80, b"..\0".as_ptr()) == 0 && sys!(84, folder) == 0);
    check(b"outside home", sys!(2, b"/desktop.cfg\0".as_ptr(), 0) == -2 && sys!(2, b"../../etc/passwd\0".as_ptr(), 0) == -2);

    // Memory: heap, mappings, rights and pointers that belong to somebody else.
    let start = sys!(12, 0);
    check(b"brk", sys!(12, start + 70_000) == start + 70_000);
    *((start + 69_999) as *mut u8) = 5;
    check(b"brk back", sys!(12, start) == start && sys!(12, start - 1) == start);
    let place = sys!(9, 0, 3 << 20, 3, 0x22, -1isize, 0);
    check(b"mmap", place > 0 && place % 4096 == 0);
    let bytes = core::slice::from_raw_parts_mut(place as *mut u8, 3 << 20);
    check(b"mmap zeros", bytes.iter().step_by(1000).all(|&b| b == 0));
    bytes.fill(9);
    check(b"madvise", sys!(28, place + 4096, 4096, 4) == 0 && *((place + 4096) as *const u8) == 0 && *((place + 8192) as *const u8) == 9);
    check(b"mprotect", sys!(10, place, 4096, 1) == 0 && *(place as *const u8) == 9);
    check(b"writable code refused", sys!(10, place, 4096, 7) == -13 && sys!(9, 0, 4096, 7, 0x22, -1isize, 0) == -22);
    check(b"munmap", sys!(11, place + (1 << 20), 1 << 20) == 0 && *((place + (2 << 20)) as *const u8) == 9);
    check(b"unmapped pointer", sys!(1, 1, place + (1 << 20), 4) == -14);
    check(b"kernel pointers", [0x10_0000usize, 0x3000_0000, 0xfee0_0000, 1 << 32, usize::MAX - 10].iter().all(|&p| sys!(1, 1, p, 8) == -14 && sys!(5, 0, p) == -14));
    check(b"fixed mapping", sys!(9, place + (1 << 20), 4096, 3, 0x32, -1isize, 0) == place + (1 << 20) && *((place + (1 << 20)) as *const u8) == 0);
    check(b"file mapping", {
        let file = sys!(2, b"/proc/self/exe\0".as_ptr(), 0);
        file == -2
    });

    // Thread data, time, identity and calls that do not exist.
    let data = 0x1234_5678usize;
    check(b"thread data", {
        let seen: usize;
        let set = sys!(158, 0x1002, &data as *const usize);
        asm!("mov {}, fs:[0]", out(reg) seen);
        set == 0 && seen == data
    });
    // The kernel keeps its notes about this program somewhere in low memory.
    // Pages of our own at every free address there, full of ones, must not
    // change what it reads when it comes back to us after the sleep below.
    let mut covered = 0usize;
    let mut at = 4usize << 20;
    while at < 256 << 20 {
        if sys!(9, at, 2 << 20, 3, 0x10_0022, -1isize, 0) == at as isize {
            core::ptr::write_bytes(at as *mut u8, 0xff, 2 << 20);
            covered += 2;
        }
        at += 2 << 20;
    }
    check(b"own pages in low memory", covered >= 200);
    let mut clock = [0u64; 2];
    check(b"realtime", sys!(228, 0, clock.as_mut_ptr()) == 0 && clock[0] > 1_700_000_000);
    sys!(228, 1, clock.as_mut_ptr());
    let before = clock[0] * 1000 + clock[1] / 1_000_000;
    let pause = [0u64, 120_000_000];
    check(b"nanosleep", sys!(35, pause.as_ptr(), 0) == 0);
    sys!(228, 1, clock.as_mut_ptr());
    let waited = clock[0] * 1000 + clock[1] / 1_000_000 - before;
    check(b"waited", (110..2000).contains(&waited));
    check(b"thread data after the sleep", {
        let seen: usize;
        asm!("mov {}, fs:[0]", out(reg) seen);
        seen == data
    });
    check(b"sysinfo", sys!(99, back.as_mut_ptr()) == 0 && word(back, 32) > 1 << 28 && word(back, 40) < word(back, 32));
    check(b"uname", sys!(63, back.as_mut_ptr()) == 0 && back.starts_with(b"Linux\0"));
    let mut wanted = [1u64 | 4 << 32];
    check(b"poll", sys!(7, wanted.as_mut_ptr(), 1, 0) == 1 && core::ptr::read_volatile(&wanted[0]) == 1 | 4 << 32 | 4 << 48);
    check(b"terminal", sys!(16, 1, 0x5413, back.as_mut_ptr()) == 0 && sys!(16, 0, 0x5401, back.as_mut_ptr()) == 0);
    let pieces = [b"writev ".as_ptr() as usize, 7, b"works\n".as_ptr() as usize, 6];
    check(b"writev", sys!(20, 1, pieces.as_ptr(), 2) == 13);
    check(b"registers survive", {
        let (mut b, mut c, mut d) = (11usize, 22usize, 33usize);
        asm!("mov eax, 39", "syscall", inout("r12") b, inout("r13") c, inout("r14") d, out("rax") _, out("rcx") _, out("r11") _);
        (b, c, d) == (11, 22, 33)
    });
    check(b"no threads", sys!(56, 0, 0, 0, 0, 0) == -38);
    number(COUNTS.0);
    print(b" checks passed, ");
    number(COUNTS.1);
    print(b" failed\n");
    exit((COUNTS.1 != 0) as usize)
}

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

fn call(number: usize, a: &[usize]) -> isize {
    let mut result = number as isize;
    let at = |place: usize| a.get(place).copied().unwrap_or(0);
    unsafe {
        asm!("syscall", inlateout("rax") result, in("rdi") at(0), in("rsi") at(1), in("rdx") at(2), in("r10") at(3),
             in("r8") at(4), in("r9") at(5), out("rcx") _, out("r11") _, options(nostack));
    }
    result
}
macro_rules! sys {
    ($n:expr $(, $a:expr)*) => { call($n, &[$($a as usize),*]) };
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
    check(b"open file without a name", {
        let gone = b"gone.dat\0".as_ptr();
        let file = sys!(2, gone, 0o1102);
        let fine = sys!(1, file, b"still".as_ptr(), 5) == 5 && sys!(87, gone) == 0 && sys!(21, gone, 0) == -2 && sys!(1, file, b" here".as_ptr(), 5) == 5
            && sys!(17, file, back.as_mut_ptr(), 100, 0) == 10 && back.starts_with(b"still here");
        // A new name for an open file, over another one that is open, too.
        let other = sys!(2, b"other.dat\0".as_ptr(), 0o1102);
        let third = sys!(2, gone, 0o1102);
        let moved = sys!(82, gone, b"other.dat\0".as_ptr()) == 0 && sys!(1, third, b"new".as_ptr(), 3) == 3 && sys!(1, other, b"old one".as_ptr(), 7) == 7
            && sys!(4, b"other.dat\0".as_ptr(), facts.as_mut_ptr()) == 0 && word(&facts, 48) == 3;
        for handle in [file, other, third] { sys!(3, handle); }
        fine && moved && sys!(87, b"other.dat\0".as_ptr()) == 0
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
                break sys!(3, folder) == 0 && total == 3 && names == 1 && size == 0;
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
        let place = sys!(9, 0, 4096, 1, 2, file, 0);
        sys!(3, file);
        file >= 3 && place > 0 && (*(place as *const [u8; 4])) == *b"\x7fELF"
    });
    check(b"mremap", {
        let place = sys!(9, 0, 8192, 3, 0x22, -1isize, 0);
        let wall = sys!(9, place + 8192, 4096, 1, 0x32, -1isize, 0);
        *((place + 8000) as *mut u8) = 77;
        let moved = sys!(25, place, 8192, 1 << 20, 1);
        wall == place + 8192 && moved > 0 && moved != place && *((moved + 8000) as *const u8) == 77 && *((moved + 900_000) as *const u8) == 0
            && sys!(1, 1, place, 1) == -14 && sys!(25, moved, 1 << 20, 4096, 0) == moved && sys!(1, 1, moved + 4096, 1) == -14
    });
    check(b"many areas", {
        // Neighbors with the same rights count as one area.
        (0..3000).all(|_| sys!(9, 0, 4096, 3, 0x22, -1isize, 0) > 0)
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
    let (mut covered, mut ours) = (0usize, 0u128);
    for piece in 2..128usize {
        let at = piece << 21;
        if sys!(9, at, 2 << 20, 3, 0x10_0022, -1isize, 0) == at as isize {
            core::ptr::write_bytes(at as *mut u8, 0xff, 2 << 20);
            covered += 2;
            ours |= 1 << piece;
        }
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
    // Give the pages back. A copy of this program for a child stays small then.
    check(b"low memory returned", (2..128usize).all(|piece| ours >> piece & 1 == 0 || sys!(11, piece << 21, 2 << 20) == 0));
    check(b"sysinfo", sys!(99, back.as_mut_ptr()) == 0 && word(back, 32) > 1 << 28 && word(back, 40) < word(back, 32));
    check(b"uname", sys!(63, back.as_mut_ptr()) == 0 && back.starts_with(b"Linux\0"));
    let mut wanted = [1u64 | 4 << 32];
    check(b"poll", sys!(7, wanted.as_mut_ptr(), 1, 0) == 1 && core::ptr::read_volatile(&wanted[0]) == 1 | 4 << 32 | 4 << 48);
    check(b"terminal", sys!(16, 1, 0x5413, back.as_mut_ptr()) == 0 && sys!(16, 0, 0x5401, back.as_mut_ptr()) == 0);
    terminal(stack);
    let pieces = [b"writev ".as_ptr() as usize, 7, b"works\n".as_ptr() as usize, 6];
    check(b"writev", sys!(20, 1, pieces.as_ptr(), 2) == 13);
    check(b"registers survive", {
        let (mut b, mut c, mut d) = (11usize, 22usize, 33usize);
        asm!("mov eax, 39", "syscall", inout("r12") b, inout("r13") c, inout("r14") d, out("rax") _, out("rcx") _, out("r11") _);
        (b, c, d) == (11, 22, 33)
    });
    children();
    signals();
    pages();
    clocks();
    threads();
    waiting();
    links();
    told();
    halts();
    number(COUNTS.0);
    print(b" checks passed, ");
    number(COUNTS.1);
    print(b" failed\n");
    exit((COUNTS.1 != 0) as usize)
}

/// Row and column that the terminal reports for its cursor, counted from one.
/// Nothing within two seconds is no answer.
unsafe fn cursor() -> Option<(usize, usize)> {
    print(b"\x1b[6n");
    let (mut numbers, mut at, mut started) = ([0usize; 2], 0usize, false);
    for _ in 0..16 {
        let mut wanted = [1u64 << 32];
        let mut byte = 0u8;
        if sys!(7, wanted.as_mut_ptr(), 1, 2000) != 1 || sys!(0, 0, &mut byte as *mut u8, 1) != 1 {
            return None;
        }
        match byte {
            27 => started = true,
            b'[' if started => {}
            b'0'..=b'9' if started => numbers[at] = numbers[at] * 10 + usize::from(byte - b'0'),
            b';' if started && at == 0 => at = 1,
            b'R' if started && at == 1 => return Some((numbers[0], numbers[1])),
            _ => return None,
        }
    }
    None
}

/// The terminal: its size in letters, its name, and its answers to programs
/// that draw the whole screen.
unsafe fn terminal(stack: *const usize) {
    let mut size = [0u16; 4];
    check(b"terminal size in letters", sys!(16, 1, 0x5413, size.as_mut_ptr()) == 0 && (3..=80).contains(&size[0]) && (10..=160).contains(&size[1]));
    // A letter takes 12 by 20 points, or twice that in large text.
    let points = |letters: u16, each: u16| letters * each;
    check(b"terminal size in points", (1..=2).any(|scale| size[2] == points(size[1], 12 * scale) && size[3] == points(size[0], 20 * scale)));
    // The settings of a program follow its arguments and a zero.
    let mut at = *stack + 2;
    let mut named = false;
    while *stack.add(at) != 0 {
        named |= core::slice::from_raw_parts(*stack.add(at) as *const u8, 11) == b"TERM=xterm\0";
        at += 1;
    }
    check(b"terminal name", named);
    // Single keys without echo, as programs read them that draw the screen.
    let mut usual = [0u8; 36];
    sys!(16, 0, 0x5401, usual.as_mut_ptr());
    let mut single = usual;
    single[12] &= !0x0a;
    (single[22], single[23]) = (0, 1);
    check(b"single keys", sys!(16, 0, 0x5402, single.as_ptr()) == 0);
    print(b"\r");
    let start = cursor();
    check(b"terminal says where the cursor is", start.is_some_and(|(row, column)| (1..=usize::from(size[0])).contains(&row) && column == 1));
    let row = start.map_or(0, |(row, _)| row);
    print(b"abc");
    check(b"cursor behind text", cursor() == Some((row, 4)));
    print(b"\x1b[5C\x1b[2D");
    check(b"cursor moved by a program", cursor() == Some((row, 7)));
    print(b"\x1b[999;999H");
    check(b"cursor stops at the last cell", cursor() == Some((usize::from(size[0]), usize::from(size[1]))));
    // Back to where this began, and nothing stays of it.
    print(b"\x1b[");
    number(row as u32);
    print(b";1H\x1b[K");
    check(b"cursor placed and row erased", cursor() == Some((row, 1)));
    // Colors pass and are no text. The second screen returns the first.
    print(b"\x1b[1;31m\x1b[0m\x1b[?1049h\x1b[2Jsecond\x1b[?1049l");
    check(b"second screen returns the cursor", cursor() == Some((row, 1)));
    check(b"usual keys again", sys!(16, 0, 0x5402, usual.as_ptr()) == 0);
}

/// Start a copy of this program that runs some code and ends with its result.
unsafe fn copy(work: impl Fn() -> usize) -> isize {
    let id = sys!(57);
    if id == 0 {
        exit(work());
    }
    id
}
unsafe fn ended(id: isize) -> i32 {
    let mut status = -1i32;
    if sys!(61, id, &mut status as *mut i32, 0, 0) == id { status } else { -1 }
}

static mut SHARED: usize = 5;

unsafe fn children() {
    let own = sys!(39);
    let mut ends = [0i32; 2];
    check(b"pipe", sys!(22, ends.as_mut_ptr()) == 0 && ends[0] >= 3 && ends[1] > ends[0]);
    // Two pipes are two files. diff compares what bash hands it as two pipes.
    let mut more = [0i32; 2];
    sys!(22, more.as_mut_ptr());
    let number = |handle: i32| {
        let mut facts = [0u8; 144];
        sys!(5, handle, facts.as_mut_ptr());
        word(&facts, 8)
    };
    check(b"each pipe is a file of its own", number(ends[0]) == number(ends[1]) && number(ends[0]) != number(more[0]) && number(more[0]) != 0);
    sys!(3, more[0]);
    sys!(3, more[1]);
    SHARED = 6;
    let child = copy(|| {
        // A copy has the same memory, but its own from here on.
        let same = SHARED == 6 && sys!(110) == own && sys!(39) != own;
        SHARED = 7;
        sys!(1, ends[1], [same as u8, 42].as_ptr(), 2);
        3
    });
    check(b"fork", child > 0);
    sys!(3, ends[1]);
    let mut data = [0u8; 8];
    check(b"child writes", sys!(0, ends[0], data.as_mut_ptr(), 8) == 2 && data.starts_with(&[1, 42]));
    check(b"end of a pipe", sys!(0, ends[0], data.as_mut_ptr(), 8) == 0);
    check(b"exit status", ended(child) == 3 << 8 && SHARED == 6);
    check(b"no more children", sys!(61, -1isize, 0, 0, 0) == -10);
    sys!(3, ends[0]);

    // More than a pipe holds has to wait for the reader.
    sys!(22, ends.as_mut_ptr());
    let child = copy(|| {
        sys!(3, ends[0]);
        (0..60).all(|_| sys!(1, ends[1], BLOCK.as_ptr(), 5000) == 5000) as usize
    });
    sys!(3, ends[1]);
    let back = &mut *core::ptr::addr_of_mut!(BACK);
    let mut total = 0;
    loop {
        let size = sys!(0, ends[0], back.as_mut_ptr(), 9100);
        if size <= 0 || !back.iter().take(size as usize).all(|&b| b == 7) {
            break;
        }
        total += size;
    }
    check(b"long pipe", total == 300_000 && ended(child) == 1 << 8);
    sys!(3, ends[0]);

    // Another program takes the place of a copy. Its output goes into a pipe.
    sys!(22, ends.as_mut_ptr());
    let child = copy(|| {
        sys!(33, ends[1], 1);
        sys!(3, ends[0]);
        sys!(3, ends[1]);
        let words = [b"hello\0".as_ptr(), b"exit\0".as_ptr(), core::ptr::null()];
        let settings = [b"A=B\0".as_ptr(), core::ptr::null()];
        sys!(59, b"Programs/hello-linux\0".as_ptr(), words.as_ptr(), settings.as_ptr());
        99
    });
    sys!(3, ends[1]);
    while sys!(0, ends[0], back.as_mut_ptr(), 9100) > 0 {}
    check(b"execve", ended(child) == 7 << 8);
    check(b"execve of nothing", sys!(59, b"missing\0".as_ptr(), 0, 0) == -2 && sys!(59, b"Documents\0".as_ptr(), 0, 0) == -13
        && sys!(59, b"guests.txt\0".as_ptr(), 0, 0) < 0);
    sys!(3, ends[0]);
    check(b"kill", {
        let child = copy(|| loop { sys!(34); });
        sys!(61, child, 0, 1, 0) == 0 && sys!(62, child, 0) == 0 && sys!(62, child, 15) == 0 && ended(child) == 15 && sys!(62, child, 15) == -3
    });
    check(b"a crash ends only the child", {
        let child = copy(|| *(core::hint::black_box(8usize) as *const usize));
        ended(child) == 11
    });
    check(b"close on exec", {
        let file = sys!(2, b"/dev/null\0".as_ptr(), 0o2000000);
        sys!(72, file, 1, 0) == 1 && sys!(72, file, 2, 0) == 0 && sys!(72, file, 1, 0) == 0 && sys!(3, file) == 0
    });
    check(b"dup", {
        let file = sys!(2, b"dup.txt\0".as_ptr(), 0o1102);
        let second = sys!(32, file);
        let third = sys!(72, file, 0, 20);
        // All of them share one position.
        let fine = second > file && third == 20 && sys!(1, file, b"ab".as_ptr(), 2) == 2 && sys!(1, second, b"cd".as_ptr(), 2) == 2 && sys!(8, third, 0, 1) == 4;
        sys!(3, file); sys!(3, second); sys!(3, third);
        fine && sys!(87, b"dup.txt\0".as_ptr()) == 0
    });
}

static mut CAUGHT: [usize; 4] = [0; 4];
global_asm!(".globl leave", "leave:", "mov eax, 15", "syscall");
extern "C" { fn leave(); }

/// Linux passes the number, facts and registers. The flags say that we want them.
unsafe extern "sysv64" fn caught(number: usize, facts: *const usize, context: *mut usize) {
    CAUGHT[0] += 1;
    CAUGHT[1] = number;
    CAUGHT[2] = *facts.add(2);
    if number == 11 {
        // Go on behind the instruction that failed. It is three bytes long.
        *context.add(21) += 3;
    }
}

unsafe fn handle(number: usize, address: usize, flags: usize) -> isize {
    let action = [address, flags | 0x0400_0000, leave as *const () as usize, 0];
    sys!(13, number, action.as_ptr(), 0, 8)
}

unsafe fn signals() {
    let own = sys!(39);
    check(b"sigaction", handle(10, caught as *const () as usize, 4) == 0 && handle(9, caught as *const () as usize, 4) == -22);
    let before = 0x1122_3344usize;
    let kept: usize;
    asm!("syscall", inout("rax") 62usize => _, in("rdi") own, in("rsi") 10usize, inout("r12") before => kept, out("rcx") _, out("r11") _);
    check(b"handler", CAUGHT[0] == 1 && CAUGHT[1] == 10 && kept == before);
    let (mask, mut old) = (1u64 << 9, 0u64);
    sys!(14, 0, &mask as *const u64, &mut old as *mut u64, 8);
    sys!(62, own, 10);
    let held = CAUGHT[0] == 1;
    let mut waits = 0u64;
    sys!(127, &mut waits as *mut u64, 8);
    sys!(14, 2, &old as *const u64, 0, 8);
    check(b"blocked signal", held && waits == mask && CAUGHT[0] == 2);
    handle(11, caught as *const () as usize, 4);
    asm!("mov rax, [rcx]", in("rcx") 0x18usize, out("rax") _);
    check(b"handler for a crash", CAUGHT[1] == 11 && CAUGHT[2] == 0x18);
    handle(11, 0, 0);
    check(b"interrupted sleep", {
        let child = copy(|| {
            let pause = [0u64, 60_000_000];
            sys!(35, pause.as_ptr(), 0);
            sys!(62, own, 10);
            0
        });
        let pause = [5u64, 0];
        sys!(35, pause.as_ptr(), 0) == -4 && ended(child) == 0
    });
    check(b"ignored signal", handle(10, 1, 0) == 0 && sys!(62, own, 10) == 0 && CAUGHT[0] == 4);
    check(b"broken pipe", {
        let mut ends = [0i32; 2];
        sys!(22, ends.as_mut_ptr());
        sys!(3, ends[0]);
        handle(13, 1, 0);
        let refused = sys!(1, ends[1], b"x".as_ptr(), 1) == -32;
        handle(13, 0, 0);
        let child = copy(|| sys!(1, ends[1], b"x".as_ptr(), 1) as usize);
        sys!(3, ends[1]);
        refused && ended(child) == 13
    });
    // A handler can run on a stack of its own.
    let back = core::ptr::addr_of_mut!(BACK) as usize;
    let stack = [back, 0, 9100];
    handle(10, on_stack as *const () as usize, 0x0800_0000);
    check(b"signal stack", sys!(131, stack.as_ptr(), 0) == 0 && sys!(62, own, 10) == 0 && (back..back + 9100).contains(&CAUGHT[3]));
}
unsafe extern "sysv64" fn on_stack(_: usize) {
    let here = 0u8;
    CAUGHT[3] = &here as *const u8 as usize;
}

/// Milliseconds on the clock that only runs on.
unsafe fn now() -> u64 {
    let mut clock = [0u64; 2];
    sys!(228, 1, clock.as_mut_ptr());
    clock[0] * 1000 + clock[1] / 1_000_000
}

/// A number in a text: the one after so many spaces, read to its last digit.
fn field(text: &[u8], place: usize) -> u64 {
    let mut parts = text.split(|&b| b == b' ');
    let part = parts.nth(place).unwrap_or_default();
    part.iter().take_while(|b| b.is_ascii_digit()).fold(0, |n, b| n * 10 + u64::from(b - b'0'))
}

/// Read a whole small file. Returns how many bytes came.
unsafe fn slurp(name: &[u8], out: &mut [u8]) -> usize {
    let file = sys!(2, name.as_ptr(), 0);
    let size = sys!(0, file, out.as_mut_ptr(), out.len());
    sys!(3, file);
    if file < 0 || size < 0 { 0 } else { size as usize }
}

/// Wait for news of some children with these options. Returns who and what.
unsafe fn heard(whom: isize, options: usize) -> (isize, i32) {
    let mut status = -1i32;
    (sys!(61, whom, &mut status as *mut i32, options, 0), status)
}

unsafe fn nap(milliseconds: u64) {
    sys!(35, [milliseconds / 1000, milliseconds % 1000 * 1_000_000].as_ptr(), 0);
}

/// Programs halt and go on, alone and as jobs, and their parent hears of it.
unsafe fn halts() {
    let own = sys!(39);
    let job = sys!(111);
    check(b"job of the program", job > 0 && sys!(121, 0) == job && sys!(121, own) == job && sys!(124, 0) > 0);
    // The checker runs in front, so its job has the keyboard.
    let mut front = 0u32;
    check(b"job with the keyboard", sys!(16, 0, 0x540f, &mut front as *mut u32) == 0 && front as isize == job);
    // A child sleeps a little and ends with 7. Halted, it does neither.
    let child = copy(|| {
        nap(120);
        7
    });
    check(b"a child keeps the job", sys!(121, child) == job);
    check(b"halt a child", sys!(62, child, 19) == 0 && heard(child, 2) == (child, 0x137f));
    let mut text = [0u8; 256];
    let mut name = [0u8; 32];
    let mut digits = [0u8; 10];
    let mut value = child as u64;
    let mut count = 0;
    while value != 0 && count < 10 {
        if let Some(slot) = digits.get_mut(count) {
            *slot = b'0' + (value % 10) as u8;
        }
        (value, count) = (value / 10, count + 1);
    }
    for (slot, byte) in name.iter_mut().zip(b"/proc/".iter().chain(digits.iter().take(count).rev()).chain(b"/stat\0")) {
        *slot = *byte;
    }
    let size = slurp(&name, &mut text);
    check(b"a halted program shows", part(&text, 0, size).windows(4).any(|w| w == b") T "));
    nap(300);
    check(b"it rests while halted", heard(child, 1) == (0, -1) && heard(child, 1 | 8) == (0, -1));
    // Halting counts as news once, and only for a parent that asks for it.
    check(b"news once", heard(child, 1 | 2) == (0, -1));
    check(b"go on", sys!(62, child, 18) == 0 && heard(child, 8) == (child, 0xffff));
    check(b"and end", heard(child, 0) == (child, 7 << 8));
    // The signal of the keyboard halts as well, unless the program refuses it.
    let child = copy(|| {
        handle(20, 1, 0);
        nap(150);
        3
    });
    nap(40);
    sys!(62, child, 20);
    check(b"a refused halt", heard(child, 2) == (child, 3 << 8));
    let child = copy(|| {
        nap(2000);
        4
    });
    sys!(62, child, 20);
    check(b"halt from the keyboard", heard(child, 2) == (child, 0x147f));
    // The end reaches a halted program at once. Other signals wait.
    sys!(62, child, 10);
    nap(30);
    check(b"signals wait for a halted program", heard(child, 1) == (0, -1));
    check(b"end a halted program", sys!(62, child, 9) == 0 && heard(child, 0) == (child, 9));
    // Two children as a job of their own: one signal for both, and waiting by job.
    let first = copy(|| {
        nap(3000);
        1
    });
    let second = copy(|| {
        nap(3000);
        2
    });
    check(b"make a job", sys!(109, first, first) == 0 && sys!(109, second, first) == 0 && sys!(121, second) == first && sys!(109, own + 1000, 0) == -3);
    check(b"children of another job", heard(0, 1) == (-10, -1));
    check(b"halt a job", sys!(62, -first, 19) == 0 && heard(-first, 2).1 == 0x137f && heard(-first, 2).1 == 0x137f && heard(-first, 1 | 2) == (0, -1));
    // The keyboard goes to that job and comes back.
    let other = first as u32;
    let mine = job as u32;
    check(b"give the keyboard away", sys!(16, 0, 0x5410, &other as *const u32) == 0 && sys!(16, 0, 0x540f, &mut front as *mut u32) == 0 && front == other
        && sys!(16, 0, 0x5410, &mine as *const u32) == 0);
    check(b"end a job", sys!(62, -first, 15) == 0 && sys!(62, -first, 18) == 0 && heard(-first, 0).1 == 15 && heard(-first, 0).1 == 15 && heard(-first, 0) == (-10, -1));
    check(b"no such job", sys!(62, -first, 0) == -3);
    // A job without the keyboard must not change the terminal or read from
    // it: the program halts until it is in front. One that will not be
    // halted may change the terminal, and gets an error when it reads.
    let child = copy(|| {
        let mut mode = [0u8; 36];
        sys!(109, 0, 0);
        (sys!(16, 0, 0x5401, mode.as_mut_ptr()) == 0 && sys!(16, 0, 0x5402, mode.as_ptr()) == 0) as usize
    });
    check(b"changing the terminal from behind halts", heard(child, 2) == (child, 0x167f));
    sys!(62, child, 9);
    heard(child, 0);
    let child = copy(|| {
        let mut mode = [0u8; 36];
        sys!(109, 0, 0);
        handle(22, 1, 0);
        (sys!(16, 0, 0x5401, mode.as_mut_ptr()) == 0 && sys!(16, 0, 0x5402, mode.as_ptr()) == 0) as usize
    });
    check(b"unless the program refuses to halt", heard(child, 2) == (child, 1 << 8));
    let child = copy(|| {
        let mut byte = 0u8;
        sys!(109, 0, 0);
        sys!(0, 0, &mut byte as *mut u8, 1);
        0
    });
    check(b"reading from behind halts", heard(child, 2) == (child, 0x157f));
    sys!(62, child, 9);
    heard(child, 0);
    let child = copy(|| {
        let (mut byte, held) = (0u8, 1u64 << 20);
        sys!(109, 0, 0);
        sys!(14, 0, &held as *const u64, 0, 8);
        (sys!(0, 0, &mut byte as *mut u8, 1) == -5) as usize
    });
    check(b"or fails when the halt is held back", heard(child, 2) == (child, 1 << 8));
    // A parent is told that a child halted, unless it asked not to be.
    let before = CAUGHT[0];
    handle(17, caught as *const () as usize, 4 | 0x1000_0000);
    let child = copy(|| {
        nap(3000);
        0
    });
    sys!(62, child, 19);
    heard(child, 2);
    check(b"told of a halt", CAUGHT[0] == before + 1 && CAUGHT[1] == 17);
    handle(17, caught as *const () as usize, 4 | 1 | 0x1000_0000);
    sys!(62, child, 18);
    heard(child, 8);
    sys!(62, child, 19);
    heard(child, 2);
    check(b"not told on request", CAUGHT[0] == before + 1);
    handle(17, 0, 0);
    sys!(62, child, 9);
    heard(child, 0);
    // Only who does not lead a job can begin a session.
    check(b"a leader keeps its session", sys!(112) == -1);
    let child = copy(|| (sys!(112) == sys!(39) && sys!(111) == sys!(39) && sys!(124, 0) == sys!(39)) as usize);
    check(b"a new session", heard(child, 0) == (child, 1 << 8));
}

/// Some bytes of a text, or none if it is shorter.
fn part(text: &[u8], from: usize, to: usize) -> &[u8] {
    text.get(from..to).unwrap_or_default()
}

/// What the system tells about itself and its programs in /proc.
unsafe fn told() {
    let mut text = [0u8; 512];
    let mut more = [0u8; 512];
    // Hundredths of a second since the start, before and after a short sleep.
    let hundredths = |text: &[u8]| {
        let rest = text.iter().position(|&b| b == b'.').and_then(|dot| text.get(dot + 1..)).map_or(0, |rest| field(rest, 0));
        field(text, 0) * 100 + rest
    };
    let size = slurp(b"/proc/uptime\0", &mut text);
    let before = hundredths(part(&text, 0, size));
    sys!(35, [0u64, 320_000_000].as_ptr(), 0);
    let size = slurp(b"/proc/uptime\0", &mut text);
    let passed = hundredths(part(&text, 0, size)).wrapping_sub(before);
    check(b"uptime keeps time", (28..=48).contains(&passed));
    // The program finds itself: by its number, among its threads, and the file that it runs.
    let id = sys!(39) as u64;
    let size = slurp(b"/proc/self/stat\0", &mut text);
    let stat = part(&text, 0, size);
    check(b"stat of the program", size > 60 && field(stat, 0) == id && stat.windows(9).any(|w| w == b" (check) ") && field(stat, 19) == 1);
    let folder = sys!(2, b"/proc/self/task\0".as_ptr(), 0o200000);
    let size = sys!(217, folder, more.as_mut_ptr(), more.len()).max(0) as usize;
    // Every entry has its length at byte 16, its kind at byte 18 and its name
    // from byte 19. One of them is a folder with the number of the program,
    // and no other thread is left.
    let (mut at, mut numbers, mut entry) = (0usize, 0, &b""[..]);
    while at + 19 < size {
        let name = part(&more, at + 19, at + 40);
        if name.first().is_some_and(u8::is_ascii_digit) {
            numbers += 1;
            if more.get(at + 18) == Some(&4) && field(name, 0) == id {
                entry = name;
            }
        }
        at += (word(&more, at + 16) as u16 as usize).max(20);
    }
    check(b"threads are listed", folder >= 0 && numbers == 1 && !entry.is_empty());
    check(b"no such thread", sys!(257, folder, b"self\0".as_ptr(), 0) == -2);
    let mut name = [0u8; 48];
    let digits = entry.iter().take_while(|b| b.is_ascii_digit());
    for (slot, byte) in name.iter_mut().zip(b"/proc/self/task/".iter().chain(digits).chain(b"/stat\0")) {
        *slot = *byte;
    }
    let size = slurp(&name, &mut text);
    check(b"stat of a thread", size > 60 && field(part(&text, 0, size), 0) == id);
    sys!(3, folder);
    let size = sys!(89, b"/proc/self/exe\0".as_ptr(), text.as_mut_ptr(), 512).max(0) as usize;
    check(b"link to the program", part(&text, 0, size).ends_with(b"/check") && text.first() == Some(&b'/'));
    let folder = sys!(2, b"/proc/self\0".as_ptr(), 0o200000);
    let other = sys!(267, folder, b"exe\0".as_ptr(), more.as_mut_ptr(), 512);
    check(b"link from its folder", other == size as isize && part(&more, 0, size) == part(&text, 0, size));
    sys!(3, folder);
    // The arguments as they were given, each with a zero behind it.
    let size = slurp(b"/proc/self/cmdline\0", &mut text);
    check(b"arguments", part(&text, 0, size).ends_with(b"check\0one\0two\0"));
    // Work counts as time of the program. Sleeping does not.
    let time = |text: &mut [u8; 512]| {
        let size = slurp(b"/proc/self/stat\0", text);
        field(text.get(..size).unwrap_or_default(), 13)
    };
    let before = time(&mut text);
    sys!(35, [0u64, 200_000_000].as_ptr(), 0);
    let slept = time(&mut text).wrapping_sub(before);
    let (start, mut turns) = (now(), 0u64);
    while now().wrapping_sub(start) < 300 {
        turns = turns.wrapping_add(1);
    }
    let worked = time(&mut text).wrapping_sub(before).wrapping_sub(slept);
    // A busy computer may give the machine less time than its clock says.
    let fine = slept <= 3 && (15..=60).contains(&worked) && turns > 0;
    check(b"time of the program", fine);
    if !fine {
        // Hundredths of a second while it slept, and while it worked.
        number(slept as u32);
        print(b" ");
        number(worked as u32);
        print(b"\n");
    }
    let size = slurp(b"/proc/loadavg\0", &mut text);
    let load = part(&text, 0, size);
    let slash = load.iter().position(|&b| b == b'/').unwrap_or(0);
    check(b"load", size > 16 && slash > 0 && field(load.get(slash + 1..).unwrap_or_default(), 0) >= 1
        && load.get(slash.wrapping_sub(1)).is_some_and(|&b| b >= b'1'));
    check(b"one user for files", sys!(122, 0) == 0 && sys!(123, 0) == 0);
}

/// A page that left, or lost a right, is gone for the processor at once.
unsafe fn pages() {
    let place = sys!(9, 0, 4096, 3, 0x22, -1isize, 0) as usize;
    core::ptr::write_volatile(place as *mut u8, 1);
    sys!(11, place, 4096);
    // The same address again is a new page. What the program writes there
    // is what the kernel reads there.
    let again = sys!(9, place, 4096, 3, 0x32, -1isize, 0) as usize;
    let fresh = again == place && core::ptr::read_volatile(place as *const u8) == 0;
    core::ptr::write_volatile(place as *mut u8, 0x77);
    let mut ends = [0i32; 2];
    sys!(22, ends.as_mut_ptr());
    let mut seen = 0u8;
    let same = sys!(1, ends[1], place, 1) == 1 && sys!(0, ends[0], &mut seen as *mut u8, 1) == 1 && seen == 0x77;
    sys!(3, ends[0]);
    sys!(3, ends[1]);
    check(b"memory that left is gone at once", fresh && same);
    // Writing fails as soon as the page may only be read.
    handle(11, caught as *const () as usize, 4);
    let count = CAUGHT[0];
    sys!(10, place, 4096, 1);
    asm!("mov byte ptr [rcx], 2", in("rcx") place);
    check(b"lost right counts at once", CAUGHT[0] == count + 1 && CAUGHT[2] == place && core::ptr::read_volatile(place as *const u8) == 0x77);
    handle(11, 0, 0);
    sys!(11, place, 4096);
}

/// Clocks that send signals, and waiting for a signal without a handler.
unsafe fn clocks() {
    // The alarm clock that every program has: one signal after 48 ms.
    handle(14, caught as *const () as usize, 4);
    let count = CAUGHT[0];
    let short = [0u64, 0, 0, 48_000];
    let mut old = [9u64; 4];
    check(b"setitimer", sys!(38, 0, short.as_ptr(), old.as_mut_ptr()) == 0 && old == [0; 4]);
    check(b"getitimer", sys!(36, 0, old.as_mut_ptr()) == 0 && old[..3] == [0; 3] && (1..=48_000).contains(&old[3]));
    let pause = [1u64, 0];
    check(b"alarm ends a sleep", sys!(35, pause.as_ptr(), 0) == -4 && CAUGHT[0] == count + 1 && CAUGHT[1] == 14);
    check(b"alarm rests", sys!(36, 0, old.as_mut_ptr()) == 0 && old == [0; 4]);
    check(b"alarm in seconds", sys!(37, 5) == 0 && sys!(37, 0) == 5 && sys!(37, 0) == 0);
    check(b"only the clock of real time", sys!(38, 1, short.as_ptr(), 0) == -22);
    handle(14, 0, 0);
    // A clock of its own sends signal 40, which waits because it is blocked.
    let (mask, mut before) = (1u64 << 39, 0u64);
    sys!(14, 0, &mask as *const u64, &mut before as *mut u64, 8);
    let event = [0x1234u64, 40, 0, 0, 0, 0, 0, 0];
    let mut id = 0i32;
    check(b"timer_create", sys!(222, 1, event.as_ptr(), &mut id as *mut i32) == 0 && id > 0);
    let once = [0u64, 0, 0, 48_000_000];
    let mut left = [9u64; 4];
    check(b"timer_settime", sys!(223, id, 0, once.as_ptr(), 0) == 0);
    check(b"timer_gettime", sys!(224, id, left.as_mut_ptr()) == 0 && left[..3] == [0; 3] && (1..=48_000_000).contains(&left[3]));
    let (mut facts, limit, started) = ([0u64; 16], [2u64, 0], now());
    check(b"wait for the signal of a clock", sys!(128, &mask as *const u64, facts.as_mut_ptr(), limit.as_ptr(), 8) == 40
        && facts[0] as u32 == 40 && facts[1] as u32 == 0xffff_fffe && facts[2] as u32 == id as u32 && facts[3] == 0x1234);
    check(b"clock kept its time", (30..1000).contains(&(now() - started)));
    // A clock that was set for one signal sends no second one.
    let short = [0u64, 40_000_000];
    check(b"wait runs out", sys!(128, &mask as *const u64, 0, short.as_ptr(), 8) == -11);
    let often = [0u64, 32_000_000, 0, 32_000_000];
    sys!(223, id, 0, often.as_ptr(), 0);
    check(b"clock repeats", (0..3).all(|_| sys!(128, &mask as *const u64, 0, limit.as_ptr(), 8) == 40));
    // At rest it stays quiet. A moment on its clock works like a span.
    let rest = [0u64; 4];
    check(b"clock rests", sys!(223, id, 0, rest.as_ptr(), left.as_mut_ptr()) == 0 && left[1] == 32_000_000
        && sys!(128, &mask as *const u64, 0, short.as_ptr(), 8) == -11);
    let mut moment = [0u64; 4];
    sys!(228, 1, moment.as_mut_ptr().add(2));
    moment[3] += 48_000_000;
    if moment[3] >= 1_000_000_000 {
        (moment[2], moment[3]) = (moment[2] + 1, moment[3] - 1_000_000_000);
    }
    let started = now();
    check(b"clock set to a moment", sys!(223, id, 1, moment.as_ptr(), 0) == 0 && sys!(128, &mask as *const u64, 0, limit.as_ptr(), 8) == 40
        && (16..1000).contains(&(now() - started)));
    // A signal sent by hand is told apart from one of the clock.
    sys!(62, sys!(39), 40);
    check(b"signal by hand", sys!(128, &mask as *const u64, facts.as_mut_ptr(), limit.as_ptr(), 8) == 40 && facts[1] as u32 == 0);
    check(b"timer_delete", sys!(226, id) == 0 && sys!(226, id) == -22 && sys!(224, id, left.as_mut_ptr()) == -22);
    // Nobody is told by a silent clock, which only measures.
    let silent = [0u64, 1 << 32, 0, 0, 0, 0, 0, 0];
    check(b"silent clock", sys!(222, 1, silent.as_ptr(), &mut id as *mut i32) == 0 && sys!(223, id, 0, once.as_ptr(), 0) == 0
        && (0..2).all(|_| sys!(128, &mask as *const u64, 0, short.as_ptr(), 8) == -11) && sys!(224, id, left.as_mut_ptr()) == 0 && left == [0; 4]);
    sys!(226, id);
    sys!(14, 2, &before as *const u64, 0, 8);
}

static mut STACKS: [[u64; 1024]; 3] = [[0; 1024]; 3];
static mut GATE: u32 = 0;
static mut SUM: u32 = 0;
static mut GONE: [u32; 3] = [1; 3];
static mut DATA: [usize; 3] = [100, 200, 300];

unsafe extern "sysv64" fn work(which: usize) -> ! {
    // Wait for the gate, then add this thread's own data.
    while core::ptr::read_volatile(core::ptr::addr_of!(GATE)) == 0 {
        sys!(202, core::ptr::addr_of!(GATE), 128, 0, 0);
    }
    let own: usize;
    asm!("mov {}, fs:[0]", out(reg) own);
    let sum = core::ptr::addr_of_mut!(SUM);
    for _ in 0..1000 {
        (*(sum as *const core::sync::atomic::AtomicU32)).fetch_add((own + which) as u32, core::sync::atomic::Ordering::SeqCst);
    }
    sys!(60, 0);
    loop {}
}

unsafe fn threads() {
    const FLAGS: usize = 0x3d0f00; // everything shared, thread data, and a place to clear
    for which in 0..3usize {
        let top = core::ptr::addr_of_mut!(STACKS[which]).cast::<usize>().add(1022);
        *top = work as *const () as usize;
        let id: isize;
        // The new thread takes its first address from its own stack.
        asm!("syscall", "test rax, rax", "jnz 2f", "mov rdi, r12", "ret", "2:",
             inout("rax") 56usize => id, in("rdi") FLAGS, in("rsi") top, in("rdx") core::ptr::addr_of_mut!(GONE[which]),
             in("r10") core::ptr::addr_of_mut!(GONE[which]), in("r8") core::ptr::addr_of!(DATA[which]), in("r12") which, out("rcx") _, out("r11") _);
        if id < 0 {
            check(b"thread starts", false);
            return;
        }
    }
    let pause = [0u64, 40_000_000];
    sys!(35, pause.as_ptr(), 0);
    let waited = core::ptr::read_volatile(core::ptr::addr_of!(SUM)) == 0;
    core::ptr::write_volatile(core::ptr::addr_of_mut!(GATE), 1);
    let woken = sys!(202, core::ptr::addr_of!(GATE), 129, 10);
    for which in 0..3usize {
        // The kernel clears the place and wakes us when the thread has ended.
        loop {
            let value = core::ptr::read_volatile(core::ptr::addr_of!(GONE[which]));
            if value == 0 {
                break;
            }
            sys!(202, core::ptr::addr_of!(GONE[which]), 0, value, 0);
        }
    }
    check(b"threads", waited && woken == 3 && core::ptr::read_volatile(core::ptr::addr_of!(SUM)) == 603_000);
    let limit = [0u64, 30_000_000];
    check(b"futex time limit", sys!(202, core::ptr::addr_of!(GATE), 0, 1, limit.as_ptr()) == -110 && sys!(202, core::ptr::addr_of!(GATE), 0, 5, 0) == -11);
}

unsafe fn waiting() {
    let mut ends = [0i32; 2];
    sys!(293, ends.as_mut_ptr(), 0o4000);
    let mut one = [0u8; 1];
    check(b"pipe that never waits", sys!(0, ends[0], one.as_mut_ptr(), 1) == -11);
    let list = sys!(291, 0);
    let mut event = [0u32; 3];
    event[0] = 1;
    event[1] = 77;
    check(b"epoll", sys!(233, list, 1, ends[0], event.as_ptr()) == 0 && sys!(232, list, event.as_mut_ptr(), 1, 20) == 0);
    let child = copy(|| {
        let pause = [0u64, 40_000_000];
        sys!(35, pause.as_ptr(), 0);
        sys!(1, ends[1], b"!".as_ptr(), 1);
        0
    });
    check(b"epoll wakes", sys!(232, list, event.as_mut_ptr(), 1, 3000) == 1 && core::ptr::read_volatile(&event[1]) == 77);
    ended(child);
    let mut set = [1u64 << ends[0], 0];
    let limit = [1u64, 0];
    check(b"select", sys!(23, ends[0] + 1, set.as_mut_ptr(), 0, 0, limit.as_ptr()) == 1 && core::ptr::read_volatile(&set[0]) == 1 << ends[0]);
    let counter = sys!(290, 0, 0o4000);
    let (mut value, more) = (0u64, 5u64);
    check(b"eventfd", sys!(0, counter, &mut value as *mut u64, 8) == -11 && sys!(1, counter, &more as *const u64, 8) == 8
        && sys!(0, counter, &mut value as *mut u64, 8) == 8 && core::ptr::read_volatile(&value) == 5);
    for handle in [ends[0] as isize, ends[1] as isize, list, counter] {
        sys!(3, handle);
    }
    check(b"every handle came back", sys!(32, 0) == 3 && sys!(3, 3) == 0);
}

unsafe fn links() {
    let mut text = [0u8; 64];
    let mut facts = [0u8; 144];
    sys!(83, b"links\0".as_ptr(), 0o755);
    let file = sys!(2, b"links/file\0".as_ptr(), 0o1101);
    sys!(1, file, b"data".as_ptr(), 4);
    sys!(3, file);
    check(b"symlink", sys!(88, b"links\0".as_ptr(), b"other\0".as_ptr()) == 0 && sys!(88, b"x\0".as_ptr(), b"other\0".as_ptr()) == -17);
    check(b"readlink", sys!(89, b"other\0".as_ptr(), text.as_mut_ptr(), 64) == 5 && text.starts_with(b"links\0"));
    check(b"through a link", sys!(4, b"other/file\0".as_ptr(), facts.as_mut_ptr()) == 0 && word(&facts, 48) == 4);
    check(b"lstat", sys!(6, b"other\0".as_ptr(), facts.as_mut_ptr()) == 0 && word(&facts, 24) as u32 & 0o170000 == 0o120000
        && sys!(4, b"other\0".as_ptr(), facts.as_mut_ptr()) == 0 && word(&facts, 24) as u32 & 0o170000 == 0o040000);
    sys!(88, b"round\0".as_ptr(), b"round\0".as_ptr());
    check(b"circle of links", sys!(4, b"round\0".as_ptr(), facts.as_mut_ptr()) == -40);
    check(b"unlink links", sys!(87, b"round\0".as_ptr()) == 0 && sys!(87, b"other\0".as_ptr()) == 0 && sys!(4, b"links/file\0".as_ptr(), facts.as_mut_ptr()) == 0);
    sys!(87, b"links/file\0".as_ptr());
    sys!(84, b"links\0".as_ptr());
    let file = sys!(2, b"/proc/self/status\0".as_ptr(), 0);
    check(b"proc", sys!(0, file, text.as_mut_ptr(), 64) == 64 && text.starts_with(b"Name:\tcheck\n"));
    sys!(3, file);
    check(b"fsync", sys!(162) == 0);
}

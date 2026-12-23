//! Files that Linux programs expect but nobody stored: /proc and /dev. The text
//! is made when a program reads it.
use crate::{
    foreign::{EXECUTE, WRITE},
    frames::{self, Run},
    linux::TICK,
    path::Path,
    schedule,
    vfs::decimal,
};

const DEVICES: [&[u8]; 9] = [b"null", b"zero", b"random", b"urandom", b"tty", b"console", b"stdin", b"stdout", b"stderr"];
const SYSTEM: [&[u8]; 9] = [b"meminfo", b"uptime", b"loadavg", b"version", b"cpuinfo", b"stat", b"mounts", b"filesystems", b"self"];
const PROGRAM: [&[u8]; 7] = [b"stat", b"statm", b"status", b"cmdline", b"comm", b"maps", b"mounts"];

/// Text that grows until its buffer is full.
pub struct Text {
    run: Run,
    used: usize,
}

impl Text {
    fn push(&mut self, bytes: &[u8]) -> &mut Self {
        let room = self.run.bytes().get_mut(self.used..).unwrap_or_default();
        for (slot, byte) in room.iter_mut().zip(bytes) {
            *slot = *byte;
            self.used = self.used.wrapping_add(1);
        }
        self
    }

    fn number(&mut self, value: usize) -> &mut Self {
        self.push(decimal(value as u64, &mut [0; 20]))
    }

    /// Hexadecimal digits without zeros in front.
    fn address(&mut self, value: usize) -> &mut Self {
        let digits = (16usize).wrapping_sub(value.leading_zeros() as usize / 4).max(1);
        for index in (0..digits).rev() {
            let digit = value.wrapping_shr(index.wrapping_mul(4) as u32) as u8 & 15;
            self.push(&[if digit < 10 { b'0' } else { b'a' - 10 }.wrapping_add(digit)]);
        }
        self
    }

    pub fn bytes(&self) -> &[u8] {
        self.run.view().get(..self.used).unwrap_or_default()
    }
}

/// The parts of a path below /proc or /dev.
fn parts(path: &Path) -> (&[u8], &[u8], &[u8]) {
    let mut parts = path.as_bytes().split(|&b| b == b'/').filter(|part| !part.is_empty());
    let mut next = || parts.next().unwrap_or_default();
    (next(), next(), next())
}

/// The open file that a name like /dev/fd/3 stands for.
pub fn handle(name: &[u8]) -> Option<usize> {
    let number = match name {
        b"/dev/stdin" => b"0",
        b"/dev/stdout" => b"1",
        b"/dev/stderr" => b"2",
        _ => name.strip_prefix(b"/dev/fd/").or(name.strip_prefix(b"/proc/self/fd/"))?,
    };
    digits(number)
}

fn digits(name: &[u8]) -> Option<usize> {
    if name.is_empty() || name.len() > 9 {
        return None;
    }
    name.iter().try_fold(0usize, |n, b| b.is_ascii_digit().then(|| n.wrapping_mul(10).wrapping_add(usize::from(b & 15))))
}

/// Number of the program that a name in /proc means, if it is running.
unsafe fn program(name: &[u8]) -> Option<usize> {
    if name == b"self" {
        return schedule::current();
    }
    let wanted = digits(name)?;
    let mut found = None;
    schedule::each(&mut |other| if other.group == wanted {
        found = Some(wanted);
    });
    found
}

/// Whether something in /proc or /dev is a folder, if it exists.
pub unsafe fn folder(path: &Path) -> Option<bool> {
    let known = |list: &[&[u8]], name: &[u8]| list.iter().any(|own| *own == name);
    match parts(path) {
        (b"proc" | b"dev", b"", _) => Some(true),
        (b"dev", name, b"") => known(&DEVICES, name).then_some(false),
        (b"proc", name, b"") => if name.first().is_some_and(u8::is_ascii_digit) || name == b"self" {
            program(name).map(|_| true)
        } else {
            known(&SYSTEM, name).then_some(false)
        },
        (b"proc", name, file) => program(name).filter(|_| known(&PROGRAM, file)).map(|_| false),
        _ => None,
    }
}

/// Visit the names in such a folder.
pub unsafe fn names(path: &Path, visit: &mut dyn FnMut(&[u8], bool)) {
    let list: &[&[u8]] = match parts(path) {
        (b"dev", ..) => &DEVICES,
        (_, b"", _) => &SYSTEM,
        _ => &PROGRAM,
    };
    for name in list {
        visit(name, *name == b"self");
    }
    if matches!(parts(path), (b"proc", b"", _)) {
        schedule::each(&mut |other| visit(decimal(other.group as u64, &mut [0; 20]), true));
    }
}

/// What a program reads from such a file.
pub unsafe fn text(path: &Path) -> Option<Text> {
    let mut out = Text { run: Run::take(65_536)?, used: 0 };
    let ticks = crate::task::ticks();
    let hundredths = ticks.wrapping_mul(TICK / 10_000_000) as usize;
    let (_, name, file) = parts(path);
    if !file.is_empty() && file != b"mounts" {
        let wanted = program(name)?;
        schedule::each(&mut |other| if other.group == wanted {
            let title = other.program;
            let title = title.name();
            let title = title.get(..title.len().min(15)).unwrap_or_default();
            match file {
                b"stat" => {
                    out.number(wanted).push(b" (").push(title).push(b") S ").number(other.parent).push(b" 100 100 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 0 ");
                    out.number(other.pages.wrapping_mul(4096)).push(b" ").number(other.pages);
                    out.push(b" 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0\n");
                }
                b"statm" => {
                    // Pages in all, in memory, shared, of code, of libraries, of data and changed.
                    out.number(other.pages).push(b" ").number(other.pages).push(b" 0 0 0 ").number(other.pages).push(b" 0\n");
                }
                b"status" => {
                    out.push(b"Name:\t").push(title).push(b"\nState:\tS (sleeping)\nTgid:\t").number(wanted).push(b"\nPid:\t").number(wanted);
                    out.push(b"\nPPid:\t").number(other.parent).push(b"\nUid:\t0\t0\t0\t0\nGid:\t0\t0\t0\t0\nVmSize:\t").number(other.pages.wrapping_mul(4));
                    out.push(b" kB\nVmRSS:\t").number(other.pages.wrapping_mul(4)).push(b" kB\nThreads:\t1\n");
                }
                b"maps" => other.memory(&mut |start, end, rights| {
                    out.address(start).push(b"-").address(end);
                    out.push(if rights != 0 { b" r" } else { b" -" }).push(if rights & WRITE != 0 { b"w" } else { b"-" });
                    out.push(if rights & EXECUTE != 0 { b"xp" } else { b"-p" }).push(b" 00000000 00:00 0 ");
                    out.push(if end == crate::foreign::END { b"[stack]\n" } else { b"\n" });
                }),
                b"comm" => {
                    out.push(title).push(b"\n");
                }
                _ => {
                    out.push(other.program.as_bytes()).push(b"\0");
                }
            }
        });
        return Some(out);
    }
    match if file.is_empty() { name } else { file } {
        b"meminfo" => {
            let (total, free) = (frames::total().wrapping_mul(4), frames::free().wrapping_mul(4));
            for (label, value) in [(&b"MemTotal: "[..], total), (b"MemFree: ", free), (b"MemAvailable: ", free), (b"Buffers: ", 0), (b"Cached: ", 0),
                                   (b"SwapCached: ", 0), (b"Shmem: ", 0), (b"SReclaimable: ", 0), (b"SwapTotal: ", 0), (b"SwapFree: ", 0)] {
                out.push(label).number(value).push(b" kB\n");
            }
        }
        b"uptime" => {
            let rest = hundredths % 100;
            out.number(hundredths / 100).push(if rest < 10 { b".0" } else { b"." }).number(rest).push(b" 0.00\n");
        }
        b"loadavg" => {
            out.push(b"0.00 0.00 0.00 1/1 100\n");
        }
        b"version" => {
            out.push(b"Linux version 6.1.0 (ms5linux compatible)\n");
        }
        b"cpuinfo" => {
            out.push(b"processor\t: 0\nvendor_id\t: x86-64\nmodel name\t: one processor of the virtual machine\ncpu cores\t: 1\n\n");
        }
        b"stat" => {
            let idle = schedule::idle_cycles().checked_div(core::arch::x86_64::_rdtsc() / (hundredths as u64).max(1)).unwrap_or(0) as usize;
            for label in [&b"cpu  "[..], b"cpu0 "] {
                out.push(label).number(hundredths.saturating_sub(idle)).push(b" 0 0 ").number(idle).push(b" 0 0 0 0 0 0\n");
            }
            // The second in which the system started, as programs count them.
            let started = (crate::clock::real().0 as usize).saturating_sub(hundredths / 100);
            out.push(b"intr 0\nctxt 0\nbtime ").number(started).push(b"\nprocesses 1\nprocs_running 1\nprocs_blocked 0\n");
        }
        b"mounts" => {
            out.push(b"home / ms5fs rw 0 0\nhome /home ms5fs rw 0 0\nproc /proc proc rw 0 0\n");
        }
        b"filesystems" => {
            out.push(b"\tms5fs\nnodev\tproc\n");
        }
        _ => {}
    }
    Some(out)
}

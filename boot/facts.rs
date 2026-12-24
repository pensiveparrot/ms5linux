//! Files that Linux programs expect but nobody stored: /proc and /dev. The text
//! is made when a program reads it.
use crate::{
    foreign::{Wait, EXECUTE, WRITE},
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

/// The first two parts of a path below /dev.
fn parts(path: &Path) -> (&[u8], &[u8], &[u8]) {
    let mut parts = path.as_bytes().split(|&b| b == b'/').filter(|part| !part.is_empty());
    let mut next = || parts.next().unwrap_or_default();
    (next(), next(), next())
}

/// What a path below /proc means.
#[derive(Clone, Copy)]
enum Place<'a> {
    Top,
    /// A file about the whole system.
    System(&'a [u8]),
    /// The folder of a program, or of one of its threads.
    Program(Option<usize>),
    /// The folder with the threads of a program.
    Threads(usize),
    /// A file about a program, or about one of its threads.
    File(usize, Option<usize>, &'a [u8]),
}

fn known(list: &[&[u8]], name: &[u8]) -> bool {
    list.iter().any(|own| *own == name)
}

unsafe fn place(path: &Path) -> Option<Place<'_>> {
    let mut parts = path.as_bytes().split(|&b| b == b'/').filter(|part| !part.is_empty());
    if parts.next()? != b"proc" {
        return None;
    }
    let Some(name) = parts.next() else {
        return Some(Place::Top);
    };
    if !name.first().is_some_and(u8::is_ascii_digit) && name != b"self" {
        return (known(&SYSTEM, name) && parts.next().is_none()).then_some(Place::System(name));
    }
    let group = program(name)?;
    let mut thread = None;
    let mut next = parts.next();
    if next == Some(b"task".as_slice()) {
        let Some(number) = parts.next() else {
            return Some(Place::Threads(group));
        };
        let wanted = digits(number)?;
        let mut found = false;
        schedule::every(&mut |other| found |= other.group == group && other.id == wanted);
        if !found {
            return None;
        }
        thread = Some(wanted);
        next = parts.next();
    }
    let place = match next {
        None => Place::Program(thread),
        Some(file) if known(&PROGRAM, file) => Place::File(group, thread, file),
        Some(_) => return None,
    };
    parts.next().is_none().then_some(place)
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

/// The file that a program runs, if the path is the link to it: /proc/7/exe.
pub unsafe fn runs(path: &Path) -> Option<Path> {
    let mut parts = path.as_bytes().split(|&b| b == b'/').filter(|part| !part.is_empty());
    if parts.next()? != b"proc" {
        return None;
    }
    let group = program(parts.next()?)?;
    let mut next = parts.next()?;
    if next == b"task" {
        parts.next()?;
        next = parts.next()?;
    }
    if next != b"exe" || parts.next().is_some() {
        return None;
    }
    let mut found = None;
    schedule::each(&mut |other| if other.group == group {
        found = Some(other.program);
    });
    found
}

/// Whether something in /proc or /dev is a folder, if it exists.
pub unsafe fn folder(path: &Path) -> Option<bool> {
    match parts(path) {
        (b"dev", b"", _) => Some(true),
        (b"dev", name, b"") => known(&DEVICES, name).then_some(false),
        (b"dev", ..) => None,
        _ => Some(matches!(place(path)?, Place::Top | Place::Program(..) | Place::Threads(_))),
    }
}

/// Visit the names in such a folder.
pub unsafe fn names(path: &Path, visit: &mut dyn FnMut(&[u8], bool)) {
    if parts(path).0 == b"dev" {
        for name in DEVICES {
            visit(name, false);
        }
        return;
    }
    match place(path) {
        Some(Place::Top) => {
            for name in SYSTEM {
                visit(name, name == b"self");
            }
            schedule::each(&mut |other| visit(decimal(other.group as u64, &mut [0; 20]), true));
        }
        Some(Place::Program(thread)) => {
            for name in PROGRAM {
                visit(name, false);
            }
            if thread.is_none() {
                visit(b"task", true);
            }
        }
        Some(Place::Threads(group)) => schedule::every(&mut |other| if other.group == group {
            visit(decimal(other.id as u64, &mut [0; 20]), true);
        }),
        _ => {}
    }
}

/// Hundredths of a second in this many ticks of the system.
fn hundredths(ticks: u64) -> usize {
    (ticks.wrapping_mul(TICK) / 10_000_000) as usize
}

/// What a program reads from such a file.
pub unsafe fn text(path: &Path) -> Option<Text> {
    let mut out = Text { run: Run::take(65_536)?, used: 0 };
    let now = hundredths(crate::task::ticks());
    // Cycles of the processor in a hundredth of a second.
    let cycles = schedule::pace();
    // A program may have ended since someone opened its file. Then the file is empty.
    let Some(place) = place(path) else {
        return Some(out);
    };
    let file = match place {
        Place::File(group, thread, file) if file != b"mounts" => {
            // The threads of the program, whether any of them works, and the
            // time that they had. A thread counts for itself alone.
            let (mut count, mut busy, mut spent) = (0usize, false, 0u64);
            schedule::every(&mut |other| if other.group == group {
                count = count.wrapping_add(1);
                if thread.map_or(true, |id| id == other.id) {
                    busy |= other.wait == Wait::Nothing;
                    spent = spent.wrapping_add(other.spent);
                }
            });
            let number = thread.unwrap_or(group);
            schedule::each(&mut |other| if other.group == group {
                // It works, sleeps, or was halted until someone lets it go on.
                let state: &[u8] = if other.halted != 0 { b"T" } else if busy { b"R" } else { b"S" };
                let title = other.program;
                let title = title.name();
                let title = title.get(..title.len().min(15)).unwrap_or_default();
                match file {
                    b"stat" => {
                        // The numbers of the program, of the one that started it, of its group and
                        // of its session, no terminal, then faults and times in hundredths of a second.
                        out.number(number).push(b" (").push(title).push(b") ").push(state).push(b" ").number(other.parent);
                        out.push(b" ").number(other.job).push(b" ").number(other.session).push(b" 0 -1 0 0 0 0 0 ");
                        out.number(spent.checked_div(cycles).unwrap_or(0) as usize).push(b" 0 0 0 20 0 ").number(count).push(b" 0 ");
                        out.number(hundredths(other.born)).push(b" ");
                        out.number(other.pages.wrapping_mul(4096)).push(b" ").number(other.pages);
                        out.push(b" 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0\n");
                    }
                    b"statm" => {
                        // Pages in all, in memory, shared, of code, of libraries, of data and changed.
                        out.number(other.pages).push(b" ").number(other.pages).push(b" 0 0 0 ").number(other.pages).push(b" 0\n");
                    }
                    b"status" => {
                        out.push(b"Name:\t").push(title).push(b"\nState:\t").push(match state {
                            b"T" => b"T (stopped)".as_slice(),
                            b"R" => b"R (running)",
                            _ => b"S (sleeping)",
                        });
                        out.push(b"\nTgid:\t").number(group).push(b"\nPid:\t").number(number);
                        out.push(b"\nPPid:\t").number(other.parent).push(b"\nUid:\t0\t0\t0\t0\nGid:\t0\t0\t0\t0\nVmSize:\t").number(other.pages.wrapping_mul(4));
                        out.push(b" kB\nVmRSS:\t").number(other.pages.wrapping_mul(4)).push(b" kB\nThreads:\t").number(count).push(b"\n");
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
                        // The arguments as they stand in the memory of the program.
                        let (start, size) = other.said;
                        let size = size.min(4096);
                        let mut done = 0usize;
                        let mut part = [0u8; 256];
                        while done < size {
                            let count = size.wrapping_sub(done).min(part.len());
                            let Some(piece) = part.get_mut(..count) else { break };
                            if other.read(start.wrapping_add(done), piece).is_none() {
                                break;
                            }
                            out.push(piece);
                            done = done.wrapping_add(count);
                        }
                        if done == 0 {
                            out.push(other.program.as_bytes()).push(b"\0");
                        }
                    }
                }
            });
            return Some(out);
        }
        Place::File(_, _, file) | Place::System(file) => file,
        _ => return Some(out),
    };
    match file {
        b"meminfo" => {
            let (total, free) = (frames::total().wrapping_mul(4), frames::free().wrapping_mul(4));
            for (label, value) in [(&b"MemTotal: "[..], total), (b"MemFree: ", free), (b"MemAvailable: ", free), (b"Buffers: ", 0), (b"Cached: ", 0),
                                   (b"SwapCached: ", 0), (b"Shmem: ", 0), (b"SReclaimable: ", 0), (b"SwapTotal: ", 0), (b"SwapFree: ", 0)] {
                out.push(label).number(value).push(b" kB\n");
            }
        }
        b"uptime" => {
            let rest = now % 100;
            out.number(now / 100).push(if rest < 10 { b".0" } else { b"." }).number(rest).push(b" 0.00\n");
        }
        b"loadavg" => {
            // No averages are kept. Then the threads that work, all threads and the newest number.
            let (mut busy, mut count, mut newest) = (0usize, 0usize, 0usize);
            schedule::every(&mut |other| {
                busy = busy.wrapping_add((other.wait == Wait::Nothing) as usize);
                count = count.wrapping_add(1);
                newest = newest.max(other.id);
            });
            out.push(b"0.00 0.00 0.00 ").number(busy).push(b"/").number(count).push(b" ").number(newest).push(b"\n");
        }
        b"version" => {
            out.push(b"Linux version 6.1.0 (ms5linux compatible)\n");
        }
        b"cpuinfo" => {
            out.push(b"processor\t: 0\nvendor_id\t: x86-64\nmodel name\t: one processor of the virtual machine\ncpu cores\t: 1\n\n");
        }
        b"stat" => {
            let idle = (schedule::idle_cycles() / cycles) as usize;
            for label in [&b"cpu  "[..], b"cpu0 "] {
                out.push(label).number(now.saturating_sub(idle)).push(b" 0 0 ").number(idle).push(b" 0 0 0 0 0 0\n");
            }
            // The second in which the system started, as programs count them.
            let started = (crate::clock::real().0 as usize).saturating_sub(now / 100);
            let (mut busy, mut newest) = (0usize, 0usize);
            schedule::every(&mut |other| {
                busy = busy.wrapping_add((other.wait == Wait::Nothing) as usize);
                newest = newest.max(other.id);
            });
            out.push(b"intr 0\nctxt 0\nbtime ").number(started).push(b"\nprocesses ").number(newest);
            out.push(b"\nprocs_running ").number(busy).push(b"\nprocs_blocked 0\n");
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

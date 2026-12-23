//! Calls of Linux programs for x86-64. macOS programs use the same ideas under
//! other numbers, so mac() translates those. Both see /home and a terminal.
//! There are no threads, signals, sockets or child processes. A program that
//! needs one gets the usual error, and the shell names the first such call.
use crate::{
    foreign::{number, Outcome, State, EXECUTE, HANDLES, LOWEST, PAGE, READ, WRITE},
    handles::{self, inside, look, Problem, Wish},
    home,
    path::Path,
    volume::Node,
};
use Outcome::{Again, Done, Exit};

/// Nanoseconds between two ticks of the timer.
pub const TICK: u64 = 16_000_000;

/// A random number from the processor, if it can make one.
pub fn chance() -> Option<u64> {
    if core::arch::x86_64::__cpuid(1).ecx >> 30 & 1 == 0 {
        return None;
    }
    let (value, worked): (u64, u8);
    unsafe { core::arch::asm!("rdrand {}", "setc {}", out(reg) value, out(reg_byte) worked, options(nomem, nostack)) };
    (worked != 0).then_some(value)
}

fn failed(problem: Problem) -> Outcome {
    Done((problem as usize).wrapping_neg())
}

/// Seconds since 1970, or since the start for clocks that only measure time.
fn time(clock: usize) -> (u64, u64) {
    let ticks = crate::task::ticks();
    if matches!(clock, 0 | 5) {
        (crate::date::seconds(crate::clock::now()), 0)
    } else {
        (ticks.wrapping_mul(TICK) / 1_000_000_000, ticks.wrapping_mul(TICK) % 1_000_000_000)
    }
}

pub unsafe fn call(state: &mut State, call: usize, a: [usize; 6]) -> Outcome {
    match serve(state, call, a) {
        Ok(outcome) => outcome,
        Err(problem) => failed(problem),
    }
}

unsafe fn serve(state: &mut State, call: usize, a: [usize; 6]) -> Result<Outcome, Problem> {
    let mut text = [0u8; 512];
    Ok(Done(match call {
        0 => return state.get(a[0], a[1], a[2], None),
        17 => return state.get(a[0], a[1], a[2], Some(a[3] as u64)),
        1 => state.put(a[0], a[1], a[2], None)?,
        18 => state.put(a[0], a[1], a[2], Some(a[3] as u64))?,
        19 | 20 => {
            let mut total = 0usize;
            for index in 0..a[2].min(1024) {
                let place = a[1].wrapping_add(index.wrapping_mul(16));
                let part = state.word(place).zip(state.word(place.wrapping_add(8)));
                let (from, size) = part.ok_or(Problem::Address)?;
                if size == 0 {
                    continue;
                }
                let done = if call == 20 { state.put(a[0], from, size, None)? } else {
                    match state.get(a[0], from, size, None)? {
                        Done(done) => done,
                        other => return Ok(if total == 0 { other } else { Done(total) }),
                    }
                };
                total = total.wrapping_add(done);
                if done < size {
                    break;
                }
            }
            total
        }
        2 => {
            let name = state.text(a[0], &mut text).ok_or(Problem::Address)?;
            open(state, name, a[1])?
        }
        257 => {
            let name = name_at(state, a[0], a[1])?;
            open(state, name.as_bytes(), a[2])?
        }
        3 => {
            state.file(a[0])?.kind = handles::FREE;
            0
        }
        4 | 6 => {
            let name = state.text(a[0], &mut text).ok_or(Problem::Address)?;
            let path = state.locate(name)?;
            describe(state, a[1], &look(&path)?)?
        }
        262 if state.text(a[1], &mut text).is_none_or(|name| !name.is_empty()) => {
            let path = name_at(state, a[0], a[1])?;
            describe(state, a[2], &look(&path)?)?
        }
        5 | 262 => {
            let file = *state.file(a[0])?;
            let target = if call == 5 { a[1] } else { a[2] };
            if matches!(file.kind, handles::FILE | handles::FOLDER) {
                describe(state, target, &look(&file.path)?)?
            } else {
                facts(state, target, 0o20620, 0, 1, 0, 1)?
            }
        }
        7 => return poll(state, a),
        8 => state.seek(a[0], a[1] as isize, a[2])?,
        9 => map(state, a)?,
        10 => {
            let (start, end) = pages(a[0], a[1])?;
            state.protect(start, end, rights(a[2])).ok_or(Problem::Denied)?;
            0
        }
        11 => {
            let (start, end) = pages(a[0], a[1])?;
            state.remove(start, end).ok_or(Problem::Memory)?;
            0
        }
        12 => heap(state, a[0]),
        14 if a[2] != 0 => {
            state.write(a[2], &[0; 8]).ok_or(Problem::Address)?;
            0
        }
        28 => {
            if a[2] == 4 {
                let (start, end) = pages(a[0], a[1])?;
                state.clear(start, end);
            }
            0
        }
        // Signals never arrive, every write is on the disk already, and there
        // are no owners or modes. Hints about scheduling are ignored.
        13 | 14 | 24 | 74 | 75 | 90..=94 | 109 | 112 | 115 | 131 | 162 | 260 | 268 | 273 | 306 => 0,
        95 => 0o22,
        76 | 77 => {
            let path = if call == 77 { state.file(a[0])?.path } else { name_at(state, HERE, a[0])? };
            state.resize(&path, a[1] as u64)?;
            0
        }
        99 => {
            let unit = PAGE as u64;
            let (total, free) = (crate::frames::total() as u64, crate::frames::free() as u64);
            let words = [time(1).0, 0, 0, 0, total.wrapping_mul(unit), free.wrapping_mul(unit), 0, 0, 0, 0, 1, 0, 0, 1];
            for (index, word) in words.into_iter().enumerate() {
                state.write(a[0].wrapping_add(index.wrapping_mul(8)), &word.to_le_bytes()).ok_or(Problem::Address)?;
            }
            0
        }
        280 => {
            let path = if a[1] == 0 { state.file(a[0])?.path } else { name_at(state, a[0], a[1])? };
            let mut when = crate::date::seconds(crate::clock::now());
            if a[2] != 0 {
                let (seconds, rest) = state.word(a[2].wrapping_add(16)).zip(state.word(a[2].wrapping_add(24))).ok_or(Problem::Address)?;
                match rest {
                    0x3fff_ffff => {}
                    0x3fff_fffe => return Ok(Done(0)),
                    _ => when = seconds as u64,
                }
            }
            home::volume().stamp(inside(&path)?, when)?;
            0
        }
        16 => {
            if !matches!(state.file(a[0])?.kind, handles::KEYS | handles::SCREEN) {
                return Err(Problem::Seek);
            }
            match a[1] {
                0x5401 => {
                    // Lines, echo and the usual control keys.
                    let mut mode = [0u8; 36];
                    for (slot, byte) in mode.iter_mut().zip([0, 5, 0, 0, 5, 0, 0, 0, 0xbf, 0, 0, 0, 0x3b, 0x8a, 0, 0, 0, 3, 28, 8, 21, 4, 0, 1]) {
                        *slot = byte;
                    }
                    state.write(a[2], &mode).ok_or(Problem::Address)?;
                }
                0x5413 => state.write(a[2], &[25, 0, 80, 0, 0, 0, 0, 0]).ok_or(Problem::Address)?,
                0x5402..=0x5404 => {}
                _ => return Err(Problem::Invalid),
            }
            0
        }
        21 => {
            let name = state.text(a[0], &mut text).ok_or(Problem::Address)?;
            let path = state.locate(name)?;
            look(&path).map(|_| 0)?
        }
        269 | 439 => {
            let path = name_at(state, a[0], a[1])?;
            look(&path).map(|_| 0)?
        }
        32 | 33 | 292 => {
            let file = *state.file(a[0])?;
            let target = if call != 32 { a[1] } else {
                (0..HANDLES).find(|&i| state.files.get(i).is_some_and(|f| f.kind == handles::FREE)).ok_or(Problem::TooMany)?
            };
            *state.files.get_mut(target).ok_or(Problem::NotOpen)? = file;
            target
        }
        72 => match a[1] {
            1 | 2 | 4 => 0,
            3 => if state.file(a[0])?.writable { 2 } else { 0 },
            _ => return Err(Problem::Invalid),
        },
        35 | 230 => {
            let from = if call == 35 { a[0] } else { a[2] };
            let (seconds, rest) = state.word(from).zip(state.word(from.wrapping_add(8))).ok_or(Problem::Address)?;
            let wait = (seconds as u64).saturating_mul(1_000_000_000).saturating_add(rest as u64) / TICK;
            return Ok(sleep(state, wait.saturating_add(1)));
        }
        39 | 111 | 121 | 186 | 218 => 100,
        110 => 1,
        102 | 104 | 107 | 108 => 0,
        60 | 231 => return Ok(Exit(a[0] & 255)),
        63 => {
            for (index, word) in [&b"Linux"[..], b"ms5linux", b"6.1.0", b"ms5linux compatible", b"x86_64", b"(none)"].into_iter().enumerate() {
                let place = a[0].wrapping_add(index.wrapping_mul(65));
                state.write(place, &[0; 65]).and_then(|()| state.write(place, word)).ok_or(Problem::Address)?;
            }
            0
        }
        79 => {
            let folder = state.folder;
            let name = folder.as_bytes();
            if a[1] <= name.len() {
                return Err(Problem::Invalid);
            }
            state.write(a[0], name).and_then(|()| state.write(a[0].wrapping_add(name.len()), &[0])).ok_or(Problem::Address)?;
            name.len().wrapping_add(1)
        }
        80 => {
            let name = state.text(a[0], &mut text).ok_or(Problem::Address)?;
            let path = state.locate(name)?;
            if !look(&path)?.folder {
                return Err(Problem::NotFolder);
            }
            state.folder = path;
            0
        }
        82 | 264 | 316 => {
            let (from, to) = if call == 82 { ((HERE, a[0]), (HERE, a[1])) } else { ((a[0], a[1]), (a[2], a[3])) };
            let (from, to) = (name_at(state, from.0, from.1)?, name_at(state, to.0, to.1)?);
            home::volume().relocate(inside(&from)?, inside(&to)?, b"", true)?;
            0
        }
        83 | 258 => {
            let path = if call == 83 { name_at(state, HERE, a[0])? } else { name_at(state, a[0], a[1])? };
            home::volume().make_folder(inside(&path)?)?;
            0
        }
        84 | 87 | 263 => {
            let path = name_at(state, if call == 263 { a[0] } else { HERE }, a[(call == 263) as usize])?;
            let folder = call == 84 || call == 263 && a[2] & 0x200 != 0;
            if look(&path)?.folder != folder {
                return Err(if folder { Problem::NotFolder } else { Problem::IsFolder });
            }
            home::volume().remove(inside(&path)?, false)?;
            0
        }
        89 | 267 => {
            let (name, target, room) = if call == 89 { (a[0], a[1], a[2]) } else { (a[1], a[2], a[3]) };
            if state.text(name, &mut text).ok_or(Problem::Address)? != b"/proc/self/exe" {
                return Err(Problem::Invalid);
            }
            let program = state.program;
            let name = program.as_bytes();
            let size = name.len().min(room);
            state.write(target, name.get(..size).unwrap_or_default()).ok_or(Problem::Address)?;
            size
        }
        96 | 201 => {
            let (seconds, _) = time(0);
            if call == 96 {
                state.write(a[0], &seconds.to_le_bytes()).and_then(|()| state.write(a[0].wrapping_add(8), &[0; 8])).ok_or(Problem::Address)?;
                0
            } else {
                if a[0] != 0 {
                    state.write(a[0], &seconds.to_le_bytes()).ok_or(Problem::Address)?;
                }
                seconds as usize
            }
        }
        228 | 229 => {
            let (seconds, rest) = if call == 228 { time(a[0]) } else { (0, TICK) };
            state.write(a[1], &seconds.to_le_bytes()).and_then(|()| state.write(a[1].wrapping_add(8), &rest.to_le_bytes())).ok_or(Problem::Address)?;
            0
        }
        97 | 302 => {
            let target = if call == 97 { a[1] } else { a[3] };
            if target != 0 {
                let limit = if a[(call == 302) as usize] == 3 { 8 << 20 } else { usize::MAX };
                state.write(target, &limit.to_le_bytes()).and_then(|()| state.write(target.wrapping_add(8), &limit.to_le_bytes())).ok_or(Problem::Address)?;
            }
            0
        }
        // The only thread is the one that asks, so nobody could wake it.
        202 => if a[1] & 127 == 0 { return Ok(Done(11usize.wrapping_neg())) } else { 0 },
        158 => {
            if a[1] >= crate::foreign::END {
                return Err(Problem::Invalid);
            }
            match a[0] {
                0x1002 => state.bases.0 = a[1],
                0x1001 => state.bases.1 = a[1],
                _ => return Err(Problem::Invalid),
            }
            0
        }
        204 => {
            state.write(a[2], &1u64.to_le_bytes()).ok_or(Problem::Address)?;
            8
        }
        217 => list(state, a)?,
        318 => {
            for index in 0..a[1].min(4096) {
                let byte = chance().ok_or(Problem::Broken)? as u8;
                state.write(a[0].wrapping_add(index), &[byte]).ok_or(Problem::Address)?;
            }
            a[1].min(4096)
        }
        _ => {
            if state.missing == 0 {
                state.missing = call;
            }
            38usize.wrapping_neg()
        }
    }))
}

const HERE: usize = 100usize.wrapping_neg();

/// A name that may be relative to an open folder.
unsafe fn name_at(state: &mut State, folder: usize, at: usize) -> Result<Path, Problem> {
    let mut text = [0u8; 512];
    let name = state.text(at, &mut text).ok_or(Problem::Address)?;
    if folder as u32 == HERE as u32 || name.starts_with(b"/") {
        // Devices are not files of the volume. open() knows them by name.
        return if name.starts_with(b"/dev/") { Ok(Path::from(name)) } else { state.locate(name) };
    }
    let base = state.file(folder)?.path;
    Path::resolve(&base, name).ok_or(Problem::LongName)
}

unsafe fn open(state: &mut State, name: &[u8], flags: usize) -> Result<usize, Problem> {
    let wish = Wish {
        write: flags & 3 != 0, create: flags & 0o100 != 0, fresh: flags & 0o200 != 0, empty: flags & 0o1000 != 0, append: flags & 0o2000 != 0,
    };
    let handle = state.open(name, wish)?;
    if flags & 0o200000 != 0 && state.file(handle)?.kind != handles::FOLDER {
        state.file(handle)?.kind = handles::FREE;
        return Err(Problem::NotFolder);
    }
    Ok(handle)
}

unsafe fn describe(state: &mut State, to: usize, node: &Node) -> Result<usize, Problem> {
    let mode = if node.folder { 0o40755 } else { 0o100755 };
    facts(state, to, mode, node.size as usize, node.tag() as usize | 1, node.modified as usize, 1)
}

unsafe fn facts(state: &mut State, to: usize, mode: usize, size: usize, id: usize, time: usize, links: usize) -> Result<usize, Problem> {
    // Device, number, links, mode, owner, device kind, size, block size, blocks and three times.
    let words = [1, id, links, mode, 0, 0, size, PAGE, size.div_ceil(512), time, 0, time, 0, time, 0, 0, 0, 0];
    for (index, word) in words.into_iter().enumerate() {
        state.write(to.wrapping_add(index.wrapping_mul(8)), &word.to_le_bytes()).ok_or(Problem::Address)?;
    }
    Ok(0)
}

fn pages(at: usize, size: usize) -> Result<(usize, usize), Problem> {
    let end = at.checked_add(size).and_then(|end| end.checked_add(PAGE - 1)).ok_or(Problem::Invalid)? & !(PAGE - 1);
    if at % PAGE != 0 || end <= at || at < LOWEST { Err(Problem::Invalid) } else { Ok((at, end)) }
}

/// Memory that can be written can also be read, as on any such processor.
fn rights(wish: usize) -> usize {
    wish & (READ | WRITE | EXECUTE) | if wish & WRITE != 0 { READ } else { 0 }
}

unsafe fn map(state: &mut State, a: [usize; 6]) -> Result<usize, Problem> {
    let [at, size, wish, flags, handle, from] = a;
    let (anonymous, fixed) = (flags & 0x20 != 0, flags & 0x10_0010 != 0);
    if size == 0 || rights(wish) & (WRITE | EXECUTE) == WRITE | EXECUTE || !anonymous && flags & 1 != 0 && wish & WRITE != 0 {
        return Err(Problem::Invalid);
    }
    let start = if fixed { at } else { state.place(size) };
    let (start, end) = pages(start, size)?;
    if fixed && flags & 0x10 != 0 {
        state.remove(start, end).ok_or(Problem::Memory)?;
    }
    state.add(start, end, rights(wish)).ok_or(Problem::Memory)?;
    if !anonymous {
        let path = state.file(handle)?.path;
        let node = look(&path)?;
        let stored = node.size.saturating_sub(from as u64).min(size as u64) as usize;
        let filled = state.fill(start, stored, 0, |done, part| {
            home::volume().read(&node, from.wrapping_add(done) as u64, part).ok().map(|_| ())
        });
        filled.ok_or(Problem::Memory)?;
    }
    Ok(start)
}

/// Move the end of the heap. Reports the old end if that is impossible.
unsafe fn heap(state: &mut State, wish: usize) -> usize {
    let (first, now) = state.heap;
    let round = |at: usize| at.wrapping_add(PAGE - 1) & !(PAGE - 1);
    if wish < first || wish > first.wrapping_add(1 << 30) {
        return now;
    }
    let (old, new) = (round(now), round(wish));
    let done = if new > old { state.add(old, new, READ | WRITE) } else if new < old { state.remove(new, old) } else { Some(()) };
    if done.is_some() {
        state.heap.1 = wish;
    }
    state.heap.1
}

/// Wait this many ticks. The program repeats the call until they are over.
pub unsafe fn sleep(state: &mut State, ticks: u64) -> Outcome {
    let now = crate::task::ticks();
    if state.wake == 0 {
        state.wake = now.saturating_add(ticks);
    } else if now >= state.wake {
        state.wake = 0;
        return Done(0);
    }
    Again
}

unsafe fn poll(state: &mut State, a: [usize; 6]) -> Result<Outcome, Problem> {
    let mut ready = 0usize;
    for index in 0..a[1].min(HANDLES) {
        let place = a[0].wrapping_add(index.wrapping_mul(8));
        let mut entry = [0u8; 8];
        state.read(place, &mut entry).ok_or(Problem::Address)?;
        let (handle, wanted) = (number(&entry, 0, 4), number(&entry, 4, 2));
        let keys = state.waiting();
        let found = match state.file(handle) {
            Err(_) => 0x20,
            Ok(file) if matches!(file.kind, handles::KEYS | handles::SCREEN) => wanted & if keys { 5 } else { 4 },
            Ok(_) => wanted & 5,
        };
        state.write(place.wrapping_add(6), &(found as u16).to_le_bytes()).ok_or(Problem::Address)?;
        ready = ready.wrapping_add((found != 0) as usize);
    }
    if ready != 0 || a[2] == 0 {
        state.wake = 0;
        return Ok(Done(ready));
    }
    // A key or the end of the time wakes the program.
    state.reading = true;
    let limit = if (a[2] as i32) < 0 { 1 << 40 } else { (a[2] as u64).wrapping_mul(1_000_000) / TICK };
    Ok(sleep(state, limit.saturating_add(1)))
}

/// Entries of an open folder from its position on.
unsafe fn list(state: &mut State, a: [usize; 6]) -> Result<usize, Problem> {
    let file = *state.file(a[0])?;
    if file.kind != handles::FOLDER {
        return Err(Problem::NotFolder);
    }
    let node = look(&file.path)?;
    let (mut seen, mut reached, mut used, mut full) = (0u64, file.at, 0usize, false);
    let mut entry = |state: &mut State, name: &[u8], folder: bool, id: usize| {
        seen = seen.wrapping_add(1);
        if seen <= file.at || full {
            return Some(());
        }
        let size = name.len().wrapping_add(27) & !7;
        if used.wrapping_add(size) > a[2] {
            full = true;
            return Some(());
        }
        let to = a[1].wrapping_add(used);
        state.write(to, &id.to_le_bytes())?;
        state.write(to.wrapping_add(8), &seen.to_le_bytes())?;
        state.write(to.wrapping_add(16), &(size as u16).to_le_bytes())?;
        state.write(to.wrapping_add(18), &[if folder { 4 } else { 8 }])?;
        state.write(to.wrapping_add(19), name)?;
        state.write(to.wrapping_add(19).wrapping_add(name.len()), &[0])?;
        used = used.wrapping_add(size);
        reached = seen;
        Some(())
    };
    let mut fine = entry(state, b".", true, 1).and_then(|()| entry(state, b"..", true, 1)).is_some();
    home::volume().each(&node, &mut |_, item| {
        fine &= entry(state, item.name, item.node.folder, item.node.tag() as usize | 1).is_some();
        Ok(fine)
    })?;
    if !fine {
        return Err(Problem::Address);
    }
    if used == 0 && full {
        return Err(Problem::Invalid);
    }
    state.file(a[0])?.at = reached;
    Ok(used)
}

/// macOS numbers its calls differently and marks them with a class.
pub unsafe fn mac(state: &mut State, number: usize, a: [usize; 6]) -> Outcome {
    let mut a = a;
    let same = match number.wrapping_sub(0x200_0000) {
        1 => 60,
        3 => 0,
        4 => 1,
        5 => {
            let old = a[1];
            a[1] = old & 3 | if old & 8 != 0 { 0o2000 } else { 0 } | if old & 0x200 != 0 { 0o100 } else { 0 }
                | if old & 0x400 != 0 { 0o1000 } else { 0 } | if old & 0x800 != 0 { 0o200 } else { 0 };
            2
        }
        6 => 3,
        10 => 87,
        12 => 80,
        20 => 39,
        24 | 25 | 43 | 47 => 102,
        33 => 21,
        73 => 11,
        74 => 10,
        116 => 96,
        121 => 20,
        128 => 82,
        136 => 83,
        137 => 84,
        153 => 17,
        197 => {
            a[3] = a[3] & 0x13 | if a[3] & 0x1000 != 0 { 0x20 } else { 0 };
            9
        }
        199 => 8,
        other => {
            if state.missing == 0 {
                state.missing = other | 0x200_0000;
            }
            return failed(Problem::Invalid);
        }
    };
    call(state, same, a)
}

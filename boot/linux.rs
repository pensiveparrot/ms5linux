//! Calls of Linux programs for x86-64. macOS programs use the same ideas under
//! other numbers, so mac() translates those. Both see /home and a terminal.
//! A program can start others, connect them with pipes, use threads and handle
//! signals. There is no network. A program that needs something else gets the
//! usual error, and the shell names the first such call if the program fails.
use crate::{
    foreign::{number, Outcome, Program, State, Timer, Wait, EXECUTE, HANDLES, LOWEST, NO_TIMER, PAGE, READ, TIMERS, WRITE},
    frames::Run,
    handles::{self, inside, look, Item, Open, Problem, Wish, CHANGES},
    home,
    loader,
    path::Path,
    schedule,
    signal::{self, Handler},
};
use core::ptr::addr_of_mut;
use Outcome::{Again, Back, Done, End, Exit, New, Replace};

/// Nanoseconds between two ticks of the timer.
pub const TICK: u64 = 16_000_000;
pub const SECOND: u64 = 1_000_000_000;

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
    if matches!(clock, 0 | 5 | 11) {
        unsafe { crate::clock::real() }
    } else {
        (ticks.wrapping_mul(TICK) / SECOND, ticks.wrapping_mul(TICK) % SECOND)
    }
}

pub unsafe fn call(state: &mut Program, call: usize, a: [usize; 6]) -> Outcome {
    if call != 128 {
        // Only the call that sleeps for signals has some to sleep for.
        state.awaited = 0;
    }
    let outcome = match serve(state, call, a) {
        Ok(outcome) => outcome,
        Err(problem) => {
            if problem as usize == Problem::Pipe as usize {
                state.notify(signal::PIPE, true);
            }
            failed(problem)
        }
    };
    if TRACE {
        traced(state, call, a, &outcome);
    }
    outcome
}

/// Whether the calls of programs are listed on the serial line.
static mut TRACE: bool = false;

/// Start or stop listing the calls. Returns whether they are listed now.
pub unsafe fn trace() -> bool {
    TRACE = !TRACE;
    TRACE
}

/// One line for a call: the thread, the number of the call, its first three
/// values, the name of a file if the call has one, and the answer.
unsafe fn traced(state: &mut Program, call: usize, a: [usize; 6], outcome: &Outcome) {
    let mut line = [0u8; 160];
    let mut used = 0usize;
    let mut push = |bytes: &[u8]| {
        for &byte in bytes {
            if let Some(slot) = line.get_mut(used) {
                *slot = if byte.is_ascii_graphic() || byte == b' ' { byte } else { b'?' };
                used = used.wrapping_add(1);
            }
        }
    };
    let hex = |value: usize, out: &mut [u8; 16]| -> usize {
        let digits = (16usize).wrapping_sub(value.leading_zeros() as usize / 4).max(1);
        for (slot, index) in out.iter_mut().zip((0..digits).rev()) {
            let digit = value.wrapping_shr(index.wrapping_mul(4) as u32) as u8 & 15;
            *slot = if digit < 10 { b'0' } else { b'a' - 10 }.wrapping_add(digit);
        }
        digits
    };
    push(b"call ");
    push(crate::vfs::decimal(state.id as u64, &mut [0; 20]));
    push(b" ");
    push(crate::vfs::decimal(call as u64, &mut [0; 20]));
    for value in a.iter().take(3) {
        let mut digits = [0u8; 16];
        let count = hex(*value, &mut digits);
        push(b" ");
        push(digits.get(..count).unwrap_or_default());
    }
    // The calls that begin with a name, and those that take a folder first.
    let name = match call {
        2 | 4 | 6 | 21 | 59 | 76 | 79 | 80 | 82..=90 | 92 | 137 => a[0],
        257..=269 | 316 | 322 | 332 | 437 | 439 => a[1],
        _ => 0,
    };
    let mut text = [0u8; 512];
    if name != 0 {
        if let Some(text) = state.text(name, &mut text) {
            push(b" ");
            push(text.get(..text.len().min(60)).unwrap_or_default());
        }
    }
    match outcome {
        Done(value) if (*value as isize) < 0 && (*value as isize) > -4096 => {
            push(b" = -");
            push(crate::vfs::decimal(value.wrapping_neg() as u64, &mut [0; 20]));
        }
        Done(value) => {
            let mut digits = [0u8; 16];
            let count = hex(*value, &mut digits);
            push(b" = ");
            push(digits.get(..count).unwrap_or_default());
        }
        Again(_) => push(b" waits"),
        _ => push(b" ends or starts"),
    }
    crate::serial::log(line.get(..used).unwrap_or_default());
    crate::serial::log(b"\r\n");
}

/// Write words one after another.
unsafe fn give(state: &mut State, to: usize, words: &[usize]) -> Result<usize, Problem> {
    for (index, word) in (0..words.len()).zip(words) {
        state.write(to.wrapping_add(index.wrapping_mul(8)), &word.to_le_bytes()).ok_or(Problem::Address)?;
    }
    Ok(0)
}

unsafe fn small(state: &mut State, at: usize) -> Result<u32, Problem> {
    let mut bytes = [0; 4];
    state.read(at, &mut bytes).ok_or(Problem::Address)?;
    Ok(u32::from_le_bytes(bytes))
}

unsafe fn give_small(state: &mut State, to: usize, value: usize) -> Result<usize, Problem> {
    state.write(to, &(value as u32).to_le_bytes()).map(|()| 0).ok_or(Problem::Address)
}

/// Does this thread hold a signal back, or does the program ignore it?
fn refuses(state: &Program, number: usize) -> bool {
    let bit = 1u64.wrapping_shl((number as u32).wrapping_sub(1));
    state.mask & bit != 0 || state.handlers.get(number.wrapping_sub(1)).is_some_and(|handler| handler.address == 1)
}

/// Is this a handle of the terminal, used by a program that does not have
/// the keyboard: one of another job, or one behind the prompt of the shell?
unsafe fn behind(state: &mut Program, handle: usize) -> bool {
    let front = (*addr_of_mut!(handles::TERMINAL)).front;
    (state.job != front || state.aside != 0) && state.file(handle).is_ok_and(|file| matches!(file.kind, handles::KEYS | handles::SCREEN))
}

unsafe fn serve(state: &mut Program, call: usize, a: [usize; 6]) -> Result<Outcome, Problem> {
    let mut text = [0u8; 512];
    Ok(Done(match call {
        // The terminal belongs to the job that has the keyboard. Reading it
        // from behind halts a program (handles.rs), and one that will not be
        // halted gets an error instead.
        0 | 19 if behind(state, a[0]) && refuses(state, crate::signal::KEYBOARD) => return Err(Problem::Broken),
        // Changing its mode from behind halts the program too, until it is in
        // front. One that will not be halted may go ahead, as on Linux.
        16 if matches!(a[1], 0x5402..=0x5404) && behind(state, a[0]) && !refuses(state, crate::signal::SCREEN) => {
            schedule::send_job(state.job, crate::signal::SCREEN);
            return Ok(Again(Wait::Nothing));
        }
        // --- Files -------------------------------------------------------
        0 => return state.get(a[0], a[1], a[2], None),
        17 => return state.get(a[0], a[1], a[2], Some(a[3] as u64)),
        1 => return state.put(a[0], a[1], a[2], None),
        18 => return state.put(a[0], a[1], a[2], Some(a[3] as u64)),
        19 | 20 => {
            let mut total = 0usize;
            for index in 0..a[2].min(1024) {
                let place = a[1].wrapping_add(index.wrapping_mul(16));
                let (from, size) = state.word(place).zip(state.word(place.wrapping_add(8))).ok_or(Problem::Address)?;
                if size == 0 {
                    continue;
                }
                let outcome = if call == 20 { state.put(a[0], from, size, None) } else { state.get(a[0], from, size, None) };
                let done = match outcome {
                    Ok(Done(done)) => done,
                    // What was done so far counts. The rest follows with the next call.
                    _ if total != 0 => break,
                    other => return other,
                };
                total = total.wrapping_add(done);
                if done < size {
                    break;
                }
            }
            total
        }
        2 => open(state, HERE, a[0], a[1])?,
        85 => open(state, HERE, a[0], 0o1101)?,
        257 => open(state, a[0], a[1], a[2])?,
        3 => state.close(a[0]).map(|()| 0)?,
        436 => {
            for handle in a[0]..a[1].saturating_add(1).min(HANDLES) {
                if a[2] & 4 != 0 {
                    state.closing |= 1u64.wrapping_shl(handle as u32);
                } else {
                    let _ = state.close(handle);
                }
            }
            0
        }
        4 | 6 => {
            if let Some(handle) = state.text(a[0], &mut text).and_then(crate::facts::handle) {
                return Ok(Done(describe_open(state, a[1], handle)?));
            }
            let path = name_at(state, HERE, a[0], call == 4)?;
            describe(state, a[1], &path, call == 4)?
        }
        262 if a[3] & 0x1000 == 0 || state.text(a[1], &mut text).is_none_or(|name| !name.is_empty()) => {
            let last = a[3] & 0x100 == 0;
            if let Some(handle) = state.text(a[1], &mut text).and_then(crate::facts::handle) {
                return Ok(Done(describe_open(state, a[2], handle)?));
            }
            let path = name_at(state, a[0], a[1], last)?;
            describe(state, a[2], &path, last)?
        }
        5 | 262 => describe_open(state, if call == 5 { a[1] } else { a[2] }, a[0])?,
        137 | 138 => {
            if call == 137 {
                look(&name_at(state, HERE, a[0], true)?)?;
            } else {
                state.file(a[0])?;
            }
            let space = home::volume().space();
            let (blocks, free) = (space.blocks as usize, space.free as usize);
            give(state, a[1], &[0x4d53_3546, PAGE, blocks, free, free, 1 << 20, 1 << 20, 0, 255, PAGE, 0, 0, 0, 0, 0])?
        }
        7 | 271 => {
            let limit = if call == 7 { milliseconds(a[2]) } else {
                masked(state, a[3])?;
                period(state, a[2], 1)?
            };
            return poll(state, a[0], a[1], limit);
        }
        23 | 270 => {
            let limit = period(state, a[4], if call == 23 { 1000 } else { 1 })?;
            if call == 270 && a[5] != 0 {
                let mask = state.word(a[5]).ok_or(Problem::Address)?;
                masked(state, mask)?;
            }
            return select(state, a, limit);
        }
        213 | 291 => {
            let handle = state.watch()?;
            if call == 291 {
                options(state, handle, a[0])?;
            }
            handle
        }
        232 | 281 => {
            if call == 281 {
                masked(state, a[4])?;
            }
            return changes(state, a);
        }
        233 => watch(state, a)?,
        284 | 290 => {
            if call == 290 && a[1] & 1 != 0 {
                return Err(Problem::Invalid);
            }
            let mut counter = Open::new(handles::COUNTER, true);
            counter.at = a[0] as u32 as u64;
            let handle = state.keep(counter, 0)?;
            if call == 290 {
                options(state, handle, a[1])?;
            }
            handle
        }
        8 => state.seek(a[0], a[1] as isize, a[2])?,
        16 => control(state, a)?,
        21 | 269 | 439 => {
            if let Some(handle) = state.text(a[(call != 21) as usize], &mut text).and_then(crate::facts::handle) {
                return state.file(handle).map(|_| Done(0));
            }
            let path = if call == 21 { name_at(state, HERE, a[0], true)? } else { name_at(state, a[0], a[1], true)? };
            look(&path).map(|_| 0)?
        }
        22 | 293 => {
            let (take, give) = state.connect()?;
            if call == 293 {
                options(state, take, a[1])?;
                options(state, give, a[1])?;
            }
            give_small(state, a[0], take)?;
            give_small(state, a[0].wrapping_add(4), give)?
        }
        32 => state.double(a[0], None, 0)?,
        33 | 292 => {
            let handle = state.double(a[0], Some(a[1]), 0)?;
            if call == 292 && a[2] & CLOSING != 0 {
                state.closing |= 1u64.wrapping_shl(handle as u32);
            }
            handle
        }
        72 => {
            let file = state.file(a[0])?;
            let bit = 1u64.wrapping_shl(a[0] as u32);
            match a[1] {
                0 | 1030 => {
                    let handle = state.double(a[0], None, a[2])?;
                    if a[1] == 1030 {
                        state.closing |= 1u64.wrapping_shl(handle as u32);
                    }
                    handle
                }
                1 => (state.closing & bit != 0) as usize,
                2 => {
                    state.closing = state.closing & !bit | if a[2] & 1 != 0 { bit } else { 0 };
                    0
                }
                3 => {
                    let way = if file.kind == handles::GIVE { 1 } else if file.writable { 2 } else { 0 };
                    way | if file.append { 0o2000 } else { 0 } | if file.hasty { HASTY } else { 0 }
                }
                4 => {
                    (file.append, file.hasty) = (a[2] & 0o2000 != 0, a[2] & HASTY != 0);
                    0
                }
                // Nobody else holds a lock.
                5 => state.write(a[2], &[2, 0]).map(|()| 0).ok_or(Problem::Address)?,
                6..=9 => 0,
                1031 | 1032 => 65536,
                _ => return Err(Problem::Invalid),
            }
        }
        76 | 77 | 285 => {
            let path = if call == 76 { name_at(state, HERE, a[0], true)? } else { state.file(a[0])?.path };
            let size = if call == 285 { (a[2].wrapping_add(a[3]) as u64).max(look(&path)?.size) } else { a[1] as u64 };
            state.resize(&path, size)?;
            0
        }
        132 | 235 | 261 | 280 => {
            let path = match (call, a[1]) {
                (280, 0) => state.file(a[0])?.path,
                (280 | 261, at) => name_at(state, a[0], at, true)?,
                _ => name_at(state, HERE, a[0], true)?,
            };
            let times = if matches!(call, 280 | 261) { a[2] } else { a[1] };
            let mut when = time(0).0;
            if times != 0 {
                // Old calls store plain seconds, the others pairs of numbers.
                let place = times.wrapping_add(if call == 132 { 8 } else { 16 });
                let seconds = state.word(place).ok_or(Problem::Address)?;
                match if call == 280 { state.word(place.wrapping_add(8)).ok_or(Problem::Address)? } else { 0 } {
                    0x3fff_ffff => {}
                    0x3fff_fffe => return Ok(Done(0)),
                    _ => when = seconds as u64,
                }
            }
            look(&path)?;
            home::volume().stamp(inside(&path)?, when)?;
            0
        }
        79 => {
            let folder = state.folder;
            let name = folder.as_bytes();
            if a[1] <= name.len() {
                return Err(Problem::Range);
            }
            state.write(a[0], name).and_then(|()| state.write(a[0].wrapping_add(name.len()), &[0])).ok_or(Problem::Address)?;
            name.len().wrapping_add(1)
        }
        80 | 81 => {
            let path = if call == 80 { name_at(state, HERE, a[0], true)? } else { state.file(a[0])?.path };
            if !look(&path)?.folder {
                return Err(Problem::NotFolder);
            }
            state.folder = path;
            0
        }
        82 | 264 | 316 => {
            let (from, to) = if call == 82 { ((HERE, a[0]), (HERE, a[1])) } else { ((a[0], a[1]), (a[2], a[3])) };
            let (from, to) = (name_at(state, from.0, from.1, false)?, name_at(state, to.0, to.1, false)?);
            look(&from)?;
            if from != to {
                handles::hide(&to)?;
                home::volume().relocate(inside(&from)?, inside(&to)?, b"", true)?;
                handles::renamed(&from, &to);
            }
            0
        }
        83 | 258 => {
            let path = if call == 83 { name_at(state, HERE, a[0], false)? } else { name_at(state, a[0], a[1], false)? };
            if look(&path).is_ok() {
                return Err(Problem::Exists);
            }
            home::volume().make_folder(inside(&path)?)?;
            0
        }
        84 | 87 | 263 => {
            let path = name_at(state, if call == 263 { a[0] } else { HERE }, a[(call == 263) as usize], false)?;
            let folder = call == 84 || call == 263 && a[2] & 0x200 != 0;
            if look(&path)?.folder != folder {
                return Err(if folder { Problem::NotFolder } else { Problem::IsFolder });
            }
            if folder || !handles::hide(&path)? {
                home::volume().remove(inside(&path)?, false)?;
            }
            0
        }
        88 | 266 => {
            let (folder, name) = if call == 88 { (HERE, a[1]) } else { (a[1], a[2]) };
            let path = name_at(state, folder, name, false)?;
            if look(&path).is_ok() {
                return Err(Problem::Exists);
            }
            let target = state.text(a[0], &mut text).filter(|target| !target.is_empty() && target.len() < 500).ok_or(Problem::LongName)?;
            let mut data = [0u8; 512];
            data.iter_mut().zip(handles::LINK.iter().chain(target)).for_each(|(slot, byte)| *slot = *byte);
            let data = data.get(..handles::LINK.len().wrapping_add(target.len())).unwrap_or_default();
            home::volume().write(inside(&path)?, data, true)?;
            0
        }
        89 | 267 => {
            let (folder, name, to, room) = if call == 89 { (HERE, a[0], a[1], a[2]) } else { (a[0], a[1], a[2], a[3]) };
            let path = name_at(state, folder, name, false)?;
            // The link to the file that a program runs, or a link that someone made.
            let program = crate::facts::runs(&path);
            let target = match &program {
                Some(program) => program.as_bytes(),
                None => handles::target(&look(&path)?, &mut text).ok_or(Problem::Invalid)?,
            };
            let size = target.len().min(room);
            state.write(to, target.get(..size).unwrap_or_default()).ok_or(Problem::Address)?;
            size
        }
        217 => list(state, a)?,

        // --- Memory ------------------------------------------------------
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
        25 => {
            let (start, end) = pages(a[0], a[1])?;
            let size = a[2].checked_add(PAGE - 1).ok_or(Problem::Invalid)? & !(PAGE - 1);
            let old = end.wrapping_sub(start);
            let rights = state.rights(start).ok_or(Problem::Address)?;
            if size == 0 {
                return Err(Problem::Invalid);
            } else if size < old {
                state.remove(start.wrapping_add(size), end).ok_or(Problem::Memory)?;
                start
            } else if size == old || state.add(end, start.wrapping_add(size), rights).is_some() {
                start
            } else if a[3] & 1 != 0 {
                let to = state.place(size, PAGE);
                state.add(to, to.wrapping_add(size), rights).ok_or(Problem::Memory)?;
                state.shift(start, end, to).ok_or(Problem::Memory)?;
                state.remove(start, end).ok_or(Problem::Memory)?;
                to
            } else {
                return Err(Problem::Memory);
            }
        }
        28 => {
            if a[2] == 4 {
                let (start, end) = pages(a[0], a[1])?;
                state.clear(start, end);
            }
            0
        }

        // --- Programs, threads and signals -------------------------------
        39 => state.group,
        110 => state.parent,
        186 => state.id,
        218 => {
            state.clear = a[0];
            state.id
        }
        // Jobs and sessions. A program sets the job of itself or of a child,
        // and may begin a session of its own if it does not lead a job.
        111 => state.job,
        121 | 124 => {
            let (job, session) = if a[0] == 0 { (state.job, state.session) } else { schedule::membership(a[0]).ok_or(Problem::NoProgram)? };
            if call == 121 { job } else { session }
        }
        109 => {
            let target = if a[0] == 0 { state.group } else { a[0] };
            if (a[1] as i32) < 0 {
                return Err(Problem::Invalid);
            }
            let job = if a[1] == 0 { target } else { a[1] };
            schedule::regroup(state.group, target, job).then_some(0).ok_or(Problem::NoProgram)?
        }
        112 => {
            if state.job == state.group {
                return Err(Problem::NotAllowed);
            }
            (state.job, state.session) = (state.group, state.group);
            state.group
        }
        56..=58 => return start(state, if call == 56 { a } else { [17, 0, 0, 0, 0, 0] }),
        59 => return replace(state, a),
        60 => return Ok(Exit(a[0] & 255)),
        231 => return Ok(End(a[0] & 255)),
        61 => {
            // One child, any child, or any child of a job: its own job for
            // zero, another one for a number below zero. Option 1 does not
            // wait, 2 also hears of children that halted, 8 of those that go on.
            let (child, job) = match a[0] as i32 {
                -1 => (0, 0),
                0 => (0, state.job),
                number if number > 0 => (number as usize, 0),
                number => (0, number.unsigned_abs() as usize),
            };
            if let Some((id, status)) = schedule::reap(state.group, child, job, a[2]) {
                if a[1] != 0 {
                    give_small(state, a[1], status)?;
                }
                if a[3] != 0 {
                    state.write(a[3], &[0; 144]).ok_or(Problem::Address)?;
                }
                id
            } else if !schedule::family(state.group, child, job) {
                return Err(Problem::NoChild);
            } else if a[2] & 1 != 0 {
                0
            } else {
                return Ok(Again(Wait::Child(child, job, a[2] as u8 & 10)));
            }
        }
        62 | 200 | 234 => {
            let (target, number) = if call == 234 { (a[1], a[2]) } else { (a[0], a[1]) };
            if number > 64 {
                return Err(Problem::Invalid);
            }
            // To a program, a thread, all programs, or with zero and numbers
            // below minus one to the programs of a job.
            let found = match target as i32 {
                0 if call == 62 => schedule::send_job(state.job, number),
                job if job < -1 && call == 62 => schedule::send_job(job.unsigned_abs() as usize, number),
                target => schedule::send(target as isize, number, call != 62),
            };
            found.then_some(0).ok_or(Problem::NoProgram)?
        }
        13 => {
            let place = a[0].wrapping_sub(1);
            let old = *state.handlers.get(place).ok_or(Problem::Invalid)?;
            if a[1] != 0 {
                let mut words = [0usize; 4];
                for (index, word) in (0..4usize).zip(&mut words) {
                    *word = state.word(a[1].wrapping_add(index.wrapping_mul(8))).ok_or(Problem::Address)?;
                }
                if matches!(a[0], 9 | 19) {
                    return Err(Problem::Invalid);
                }
                let [address, flags, back, mask] = words;
                *state.handlers.get_mut(place).ok_or(Problem::Invalid)? = Handler { address, flags, back, mask: mask as u64 };
            }
            if a[2] != 0 {
                give(state, a[2], &[old.address, old.flags, old.back, old.mask as usize])?;
            }
            0
        }
        14 => {
            let old = state.mask;
            if a[1] != 0 {
                let new = state.word(a[1]).ok_or(Problem::Address)? as u64;
                state.mask = match a[0] {
                    0 => old | new,
                    1 => old & !new,
                    2 => new,
                    _ => return Err(Problem::Invalid),
                };
            }
            if a[2] != 0 {
                give(state, a[2], &[old as usize])?;
            }
            0
        }
        15 => return Ok(Back),
        127 => {
            let waiting = (state.pending | state.signals) & state.mask;
            give(state, a[0], &[waiting as usize])?
        }
        34 => return Ok(Again(Wait::Time)),
        130 => {
            masked(state, a[0])?;
            return Ok(Again(Wait::Time));
        }
        131 => {
            let (base, size) = state.spare;
            if a[0] != 0 {
                let words = [state.word(a[0]), state.word(a[0].wrapping_add(8)), state.word(a[0].wrapping_add(16))];
                let [Some(start), Some(flags), Some(room)] = words else { return Err(Problem::Address) };
                state.spare = if flags & 2 != 0 { (0, 0) } else { (start, room) };
            }
            if a[1] != 0 {
                give(state, a[1], &[base, if size == 0 { 2 } else { 0 }, size])?;
            }
            0
        }
        128 => {
            // Sleep until one of these signals waits, and take it without a handler.
            let wanted = state.word(a[0]).ok_or(Problem::Address)? as u64 & !(1 << 8 | 1 << 18);
            let waiting = (state.pending | state.signals) & wanted;
            if waiting == 0 {
                if period(state, a[2], 1)?.is_some_and(|ticks| late(state, ticks)) {
                    state.awaited = 0;
                    return Err(Problem::Again);
                }
                state.awaited = wanted;
                return Ok(Again(Wait::Time));
            }
            let bit = waiting & waiting.wrapping_neg();
            let number = bit.trailing_zeros().wrapping_add(1) as usize;
            if state.pending & bit != 0 {
                state.pending &= !bit;
            } else {
                state.signals &= !bit;
            }
            let timed = state.timed & bit != 0;
            state.timed &= !bit;
            state.awaited = 0;
            if a[1] != 0 {
                // Which signal and why. A clock adds its number and what the program gave it.
                let mut facts = [0usize; 16];
                if let Some(first) = facts.first_mut() {
                    *first = number;
                }
                let clock = (0..TIMERS).find(|&index| state.timers.get(index).is_some_and(|timer| timer.used && usize::from(timer.signal) == number));
                if let (true, Some(index), Some([_, why, which, value, ..])) = (timed, clock, facts.first_chunk_mut::<4>()) {
                    (*why, *which, *value) = (signal::TIMED, index, state.timers.get(index).map_or(0, |timer| timer.value));
                }
                give(state, a[1], &facts)?;
            }
            number
        }
        // --- Clocks that send signals ----------------------------------------
        37 => {
            // Seconds until the alarm. Zero puts it to rest. Returns what was left.
            let now = crate::task::ticks();
            let timer = state.timers.first_mut().ok_or(Problem::Invalid)?;
            // Whole seconds, the nearest number, and never zero while the alarm is set.
            let before = if timer.due == 0 { 0 } else { (timer.due.saturating_sub(now).saturating_mul(TICK).saturating_add(SECOND / 2) / SECOND).max(1) };
            let due = if a[0] == 0 { 0 } else { now.saturating_add((a[0] as u32 as u64).saturating_mul(SECOND).div_ceil(TICK)) };
            *timer = Timer { used: true, signal: signal::ALARM as u8, due, ..NO_TIMER };
            before as usize
        }
        36 | 38 => {
            // The clock of real time. Those that count the work of the program do not exist.
            if a[0] != 0 {
                return Err(Problem::Invalid);
            }
            let timer = state.timers.first().copied().unwrap_or(NO_TIMER);
            let old = if call == 36 { a[1] } else { a[2] };
            if old != 0 {
                left(state, timer, old, 1000)?;
            }
            if call == 38 && a[1] != 0 {
                if let Some(timer) = state.timers.first_mut() {
                    *timer = Timer { used: true, signal: signal::ALARM as u8, ..NO_TIMER };
                }
                set(state, 0, a[1], 1000, false)?;
            }
            0
        }
        222 => {
            let place = (1..TIMERS).find(|&index| state.timers.get(index).is_some_and(|timer| !timer.used)).ok_or(Problem::Again)?;
            let mut timer = Timer { used: true, signal: signal::ALARM as u8, value: place, clock: a[0], ..NO_TIMER };
            if a[1] != 0 {
                // What to give with the signal, then the signal and how to tell.
                let (value, kinds) = state.word(a[1]).zip(state.word(a[1].wrapping_add(8))).ok_or(Problem::Address)?;
                let number = kinds as u32 as usize;
                timer.value = value;
                match kinds >> 32 {
                    0 => {}
                    1 => timer.silent = true,
                    4 => timer.thread = small(state, a[1].wrapping_add(16))? as usize,
                    _ => return Err(Problem::Invalid),
                }
                if !timer.silent {
                    if !(1..=64).contains(&number) {
                        return Err(Problem::Invalid);
                    }
                    timer.signal = number as u8;
                }
            }
            give_small(state, a[2], place)?;
            if let Some(slot) = state.timers.get_mut(place) {
                *slot = timer;
            }
            0
        }
        223..=226 => {
            let timer = state.timers.get(a[0]).copied().filter(|timer| timer.used && a[0] != 0).ok_or(Problem::Invalid)?;
            match call {
                223 => {
                    if a[3] != 0 {
                        left(state, timer, a[3], 1)?;
                    }
                    set(state, a[0], a[2], 1, a[1] & 1 != 0)?;
                }
                224 => left(state, timer, a[1], 1)?,
                226 => {
                    if let Some(slot) = state.timers.get_mut(a[0]) {
                        *slot = NO_TIMER;
                    }
                }
                // Signals that came too late to count are not counted.
                _ => {}
            }
            0
        }
        202 => return lock(state, a),
        24 => {
            schedule::YIELD = true;
            0
        }
        158 => {
            if matches!(a[0], 0x1001 | 0x1002) && a[1] >= crate::foreign::END {
                return Err(Problem::Invalid);
            }
            match a[0] {
                0x1002 => state.bases.0 = a[1],
                0x1001 => state.bases.1 = a[1],
                0x1003 | 0x1004 => {
                    let base = if a[0] == 0x1003 { state.bases.0 } else { state.bases.1 };
                    give(state, a[1], &[base])?;
                }
                _ => return Err(Problem::Invalid),
            }
            0
        }
        204 => {
            give(state, a[2], &[1])?;
            8
        }

        // --- Time and the machine ----------------------------------------
        35 | 230 => {
            let (clock, from) = if call == 35 { (1, a[0]) } else { (a[0], a[2]) };
            let ticks = if call == 230 && a[1] & 1 != 0 { until(state, from, clock)? } else { period(state, from, 1)?.ok_or(Problem::Address)? };
            return Ok(sleep(state, ticks));
        }
        96 | 201 => {
            let (seconds, rest) = time(0);
            let seconds = seconds as usize;
            if call == 96 {
                if a[0] != 0 {
                    give(state, a[0], &[seconds, rest as usize / 1000])?;
                }
                0
            } else {
                if a[0] != 0 {
                    give(state, a[0], &[seconds])?;
                }
                seconds
            }
        }
        228 | 229 => {
            let (seconds, rest) = if call == 228 { time(a[0]) } else { (0, TICK) };
            if a[1] == 0 {
                return Ok(Done(0));
            }
            give(state, a[1], &[seconds as usize, rest as usize])?
        }
        100 => {
            if a[0] != 0 {
                give(state, a[0], &[0; 4])?;
            }
            crate::task::ticks().wrapping_mul(TICK / 10_000_000) as usize
        }
        98 => state.write(a[1], &[0; 144]).map(|()| 0).ok_or(Problem::Address)?,
        99 => {
            let (total, free) = (crate::frames::total().wrapping_mul(PAGE), crate::frames::free().wrapping_mul(PAGE));
            give(state, a[0], &[time(1).0 as usize, 0, 0, 0, total, free, 0, 0, 0, 0, 1, 0, 0, 1])?
        }
        97 | 302 => {
            let (kind, to) = if call == 97 { (a[0], a[1]) } else { (a[1], a[3]) };
            if to != 0 {
                let most = match kind {
                    3 => 8 << 20,
                    6 => schedule::TASKS,
                    7 => HANDLES,
                    _ => usize::MAX,
                };
                give(state, to, &[most, most])?;
            }
            0
        }
        63 => {
            for (index, word) in (0..6usize).zip([&b"Linux"[..], b"ms5linux", b"6.1.0", b"ms5linux compatible", b"x86_64", b"(none)"]) {
                let place = a[0].wrapping_add(index.wrapping_mul(65));
                state.write(place, &[0; 65]).and_then(|()| state.write(place, word)).ok_or(Problem::Address)?;
            }
            0
        }
        318 => {
            let filled = state.fill(a[0], a[1], WRITE, |_, part| {
                for piece in part.chunks_mut(8) {
                    let random = chance()?.to_le_bytes();
                    piece.iter_mut().zip(random).for_each(|(slot, byte)| *slot = byte);
                }
                Some(())
            });
            filled.map(|()| a[1]).ok_or(Problem::Broken)?
        }
        118 | 120 => {
            for place in a.into_iter().take(3) {
                give_small(state, place, 0)?;
            }
            0
        }
        95 => 0o22,
        140 => 20,
        // Everybody is the one user. The calls for files return who it was before.
        102 | 104 | 107 | 108 | 122 | 123 => 0,
        // A program that asks for it finds everything on the disk.
        26 | 74 | 75 | 162 | 277 | 306 => {
            if !home::settle() {
                return Err(Problem::Broken);
            }
            0
        }
        // There are no owners or modes, and hints about scheduling are ignored.
        73 | 90..=94 | 105 | 106 | 113..=117 | 119 | 135 | 141 | 149 | 150 | 157 | 203 | 221 | 260 | 268 | 273 | 309 => 0,
        // A file has one name.
        86 | 133 | 161 | 165 | 166 | 265 => return Err(Problem::NotAllowed),
        // There is no network.
        41 | 53 => return Err(Problem::NoNetwork),
        // Newer ways to do something. Programs go on with the older ones.
        40 | 144 | 145 | 247 | 251 | 283 | 324 | 326 | 332 | 334 | 424..=428 | 434 | 435 | 437 | 441 | 451..=453 => return Err(Problem::NoCall),
        _ => {
            if state.missing == 0 {
                state.missing = call;
            }
            return Err(Problem::NoCall);
        }
    }))
}

const HERE: usize = 100usize.wrapping_neg();
/// Flags of new handles: end with the program, and never wait.
const CLOSING: usize = 0o2_000_000;
const HASTY: usize = 0o4000;

unsafe fn options(state: &mut State, handle: usize, flags: usize) -> Result<(), Problem> {
    if flags & CLOSING != 0 {
        state.closing |= 1u64.wrapping_shl(handle as u32);
    }
    state.file(handle)?.hasty = flags & HASTY != 0;
    Ok(())
}

/// The folder that relative names start from.
unsafe fn folder_at(state: &mut State, folder: usize) -> Result<Path, Problem> {
    if folder as u32 == HERE as u32 { Ok(state.folder) } else { Ok(state.file(folder)?.path) }
}

/// A name that may be relative to an open folder.
unsafe fn name_at(state: &mut State, folder: usize, at: usize, last: bool) -> Result<Path, Problem> {
    let mut text = [0u8; 512];
    let name = state.text(at, &mut text).ok_or(Problem::Address)?;
    let folder = if name.starts_with(b"/") { Path::TOP } else { folder_at(state, folder)? };
    state.locate(&folder, name, last)
}

unsafe fn open(state: &mut State, folder: usize, at: usize, flags: usize) -> Result<usize, Problem> {
    let wish = Wish {
        write: flags & 3 != 0, create: flags & 0o100 != 0, fresh: flags & 0o200 != 0, empty: flags & 0o1000 != 0, append: flags & 0o2000 != 0,
    };
    let mut text = [0u8; 512];
    let name = state.text(at, &mut text).ok_or(Problem::Address)?;
    let folder = if name.starts_with(b"/") { Path::TOP } else { folder_at(state, folder)? };
    let handle = state.open(&folder, name, wish)?;
    options(state, handle, flags)?;
    if flags & 0o200000 != 0 && state.file(handle)?.kind != handles::FOLDER {
        state.close(handle)?;
        return Err(Problem::NotFolder);
    }
    Ok(handle)
}

/// A number that stays the same as long as a file has its name.
fn identity(folder: &[u8], name: &[u8]) -> usize {
    let bytes = folder.iter().chain(if name.is_empty() { &b""[..] } else { b"/" }).chain(name);
    bytes.fold(0xcbf2_9ce4_8422_2325usize, |hash, byte| (hash ^ usize::from(*byte)).wrapping_mul(0x100_0000_01b3)) | 1
}

unsafe fn describe(state: &mut State, to: usize, path: &Path, followed: bool) -> Result<usize, Problem> {
    let node = look(path)?;
    let mut text = [0u8; 512];
    let link = if followed || !path.in_home() { None } else { handles::target(&node, &mut text) };
    let (mode, size) = match link {
        Some(target) => (0o120777, target.len()),
        None if node.folder => (0o40755, node.size as usize),
        None if path.below(b"/dev").is_some() => (0o20666, 0),
        None => (0o100755, node.size as usize),
    };
    facts(state, to, mode, size, identity(path.as_bytes(), b""), node.modified as usize)
}

unsafe fn describe_open(state: &mut State, to: usize, handle: usize) -> Result<usize, Problem> {
    let file = *state.file(handle)?;
    match file.kind {
        handles::FILE | handles::FOLDER | handles::FACT => describe(state, to, &file.path, true),
        handles::KEYS | handles::SCREEN => facts(state, to, 0o20620, 0, 1, 0),
        handles::NOTHING | handles::ZEROS | handles::CHANCE => facts(state, to, 0o20666, 0, 2, 0),
        // Every pipe is a file of its own, and its two ends are the same file. If all
        // pipes looked alike, diff would compare a file with itself and say nothing.
        handles::TAKE | handles::GIVE => facts(state, to, 0o10600, 0, 0x1000 | usize::from(file.pipe), 0),
        _ => facts(state, to, 0o10600, 0, 0x2000 | usize::from(file.kind) << 8 | usize::from(file.pipe), 0),
    }
}

unsafe fn facts(state: &mut State, to: usize, mode: usize, size: usize, id: usize, time: usize) -> Result<usize, Problem> {
    // Device, number, links, mode, owner, device kind, size, block size, blocks and three times.
    give(state, to, &[1, id, 1, mode, 0, 0, size, PAGE, size.div_ceil(512), time, 0, time, 0, time, 0, 0, 0, 0])
}

/// Settings of a terminal, and a few things about any handle.
unsafe fn control(state: &mut State, a: [usize; 6]) -> Result<usize, Problem> {
    let file = state.file(a[0])?;
    let (screen, bit) = (matches!(file.kind, handles::KEYS | handles::SCREEN), 1u64.wrapping_shl(a[0] as u32));
    let terminal = &mut *addr_of_mut!(handles::TERMINAL);
    match a[1] {
        0x5401 if screen => state.write(a[2], &terminal.mode).ok_or(Problem::Address)?,
        0x5402..=0x5404 if screen => state.read(a[2], &mut terminal.mode).ok_or(Problem::Address)?,
        0x5413 if screen => {
            // Rows and columns of letters, then the points that they cover.
            let [columns, rows, width, height] = crate::console::extent();
            give(state, a[2], &[rows | columns << 16 | width << 32 | height << 48])?;
        }
        // Which job has the keyboard, to give it to another one, and the session.
        0x540f if screen => {
            give_small(state, a[2], terminal.front)?;
        }
        0x5410 if screen => {
            let job = small(state, a[2])? as usize;
            if job == 0 || job > i32::MAX as usize {
                return Err(Problem::Invalid);
            }
            terminal.front = job;
        }
        0x5429 if screen => {
            give_small(state, a[2], state.session)?;
        }
        0x541b => {
            let ready = state.ready(a[0])? & 1;
            give_small(state, a[2], ready)?;
        }
        0x5421 => {
            file.hasty = small(state, a[2])? != 0;
        }
        0x5450 => state.closing &= !bit,
        0x5451 => state.closing |= bit,
        _ => return Err(Problem::NoTerminal),
    }
    Ok(0)
}

// --- Memory ----------------------------------------------------------------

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
    let wish = rights(wish);
    if size == 0 || wish & (WRITE | EXECUTE) == WRITE | EXECUTE || !anonymous && flags & 1 != 0 && wish & WRITE != 0 {
        return Err(Problem::Invalid);
    }
    let node = if anonymous { None } else { Some(look(&state.file(handle)?.path)?) };
    let mut start = at;
    if fixed {
        let (start, end) = pages(at, size)?;
        if flags & 0x10 != 0 {
            state.remove(start, end).ok_or(Problem::Memory)?;
        }
        state.add(start, end, wish).ok_or(Problem::Exists)?;
    } else {
        // The wish of the program counts if the place is free.
        let wanted = pages(at, size).ok().and_then(|(start, end)| state.add(start, end, wish));
        if wanted.is_none() {
            start = state.place(size, PAGE);
            let (start, end) = pages(start, size)?;
            state.add(start, end, wish).ok_or(Problem::Memory)?;
        }
    }
    if let Some(node) = node {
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

// --- Waiting ---------------------------------------------------------------

fn milliseconds(limit: usize) -> Option<u64> {
    let limit = limit as i32;
    (limit >= 0).then(|| (limit as u64).wrapping_mul(1_000_000).div_ceil(TICK))
}

/// Ticks in a pair of seconds and a rest in some unit. None without an address.
unsafe fn period(state: &mut State, at: usize, unit: u64) -> Result<Option<u64>, Problem> {
    if at == 0 {
        return Ok(None);
    }
    let (seconds, rest) = state.word(at).zip(state.word(at.wrapping_add(8))).ok_or(Problem::Address)?;
    if (seconds as isize) < 0 || rest as u64 >= SECOND {
        return Err(Problem::Invalid);
    }
    Ok(Some((seconds as u64).saturating_mul(SECOND).saturating_add((rest as u64).saturating_mul(unit)).div_ceil(TICK)))
}

/// Ticks from now until a time of a clock.
unsafe fn until(state: &mut State, at: usize, clock: usize) -> Result<u64, Problem> {
    let (now, then) = (time(clock), period(state, at, 1)?.ok_or(Problem::Address)?);
    Ok(then.saturating_sub(now.0.saturating_mul(SECOND).saturating_add(now.1) / TICK))
}

/// Write what is left of a clock: the time between its signals and the time
/// to the next one, each as seconds and a rest in some unit.
unsafe fn left(state: &mut State, timer: Timer, to: usize, unit: u64) -> Result<(), Problem> {
    let now = crate::task::ticks();
    let span = |ticks: u64| {
        let whole = ticks.saturating_mul(TICK);
        [(whole / SECOND) as usize, (whole % SECOND / unit.max(1)) as usize]
    };
    let ([a, b], [c, d]) = (span(timer.every), span(if timer.due == 0 { 0 } else { timer.due.saturating_sub(now).max(1) }));
    give(state, to, &[a, b, c, d]).map(|_| ())
}

/// Set a clock from the same two times. Zero as the second one puts it to
/// rest. That one may also be a moment on the clock that the program named.
unsafe fn set(state: &mut State, index: usize, from: usize, unit: u64, moment: bool) -> Result<(), Problem> {
    let first = from.wrapping_add(16);
    let every = period(state, from, unit)?.ok_or(Problem::Address)?;
    let resting = state.word(first).zip(state.word(first.wrapping_add(8))).ok_or(Problem::Address)? == (0, 0);
    let clock = state.timers.get(index).map_or(0, |timer| timer.clock);
    let wait = if moment { until(state, first, clock)? } else { period(state, first, unit)?.ok_or(Problem::Address)? };
    let now = crate::task::ticks();
    let timer = state.timers.get_mut(index).ok_or(Problem::Invalid)?;
    (timer.every, timer.due) = (every, if resting { 0 } else { now.saturating_add(wait).max(1) });
    Ok(())
}

/// Start the clock of a call, or tell whether its time is over.
unsafe fn late(state: &mut Program, ticks: u64) -> bool {
    let now = crate::task::ticks();
    if state.wake == 0 {
        state.wake = now.saturating_add(ticks).max(1);
    }
    now >= state.wake
}

/// Wait this many ticks. The program repeats the call until they are over.
pub unsafe fn sleep(state: &mut Program, ticks: u64) -> Outcome {
    if late(state, ticks) { Done(0) } else { Again(Wait::Time) }
}

/// Let other signals in until the call is over.
unsafe fn masked(state: &mut Program, at: usize) -> Result<(), Problem> {
    if at != 0 && state.before.is_none() {
        let mask = state.word(at).ok_or(Problem::Address)? as u64;
        state.before = Some(state.mask);
        state.mask = mask;
    }
    Ok(())
}

/// Sleep until something changes or the time is over.
unsafe fn doze(state: &mut Program, keys: bool, limit: Option<u64>) -> Outcome {
    if limit.is_some_and(|ticks| late(state, ticks)) { Done(0) } else { Again(Wait::Change(CHANGES, keys)) }
}

unsafe fn poll(state: &mut Program, list: usize, count: usize, limit: Option<u64>) -> Result<Outcome, Problem> {
    let (mut ready, mut keys) = (0usize, false);
    for index in 0..count.min(HANDLES) {
        let place = list.wrapping_add(index.wrapping_mul(8));
        let mut entry = [0u8; 8];
        state.read(place, &mut entry).ok_or(Problem::Address)?;
        let (handle, wanted) = (number(&entry, 0, 4), number(&entry, 4, 2));
        let found = match state.ready(handle) {
            _ if handle as i32 <= -1 => 0,
            Ok(bits) => bits & (wanted | 24),
            Err(_) => 32,
        };
        keys |= state.file(handle).is_ok_and(|file| matches!(file.kind, handles::KEYS | handles::SCREEN));
        state.write(place.wrapping_add(6), &(found as u16).to_le_bytes()).ok_or(Problem::Address)?;
        ready = ready.wrapping_add((found != 0) as usize);
    }
    Ok(if ready != 0 { Done(ready) } else { doze(state, keys, limit) })
}

/// The older call for the same, with one bit per handle in three sets.
unsafe fn select(state: &mut Program, a: [usize; 6], limit: Option<u64>) -> Result<Outcome, Problem> {
    let (mut total, mut keys, mut found) = (0usize, false, [0usize; 3]);
    let places = [a[1], a[2], a[3]];
    for ((place, found), kinds) in places.into_iter().zip(&mut found).zip([17, 4, 0]) {
        let wanted = if place == 0 { 0 } else { state.word(place).ok_or(Problem::Address)? };
        for handle in (0..a[0].min(HANDLES)).filter(|&handle| wanted.wrapping_shr(handle as u32) & 1 != 0) {
            keys |= matches!(state.file(handle)?.kind, handles::KEYS | handles::SCREEN);
            if state.ready(handle)? & kinds != 0 {
                *found |= 1usize.wrapping_shl(handle as u32);
                total = total.wrapping_add(1);
            }
        }
    }
    let outcome = if total != 0 { Done(total) } else { doze(state, keys, limit) };
    if matches!(outcome, Done(_)) {
        for (place, found) in places.into_iter().zip(found).filter(|(place, _)| *place != 0) {
            give(state, place, &[found])?;
        }
    }
    Ok(outcome)
}

const EDGE: usize = 1 << 31;
const ONCE: usize = 1 << 30;

/// Add, remove or change what a list of handles waits for.
unsafe fn watch(state: &mut State, a: [usize; 6]) -> Result<usize, Problem> {
    let file = *state.file(a[0])?;
    let kind = state.file(a[2])?.kind;
    if file.kind != handles::LIST {
        return Err(Problem::Invalid);
    }
    // Files on the disk are always ready, so nobody waits for them.
    if matches!(kind, handles::FILE | handles::FOLDER | handles::FACT) {
        return Err(Problem::NotAllowed);
    }
    let list = handles::list(file.pipe);
    let known = list.iter().position(|item| item.is_some_and(|item| item.handle == a[2]));
    let item = if a[1] == 2 { None } else {
        let (events, data) = (small(state, a[3])? as usize, state.word(a[3].wrapping_add(4)).ok_or(Problem::Address)?);
        Some(Item { handle: a[2], events, data, told: CHANGES.wrapping_sub(1) })
    };
    let place = match (a[1], known) {
        (1, None) => list.iter().position(Option::is_none).ok_or(Problem::Full)?,
        (1, Some(_)) => return Err(Problem::Exists),
        (2 | 3, Some(place)) => place,
        (2 | 3, None) => return Err(Problem::Absent),
        _ => return Err(Problem::Invalid),
    };
    *list.get_mut(place).ok_or(Problem::Full)? = item;
    Ok(0)
}

/// Report what is ready in such a list.
unsafe fn changes(state: &mut Program, a: [usize; 6]) -> Result<Outcome, Problem> {
    let file = *state.file(a[0])?;
    if file.kind != handles::LIST || a[2] == 0 {
        return Err(Problem::Invalid);
    }
    let (mut count, mut keys) = (0usize, false);
    for slot in handles::list(file.pipe) {
        let Some(item) = slot else { continue };
        let Ok(bits) = state.ready(item.handle) else {
            *slot = None;
            continue;
        };
        keys |= state.file(item.handle).is_ok_and(|file| matches!(file.kind, handles::KEYS | handles::SCREEN));
        let found = if item.events == 0 { 0 } else { bits & (item.events | 24) };
        if found == 0 || count >= a[2] || item.events & EDGE != 0 && item.told == CHANGES {
            continue;
        }
        let place = a[1].wrapping_add(count.wrapping_mul(12));
        give_small(state, place, found)?;
        give(state, place.wrapping_add(4), &[item.data])?;
        item.told = CHANGES;
        if item.events & ONCE != 0 {
            item.events = 0;
        }
        count = count.wrapping_add(1);
    }
    Ok(if count != 0 { Done(count) } else { doze(state, keys, milliseconds(a[3])) })
}

/// Threads wait at an address until another one wakes them.
unsafe fn lock(state: &mut Program, a: [usize; 6]) -> Result<Outcome, Problem> {
    let (address, group) = (a[0], state.group);
    Ok(match a[1] & 127 {
        kind @ (0 | 9) => {
            if state.woken {
                return Ok(Done(0));
            }
            if !state.repeating && small(state, address)? != a[2] as u32 {
                return Err(Problem::Again);
            }
            if a[3] != 0 {
                // One kind names a period, the other a time.
                let ticks = if kind == 0 { period(state, a[3], 1)?.unwrap_or(0) } else { until(state, a[3], if a[1] & 256 != 0 { 0 } else { 1 })? };
                if late(state, ticks) {
                    return Err(Problem::Late);
                }
            }
            Again(Wait::Word(address))
        }
        1 | 10 => Done(schedule::wake(group, address, None, a[2])),
        kind @ (3 | 4) => {
            if kind == 4 && small(state, address)? != a[5] as u32 {
                return Err(Problem::Again);
            }
            let woken = schedule::wake(group, address, None, a[2]);
            Done(woken.wrapping_add(schedule::wake(group, address, Some(a[4]), a[3])))
        }
        _ => return Err(Problem::NoCall),
    })
}

// --- Other programs --------------------------------------------------------

/// A thread that shares everything, or a copy of the whole program.
unsafe fn start(state: &mut Program, a: [usize; 6]) -> Result<Outcome, Problem> {
    const MEMORY: usize = 0x100;
    const THREAD: usize = 0x10000;
    let [flags, stack, parent, child, data, _] = a;
    let mut new = match flags & (MEMORY | THREAD) {
        THREAD => return Err(Problem::Invalid),
        0 => state.copy().ok_or(Problem::Memory)?,
        // A parent that sleeps until its child has started another program does
        // not notice that the child has a copy.
        MEMORY if flags & 0x4000 != 0 => state.copy().ok_or(Problem::Memory)?,
        MEMORY => return Err(Problem::Invalid),
        _ => state.thread(),
    };
    new.stack = stack;
    let id = new.id;
    if flags & 0x8_0000 != 0 {
        if data >= crate::foreign::END {
            return Err(Problem::NotAllowed);
        }
        new.bases.0 = data;
    }
    if flags & 0x10_0000 != 0 {
        give_small(state, parent, id)?;
    }
    if flags & 0x100_0000 != 0 {
        give_small(&mut new, child, id)?;
    }
    if flags & 0x20_0000 != 0 {
        new.clear = child;
    }
    Ok(New(new))
}

/// Put another program into the place of this one.
unsafe fn replace(state: &mut Program, a: [usize; 6]) -> Result<Outcome, Problem> {
    let path = name_at(state, HERE, a[0], true)?;
    if look(&path)?.folder {
        return Err(Problem::Denied);
    }
    let mut run = Run::take(loader::TEXTS).ok_or(Problem::Memory)?;
    let (mut used, mut middle) = (0usize, 0usize);
    for list in [a[1], a[2]] {
        middle = used;
        for index in 0..loader::TEXTS / 8 {
            let at = if list == 0 { 0 } else { state.word(list.wrapping_add(index.wrapping_mul(8))).ok_or(Problem::Address)? };
            if at == 0 {
                break;
            }
            let room = run.bytes().get_mut(used..).ok_or(Problem::TooLong)?;
            used = used.wrapping_add(state.copy_text(at, room).ok_or(Problem::TooLong)?);
        }
    }
    let (arguments, settings) = run.view().get(..used).unwrap_or_default().split_at_checked(middle).unwrap_or_default();
    let folder = state.folder;
    let mut new = loader::load(&path, &folder, arguments, settings).map_err(loader::problem)?;
    (new.group, new.id, new.parent, new.mask) = (state.group, state.group, state.parent, state.mask);
    (new.signals, new.pending) = (state.signals, state.pending);
    (new.job, new.session, new.aside) = (state.job, state.session, state.aside);
    for (new, old) in new.handlers.iter_mut().zip(&state.handlers) {
        // Signals that were ignored stay ignored.
        new.address = (old.address == 1) as usize;
    }
    state.hand_over(&mut new);
    Ok(Replace(new))
}

/// Entries of an open folder from its position on.
unsafe fn list(state: &mut State, a: [usize; 6]) -> Result<usize, Problem> {
    let file = *state.file(a[0])?;
    if file.kind != handles::FOLDER {
        return Err(Problem::NotFolder);
    }
    let node = look(&file.path)?;
    let (mut seen, mut reached, mut used, mut full) = (0u64, file.at, 0usize, false);
    // Kinds are 4 for folders, 8 for files, and 0 if the program has to look.
    let mut entry = |state: &mut State, name: &[u8], kind: u8| {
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
        state.write(to, &identity(file.path.as_bytes(), name).to_le_bytes())?;
        state.write(to.wrapping_add(8), &seen.to_le_bytes())?;
        state.write(to.wrapping_add(16), &(size as u16).to_le_bytes())?;
        state.write(to.wrapping_add(18), &[kind])?;
        state.write(to.wrapping_add(19), name)?;
        state.write(to.wrapping_add(19).wrapping_add(name.len()), &[0])?;
        used = used.wrapping_add(size);
        reached = seen;
        Some(())
    };
    let mut fine = entry(state, b".", 4).and_then(|()| entry(state, b"..", 4)).is_some();
    if file.path.in_home() {
        home::volume().each(&node, &mut |_, item| {
            let kind = if item.node.folder { 4 } else if item.node.size < 512 { 0 } else { 8 };
            fine &= entry(state, item.name, kind).is_some();
            Ok(fine)
        })?;
    } else {
        crate::facts::names(&file.path, &mut |name, folder| fine &= entry(state, name, if folder { 4 } else { 8 }).is_some());
    }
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
pub unsafe fn mac(state: &mut Program, number: usize, a: [usize; 6]) -> Outcome {
    let mut a = a;
    let same = match number.wrapping_sub(0x200_0000) {
        1 => 231,
        3 => 0,
        4 => 1,
        5 => {
            let old = a[1];
            a[1] = old & 3 | if old & 8 != 0 { 0o2000 } else { 0 } | if old & 0x200 != 0 { 0o100 } else { 0 }
                | if old & 0x400 != 0 { 0o1000 } else { 0 } | if old & 0x800 != 0 { 0o200 } else { 0 };
            2
        }
        6 => 3,
        7 => 61,
        10 => 87,
        12 => 80,
        20 => 39,
        24 | 25 | 43 | 47 => 102,
        33 => 21,
        37 => 62,
        41 => 32,
        57 => 88,
        58 => 89,
        59 => 59,
        73 => 11,
        74 => 10,
        90 => 33,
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

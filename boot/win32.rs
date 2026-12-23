//! The part of kernel32.dll that console programs for 64-bit Windows need. The
//! loader turns every imported function into a call with a number from this
//! list. A program may import other functions, as long as it never calls them.
use crate::{
    foreign::{Outcome, Program, State, END, EXECUTE, HANDLES, PAGE, READ, WRITE},
    handles::{self, look, Problem, Wish},
    linux::{sleep, TICK},
    loader::BLOCK,
};
use Outcome::{Done, End};

/// Marks a function that is missing here, above the place of its name.
pub const UNKNOWN: usize = 0x8000_0000;
const NAMES: [&[u8]; 65] = [
    b"ExitProcess", b"GetStdHandle", b"WriteFile", b"ReadFile", b"WriteConsoleA", b"WriteConsoleW", b"GetCommandLineA", b"GetCommandLineW",
    b"GetLastError", b"SetLastError", b"GetProcessHeap", b"HeapAlloc", b"HeapFree", b"HeapReAlloc", b"VirtualAlloc", b"VirtualFree",
    b"CreateFileA", b"CreateFileW", b"CloseHandle", b"GetFileSizeEx", b"SetFilePointerEx", b"GetConsoleMode", b"SetConsoleMode", b"SetConsoleOutputCP",
    b"GetConsoleOutputCP", b"Sleep", b"GetTickCount64", b"GetTickCount", b"QueryPerformanceCounter", b"QueryPerformanceFrequency", b"GetSystemTimeAsFileTime",
    b"GetCurrentProcessId", b"GetCurrentThreadId", b"GetCurrentProcess", b"TerminateProcess", b"GetModuleHandleA", b"GetModuleHandleW", b"GetFileType",
    b"FlushFileBuffers", b"IsDebuggerPresent", b"SetUnhandledExceptionFilter", b"InitializeCriticalSection", b"EnterCriticalSection",
    b"LeaveCriticalSection", b"DeleteCriticalSection", b"TlsAlloc", b"TlsGetValue", b"TlsSetValue", b"TlsFree", b"GetFileAttributesA", b"GetFileAttributesW",
    b"DeleteFileA", b"DeleteFileW", b"CreateDirectoryA", b"CreateDirectoryW", b"SetConsoleCP", b"GetConsoleCP", b"GetACP", b"VirtualProtect", b"HeapSize",
    b"HeapCreate", b"HeapDestroy", b"GetStartupInfoA", b"GetStartupInfoW", b"InitializeCriticalSectionAndSpinCount",
];

pub fn find(name: &[u8]) -> Option<usize> {
    NAMES.iter().position(|known| *known == name)
}

const BYTES: usize = BLOCK + 0x1000;
const WIDE: usize = BLOCK + 0x1800;

/// The thread block that programs reach through GS, and the command line.
pub unsafe fn prepare(state: &mut Program, arguments: &[u8], stack: usize) -> Option<()> {
    state.add(BLOCK, BLOCK + 0x3000, READ | WRITE)?;
    let process = BLOCK + 0x800;
    for (at, value) in [(8, END), (16, END.wrapping_sub(stack)), (0x30, BLOCK), (0x40, 100), (0x48, 100), (0x60, process), (0x810, state.image)] {
        state.write(BLOCK.wrapping_add(at), &value.to_le_bytes())?;
    }
    state.bases.1 = BLOCK;
    let mut used = 0usize;
    for argument in arguments.strip_suffix(b"\0").unwrap_or(arguments).split(|&b| b == 0) {
        let quoted = argument.is_empty() || argument.iter().any(|&b| b == b' ');
        for part in [if used == 0 { &b""[..] } else { b" " }, if quoted { b"\"" } else { b"" }, argument, if quoted { b"\"" } else { b"" }] {
            if used.wrapping_add(part.len()) < 0x7ff {
                state.write(BYTES.wrapping_add(used), part)?;
                used = used.wrapping_add(part.len());
            }
        }
    }
    let (mut at, mut decoder) = (WIDE, crate::text::Decoder::EMPTY);
    for index in 0..used {
        let mut byte = [0u8; 1];
        state.read(BYTES.wrapping_add(index), &mut byte)?;
        if let Ok(Some(letter)) = decoder.feed(byte[0]) {
            let mut units = [0; 2];
            for unit in letter.encode_utf16(&mut units) {
                state.write(at, &unit.to_le_bytes())?;
                at = at.wrapping_add(2);
            }
        }
    }
    Some(())
}

/// Text of a path. Wide characters become UTF-8, and backslashes slashes.
unsafe fn path<'a>(state: &mut State, at: usize, wide: bool, out: &'a mut [u8; 512]) -> Result<&'a [u8], Problem> {
    let mut used = 0usize;
    for index in 0..500usize {
        let mut unit = [0u8; 2];
        state.read(at.wrapping_add(index.wrapping_mul(1 + wide as usize)), unit.get_mut(..1 + wide as usize).ok_or(Problem::Address)?).ok_or(Problem::Address)?;
        let code = u16::from_le_bytes(unit);
        if code == 0 {
            break;
        }
        let mut bytes = [code as u8, 0, 0, 0];
        let length = if wide { char::from_u32(code.into()).ok_or(Problem::Invalid)?.encode_utf8(&mut bytes).len() } else { 1 };
        for byte in bytes.into_iter().take(length) {
            *out.get_mut(used).ok_or(Problem::LongName)? = if byte == b'\\' { b'/' } else { byte };
            used = used.wrapping_add(1);
        }
    }
    let text = out.get(..used).ok_or(Problem::LongName)?;
    // A drive letter means the home folder.
    Ok(match text {
        [letter, b':', rest @ ..] if letter.is_ascii_alphabetic() => rest.strip_prefix(b"/").unwrap_or(rest),
        _ => text,
    })
}

fn windows_error(problem: Problem) -> usize {
    match problem {
        Problem::Absent => 2,
        Problem::Denied | Problem::IsFolder | Problem::ReadOnly => 5,
        Problem::NotOpen => 6,
        Problem::Memory => 8,
        Problem::Exists => 80,
        Problem::Full => 112,
        Problem::LongName => 206,
        Problem::NotFolder => 3,
        Problem::NotEmpty => 145,
        _ => 87,
    }
}

pub unsafe fn call(state: &mut Program, function: usize, a: [usize; 4], stack: usize) -> Outcome {
    if function & UNKNOWN != 0 {
        state.missing = function;
        return End(255);
    }
    match serve(state, function, a, stack) {
        Ok(outcome) => outcome,
        Err(problem) => {
            state.error = windows_error(problem);
            // Functions that return a handle report a failure as minus one.
            Done(if matches!(function, 16 | 17 | 49 | 50) { usize::MAX } else { 0 })
        }
    }
}

/// Handles are multiples of four that are not zero.
fn index(handle: usize) -> usize {
    (handle / 4).wrapping_sub(1)
}

unsafe fn give(state: &mut State, to: usize, value: usize, size: usize) -> Result<(), Problem> {
    state.write(to, value.to_le_bytes().get(..size).unwrap_or_default()).ok_or(Problem::Address)
}

unsafe fn serve(state: &mut Program, function: usize, a: [usize; 4], stack: usize) -> Result<Outcome, Problem> {
    let mut text = [0u8; 512];
    Ok(Done(match function {
        0 => return Ok(End(a[0] & 0xffff_ffff)),
        34 => return Ok(End(a[1] & 0xffff_ffff)),
        1 => match a[0] as i32 {
            -10 => 4,
            -11 => 8,
            -12 => 12,
            _ => 0,
        },
        2 | 4 => {
            match state.put(index(a[0]), a[1], a[2] as u32 as usize, None)? {
                Done(done) if a[3] != 0 => give(state, a[3], done, 4)?,
                Done(_) => {}
                other => return Ok(other),
            }
            1
        }
        5 => {
            // Convert in pieces, using free space in the thread block.
            let (mut high, mut used) = (0u32, 0usize);
            for index in 0..a[2] as u32 as usize {
                let mut unit = [0u8; 2];
                state.read(a[1].wrapping_add(index.wrapping_mul(2)), &mut unit).ok_or(Problem::Address)?;
                let unit = u32::from(u16::from_le_bytes(unit));
                let code = match unit {
                    0xd800..=0xdbff => {
                        high = unit;
                        continue;
                    }
                    0xdc00..=0xdfff if high != 0 => 0x10000u32.wrapping_add((high & 0x3ff) << 10 | unit & 0x3ff),
                    other => other,
                };
                high = 0;
                let mut bytes = [0u8; 4];
                let part = char::from_u32(code).unwrap_or('?').encode_utf8(&mut bytes);
                state.write(BLOCK.wrapping_add(0x2000).wrapping_add(used), part.as_bytes()).ok_or(Problem::Address)?;
                used = used.wrapping_add(part.len());
                if used > 4000 {
                    state.put(index_of_screen(a[0]), BLOCK + 0x2000, used, None)?;
                    used = 0;
                }
            }
            state.put(index_of_screen(a[0]), BLOCK + 0x2000, used, None)?;
            if a[3] != 0 {
                give(state, a[3], a[2], 4)?;
            }
            1
        }
        3 => match state.get(index(a[0]), a[1], a[2] as u32 as usize, None)? {
            Done(done) => {
                if a[3] != 0 {
                    give(state, a[3], done, 4)?;
                }
                1
            }
            other => return Ok(other),
        },
        6 => BYTES,
        7 => WIDE,
        8 => state.error,
        9 => {
            state.error = a[0] & 0xffff_ffff;
            0
        }
        10 | 60 => 1,
        11 => allocate(state, a[2], a[1] & 8 != 0).ok_or(Problem::Memory)?,
        12 => {
            if a[2] != 0 {
                discard(state, a[2]).ok_or(Problem::Address)?;
            }
            1
        }
        13 => {
            let old = state.word(a[2].wrapping_sub(16)).ok_or(Problem::Address)?;
            let new = allocate(state, a[3], a[1] & 8 != 0).ok_or(Problem::Memory)?;
            let mut data = [0u8; 256];
            for at in (0..old.min(a[3])).step_by(256) {
                let part = data.get_mut(..old.min(a[3]).wrapping_sub(at).min(256)).unwrap_or_default();
                state.read(a[2].wrapping_add(at), part).and_then(|()| state.write(new.wrapping_add(at), part)).ok_or(Problem::Address)?;
            }
            discard(state, a[2]).ok_or(Problem::Address)?;
            new
        }
        59 => state.word(a[2].wrapping_sub(16)).ok_or(Problem::Address)?,
        14 => {
            let start = if a[0] == 0 { state.place(a[1], 0x10000) } else { a[0] & !(PAGE - 1) };
            let end = start.checked_add(a[1]).and_then(|end| end.checked_add(PAGE - 1)).ok_or(Problem::Invalid)? & !(PAGE - 1);
            let rights = rights(a[3])?;
            // Reserving and committing are the same here. Repeats are harmless.
            if state.add(start, end, rights).is_none() && state.page(start, READ).is_none() {
                return Err(Problem::Memory);
            }
            start
        }
        15 => 1,
        58 => {
            let (start, end) = (a[0] & !(PAGE - 1), a[0].wrapping_add(a[1]).wrapping_add(PAGE - 1) & !(PAGE - 1));
            state.protect(start, end, rights(a[2])?).ok_or(Problem::Denied)?;
            give(state, a[3], 4, 4)?;
            1
        }
        16 | 17 => {
            let name = path(state, a[0], function == 17, &mut text)?;
            let how = state.word(stack.wrapping_add(0x28)).ok_or(Problem::Address)? as u32;
            // Everything, writing, or only adding at the end.
            let write = a[1] & 0x5000_0006 != 0;
            let wish = Wish { write, create: matches!(how, 1 | 2 | 4), fresh: how == 1, empty: matches!(how, 2 | 5), append: a[1] & 0x5000_0006 == 4 };
            let name = match name {
                b"CONIN$" | b"CONOUT$" => &b"/dev/tty"[..],
                other => other,
            };
            let folder = state.folder;
            state.open(&folder, name, wish)?.wrapping_add(1).wrapping_mul(4)
        }
        18 => {
            state.close(index(a[0]))?;
            1
        }
        19 => {
            let path = state.file(index(a[0]))?.path;
            let size = look(&path)?.size as usize;
            give(state, a[1], size, 8)?;
            1
        }
        20 => {
            let at = state.seek(index(a[0]), a[1] as isize, a[3])?;
            if a[2] != 0 {
                give(state, a[2], at, 8)?;
            }
            1
        }
        21 => {
            if !matches!(state.file(index(a[0]))?.kind, handles::KEYS | handles::SCREEN) {
                return Err(Problem::NotOpen);
            }
            give(state, a[1], 7, 4)?;
            1
        }
        24 | 56 | 57 => 65001,
        25 => {
            let ticks = (a[0] as u32 as u64).wrapping_mul(1_000_000) / TICK;
            return Ok(sleep(state, ticks.saturating_add(1)));
        }
        26 | 27 => crate::task::ticks().wrapping_mul(TICK / 1_000_000) as usize,
        28 | 29 => {
            let value = if function == 28 { crate::task::ticks() } else { 1_000_000_000 / TICK };
            give(state, a[0], value as usize, 8)?;
            1
        }
        30 => {
            // Hundreds of nanoseconds since 1601.
            let (seconds, rest) = crate::clock::real();
            let time = seconds.wrapping_add(11_644_473_600).wrapping_mul(10_000_000).wrapping_add(rest / 100);
            give(state, a[0], time as usize, 8)?;
            0
        }
        31 => state.group,
        32 => state.id,
        33 => usize::MAX,
        35 | 36 => if a[0] == 0 { state.image } else { 0 },
        37 => match state.file(index(a[0]))?.kind {
            handles::FILE => 1,
            _ => 2,
        },
        // Nothing to do, and always successful.
        22 | 23 | 55 | 61 | 64 => 1,
        38 => crate::home::settle() as usize,
        39..=44 | 62 | 63 => {
            if matches!(function, 62 | 63) {
                state.write(a[0], &[0; 104]).ok_or(Problem::Address)?;
                give(state, a[0], 104, 4)?;
            }
            0
        }
        45 => {
            // The first word tells how many slots were handed out.
            let next = state.slots[0].wrapping_add(1);
            if next >= state.slots.len() {
                return Err(Problem::Memory);
            }
            state.slots[0] = next;
            next
        }
        46 => *state.slots.get(a[0]).filter(|_| a[0] != 0).ok_or(Problem::Invalid)?,
        47 | 48 => {
            *state.slots.get_mut(a[0]).filter(|_| a[0] != 0).ok_or(Problem::Invalid)? = if function == 47 { a[1] } else { 0 };
            1
        }
        49 | 50 => {
            let name = path(state, a[0], function == 50, &mut text)?;
            let folder = state.folder;
            let place = state.locate(&folder, name, true)?;
            if look(&place)?.folder { 0x10 } else { 0x80 }
        }
        51 | 52 => {
            let name = path(state, a[0], function == 52, &mut text)?;
            let folder = state.folder;
            let place = state.locate(&folder, name, true)?;
            if look(&place)?.folder {
                return Err(Problem::Denied);
            }
            crate::home::volume().remove(handles::inside(&place)?, false)?;
            1
        }
        53 | 54 => {
            let name = path(state, a[0], function == 54, &mut text)?;
            let folder = state.folder;
            let place = state.locate(&folder, name, true)?;
            crate::home::volume().make_folder(handles::inside(&place)?)?;
            1
        }
        _ => return Err(Problem::Invalid),
    }))
}

fn index_of_screen(handle: usize) -> usize {
    index(handle).min(HANDLES)
}

fn rights(protection: usize) -> Result<usize, Problem> {
    Ok(match protection & 0xff {
        1 => 0,
        2 => READ,
        4 | 8 => READ | WRITE,
        0x10 | 0x20 => READ | EXECUTE,
        _ => return Err(Problem::Denied),
    })
}

/// Blocks have sizes of powers of two. The 16 bytes in front hold the size.
fn class(size: usize) -> usize {
    (usize::BITS as usize).wrapping_sub(size.saturating_add(15).max(31).leading_zeros() as usize)
}

unsafe fn allocate(state: &mut State, size: usize, clear: bool) -> Option<usize> {
    let class = class(size);
    let room = 1usize.checked_shl(class as u32).filter(|room| *room <= 1 << 40)?;
    let reused = *state.freed.get(class)?;
    let block = if reused != 0 {
        *state.freed.get_mut(class)? = state.word(reused.wrapping_add(16))?;
        if clear {
            for at in (0..size).step_by(8) {
                state.write(reused.wrapping_add(16).wrapping_add(at), &[0; 8])?;
            }
        }
        reused
    } else {
        // New memory is zero. Small blocks come from the end of the last page.
        let (used, end) = (state.heap.1, state.heap.0);
        if used.wrapping_add(room) > end || used == 0 {
            let bytes = room.max(1 << 20);
            let start = state.place(bytes, 0x10000);
            state.add(start, start.wrapping_add(bytes), READ | WRITE)?;
            state.heap = (start.wrapping_add(bytes), start);
        }
        let block = state.heap.1;
        state.heap.1 = block.wrapping_add(room);
        block
    };
    state.write(block, &size.to_le_bytes())?;
    Some(block.wrapping_add(16))
}

unsafe fn discard(state: &mut State, address: usize) -> Option<()> {
    let block = address.wrapping_sub(16);
    let class = class(state.word(block)?);
    let next = *state.freed.get(class)?;
    state.write(address, &next.to_le_bytes())?;
    *state.freed.get_mut(class)? = block;
    Some(())
}

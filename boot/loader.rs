//! Reads programs of Linux (ELF), macOS (Mach-O) and Windows (PE) into a fresh
//! address space. A Linux program that needs shared libraries names a loader of
//! its own, which comes along and does that work. Windows programs get the part
//! of kernel32.dll in win32.rs.
use crate::{
    foreign::{number, Program, State, System, END, EXECUTE, PAGE, READ, WRITE},
    frames::Run,
    handles::{look, Problem},
    home,
    page::Page,
    path::Path,
    vfs::tally,
    volume::Node,
    win32,
};

pub type Reason = &'static [u8];
const MEMORY: Reason = b"error: not enough memory for this program\r\n";
const LAYOUT: Reason = b"error: this program needs addresses that are taken\r\n";
const DAMAGED: Reason = b"error: this program file is damaged or cut off\r\n";
const LIBRARIES: Reason = b"error: this program needs shared libraries. Only complete (static) macOS programs run so far\r\n";
const ABSENT: Reason = b"error: this program needs the shared libraries of a Linux distribution in /home/Linux\r\n";
const MACHINE: Reason = b"error: this program was made for another processor\r\n";

/// What another program gets to know that tried to start this one.
pub fn problem(reason: Reason) -> Problem {
    if reason == MEMORY {
        Problem::Memory
    } else if reason == ABSENT || reason == LIBRARIES {
        Problem::Absent
    } else if reason == LAYOUT || reason == MACHINE {
        Problem::Denied
    } else {
        Problem::Format
    }
}

const STACK: usize = 8 << 20;
/// Where programs without a fixed address go.
const FLOATING: usize = 0x5555_5555_0000;
/// Where the loader of a program with shared libraries goes.
const HELPER: usize = 0x7f00_0000_0000;
/// Most text that a program can get as arguments and settings.
pub const TEXTS: usize = 128 << 10;
/// Settings of a program that the shell starts.
pub const SETTINGS: &[u8] = b"HOME=/home\0PATH=/home/Programs:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin\0TERM=xterm\0LANG=C.UTF-8\0USER=user\0SHELL=/bin/sh\0";
pub const STUBS: usize = 0x7ffe_0000_0000;
pub const BLOCK: usize = 0x7ffe_0010_0000;

/// Which system a file was made for. Needs its first bytes.
pub fn system(head: &[u8]) -> Option<System> {
    let new = number(head, 60, 4);
    match head {
        [0x7f, b'E', b'L', b'F', 2, 1, ..] => Some(System::Linux),
        [0xcf, 0xfa, 0xed, 0xfe, ..] => Some(System::Mac),
        [b'M', b'Z', ..] if number(head, new, 4) == 0x4550 => Some(System::Windows),
        _ => None,
    }
}

/// Load a program, or the interpreter that a script names in its first line. A
/// zero follows every argument and setting. The first argument is the name of
/// the program. The caller supplies the open files.
pub unsafe fn load(path: &Path, folder: &Path, arguments: &[u8], settings: &[u8]) -> Result<Program, Reason> {
    let mut path = *path;
    let mut head = Page::new().ok_or(MEMORY)?;
    let mut texts: Option<(Run, usize)> = None;
    for _ in 0..4 {
        let node = look(&path).map_err(|_| &b"error: absent\r\n"[..])?;
        home::volume().read(&node, 0, &mut head[..]).map_err(|_| DAMAGED)?;
        let arguments = texts.as_ref().map_or(arguments, |(run, used)| run.view().get(..*used).unwrap_or_default());
        if let Some(line) = head.strip_prefix(b"#!") {
            // The interpreter gets one argument of its own, then the script.
            let line = line.split(|&b| matches!(b, b'\n' | 0)).next().unwrap_or_default().trim_ascii();
            let mut words = line.splitn(2, |&b| b == b' ');
            let (name, extra) = (words.next().unwrap_or_default(), words.next().unwrap_or_default().trim_ascii());
            let mut run = Run::take(TEXTS * 2).ok_or(MEMORY)?;
            let mut used = 0usize;
            let rest = arguments.iter().position(|&b| b == 0).and_then(|end| arguments.get(end.wrapping_add(1)..)).unwrap_or_default();
            for part in [name, b"\0", extra, if extra.is_empty() { b"" } else { b"\0" }, path.as_bytes(), b"\0", rest] {
                let room = run.bytes().get_mut(used..).and_then(|room| room.get_mut(..part.len())).ok_or(MEMORY)?;
                room.iter_mut().zip(part).for_each(|(slot, byte)| *slot = *byte);
                used = used.wrapping_add(part.len());
            }
            path = crate::handles::find(folder, name).map_err(|_| &b"error: the interpreter of this script is not here\r\n"[..])?;
            texts = Some((run, used));
            continue;
        }
        let system = system(&head[..]).ok_or(&b"error: this file is not a program\r\n"[..])?;
        let mut program = Program::new(system).ok_or(MEMORY)?;
        (program.program, program.folder) = (path, *folder);
        program.add(END.wrapping_sub(STACK), END, READ | WRITE).ok_or(MEMORY)?;
        let texts = Texts { arguments, settings };
        (program.entry, program.stack) = match system {
            System::Linux => elf(&mut program, &node, &head[..], &texts)?,
            System::Mac => macho(&mut program, &node, &head[..], &texts)?,
            System::Windows => windows(&mut program, &node, &head[..], arguments)?,
        };
        return Ok(program);
    }
    Err(b"error: scripts start each other in a circle\r\n")
}

struct Texts<'a> {
    arguments: &'a [u8],
    settings: &'a [u8],
}

/// Place a part of the file. Memory past its end stays zero.
unsafe fn part(state: &mut State, node: &Node, file: (usize, usize), at: usize, size: usize, rights: usize) -> Result<(), Reason> {
    if size == 0 {
        return Ok(());
    }
    let end = at.checked_add(size).and_then(|end| end.checked_add(PAGE - 1)).ok_or(LAYOUT)? & !(PAGE - 1);
    state.add(at & !(PAGE - 1), end, rights).ok_or(LAYOUT)?;
    state.heap = (state.heap.0.max(end), state.heap.1.max(end));
    let (from, stored) = file;
    if (from as u64).saturating_add(stored as u64) > node.size {
        return Err(DAMAGED);
    }
    let filled = state.fill(at, stored.min(size), 0, |done, part| {
        home::volume().read(node, from.wrapping_add(done) as u64, part).ok().map(|_| ())
    });
    filled.ok_or(MEMORY)
}

/// What the first page of a file for Linux tells.
struct Image {
    entry: usize,
    headers: usize,
    count: usize,
    /// Place and size of the name of a loader.
    helper: (usize, usize),
}

/// Place all parts of one file.
unsafe fn image(state: &mut State, node: &Node, head: &[u8], floating: usize) -> Result<Image, Reason> {
    let get = |at: usize, size: usize| number(head, at, size);
    if get(18, 2) != 62 {
        return Err(MACHINE);
    }
    let base = match get(16, 2) {
        2 => 0,
        3 => floating,
        _ => return Err(DAMAGED),
    };
    let (table, size, count) = (get(32, 8), get(54, 2), get(56, 2));
    if size != 56 || count > 40 || table > PAGE / 2 {
        return Err(DAMAGED);
    }
    let mut image = Image { entry: get(24, 8).wrapping_add(base), headers: 0, count, helper: (0, 0) };
    for index in 0..count {
        let field = |at: usize, size: usize| get(table.wrapping_add(index.wrapping_mul(56)).wrapping_add(at), size);
        let (offset, address, stored, held) = (field(8, 8), field(16, 8).wrapping_add(base), field(32, 8), field(40, 8));
        let flags = field(4, 4);
        let rights = READ | if flags & 2 != 0 { WRITE } else { 0 } | if flags & 1 != 0 { EXECUTE } else { 0 };
        match field(0, 4) {
            1 => {
                part(state, node, (offset, stored), address, held, rights)?;
                if offset <= table && table < offset.saturating_add(stored) {
                    image.headers = address.wrapping_add(table.wrapping_sub(offset));
                }
            }
            3 => image.helper = (offset, stored),
            _ => {}
        }
    }
    Ok(image)
}

unsafe fn elf(state: &mut State, node: &Node, head: &[u8], texts: &Texts) -> Result<(usize, usize), Reason> {
    let own = image(state, node, head, FLOATING)?;
    let (mut start, mut base) = (own.entry, 0);
    if own.helper.1 != 0 {
        // The program's own heap still follows the program.
        let heap = state.heap;
        let mut name = [0u8; 256];
        let room = name.get_mut(..own.helper.1).ok_or(DAMAGED)?;
        home::volume().read(node, own.helper.0 as u64, room).map_err(|_| DAMAGED)?;
        let name = name.split(|&b| b == 0).next().unwrap_or_default();
        let path = crate::handles::find(&Path::TOP, name).map_err(|_| ABSENT)?;
        let node = look(&path).map_err(|_| ABSENT)?;
        let mut head = Page::new().ok_or(MEMORY)?;
        home::volume().read(&node, 0, &mut head[..]).map_err(|_| DAMAGED)?;
        if system(&head[..]) != Some(System::Linux) {
            return Err(DAMAGED);
        }
        (start, base) = (image(state, &node, &head[..], HELPER)?.entry, HELPER);
        state.heap = heap;
    }
    let facts = [(3, own.headers), (4, 56), (5, own.count), (6, PAGE), (7, base), (8, 0), (9, own.entry), (11, 0), (12, 0), (13, 0), (14, 0), (16, 0), (17, 100), (23, 0)];
    Ok((start, stack(state, texts, &facts).ok_or(MEMORY)?))
}

/// Arguments, settings and facts about the machine, as both systems of the Unix
/// family expect them on the stack: a count, a table of addresses, the texts.
unsafe fn stack(state: &mut State, texts: &Texts, facts: &[(usize, usize)]) -> Option<usize> {
    let lists = [texts.arguments, texts.settings];
    let count = |list: &[u8]| tally(list.iter().filter(|&&b| b == 0));
    let name = state.program;
    let name = name.as_bytes();
    let words = count(texts.arguments).wrapping_add(count(texts.settings)).wrapping_add(facts.len().wrapping_mul(2)).wrapping_add(10);
    let seed = END.wrapping_sub(32);
    let title = seed.wrapping_sub(name.len()).wrapping_sub(1);
    let mut text = title.wrapping_sub(lists[0].len()).wrapping_sub(lists[1].len());
    let place = text.wrapping_sub(words.wrapping_mul(8)) & !15;
    let mut at = place;
    let mut word = |state: &mut State, value: usize| {
        at = at.wrapping_add(8);
        state.store(at.wrapping_sub(8), &value.to_le_bytes(), 0)
    };
    word(state, count(texts.arguments))?;
    state.said = (text, lists[0].len());
    for list in lists {
        state.store(text, list, 0)?;
        let entries = list.strip_suffix(b"\0").map(|list| list.split(|&b| b == 0));
        for entry in entries.into_iter().flatten() {
            word(state, text)?;
            text = text.wrapping_add(entry.len()).wrapping_add(1);
        }
        word(state, 0)?;
    }
    state.store(title, name, 0)?;
    for index in 0..2usize {
        let random = crate::linux::chance().unwrap_or_else(|| core::arch::x86_64::_rdtsc());
        state.store(seed.wrapping_add(index.wrapping_mul(8)), &random.to_le_bytes(), 0)?;
    }
    for &(kind, value) in facts.iter().chain(&[(25, seed), (31, title), (0, 0)]) {
        word(state, kind)?;
        word(state, value)?;
    }
    Some(place)
}

unsafe fn macho(state: &mut State, node: &Node, head: &[u8], texts: &Texts) -> Result<(usize, usize), Reason> {
    let get = |at: usize, size: usize| number(head, at, size);
    if get(4, 4) != 0x0100_0007 {
        return Err(MACHINE);
    }
    let (mut at, mut entry) = (32usize, 0);
    for _ in 0..get(16, 4).min(64) {
        let (kind, size) = (get(at, 4), get(at.wrapping_add(4), 4));
        let field = |place: usize, size: usize| get(at.wrapping_add(place), size);
        match kind {
            0x19 if field(60, 4) != 0 => {
                let (address, held, offset, stored, rights) = (field(24, 8), field(32, 8), field(40, 8), field(48, 8), field(60, 4));
                part(state, node, (offset, stored), address, held, rights & 7 | READ)?;
            }
            5 => entry = field(16 + 16 * 8, 8),
            // A program that names a loader or a library is not complete.
            0xe | 0xc | 0x8000_0028 => return Err(LIBRARIES),
            _ => {}
        }
        at = at.wrapping_add(size.max(8));
    }
    if entry == 0 { Err(DAMAGED) } else { Ok((entry, stack(state, texts, &[]).ok_or(MEMORY)?)) }
}

unsafe fn windows(state: &mut Program, node: &Node, head: &[u8], arguments: &[u8]) -> Result<(usize, usize), Reason> {
    let get = |at: usize, size: usize| number(head, at, size);
    let file = get(60, 4).wrapping_add(4);
    let options = file.wrapping_add(20);
    let field = |at: usize, size: usize| get(options.wrapping_add(at), size);
    if get(file, 2) != 0x8664 || field(0, 2) != 0x20b {
        return Err(MACHINE);
    }
    if field(68, 2) != 3 {
        return Err(b"error: this program needs Windows' own windows. Only console programs run so far\r\n");
    }
    let base = field(24, 8);
    part(state, node, (0, field(60, 4)), base, field(60, 4), READ)?;
    let sections = options.wrapping_add(get(file.wrapping_add(16), 2));
    for index in 0..get(file.wrapping_add(2), 2).min(40) {
        let field = |at: usize| get(sections.wrapping_add(index.wrapping_mul(40)).wrapping_add(at), 4);
        let (held, address, stored, offset, flags) = (field(8), field(12), field(16), field(20), field(36));
        let rights = READ | if flags >> 31 != 0 { WRITE } else { 0 } | if flags >> 29 & 1 != 0 { EXECUTE } else { 0 };
        part(state, node, (offset, stored.min(held)), base.wrapping_add(address), held, rights)?;
    }
    state.image = base;
    // Every imported function becomes a small piece of code that calls the kernel.
    let mut stubs = 0usize;
    state.add(STUBS, STUBS + 0x10000, READ | EXECUTE).ok_or(LAYOUT)?;
    let finish = stub(state, &mut stubs, win32::find(b"ExitProcess").unwrap_or(0), true).ok_or(MEMORY)?;
    let mut library = base.wrapping_add(field(120, 4));
    let mut record = [0u8; 20];
    while field(120, 4) != 0 {
        state.read(library, &mut record).ok_or(DAMAGED)?;
        let (names, slots) = (number(&record, 0, 4), number(&record, 16, 4));
        if slots == 0 {
            break;
        }
        let names = base.wrapping_add(if names == 0 { slots } else { names });
        for index in 0..0x10000usize {
            let place = index.wrapping_mul(8);
            let name = state.word(names.wrapping_add(place)).ok_or(DAMAGED)?;
            if name == 0 {
                break;
            }
            // Functions that are missing here are named once the program calls one.
            let mut text = [0; 512];
            let known = if name >> 63 != 0 { None } else {
                state.text(base.wrapping_add(name).wrapping_add(2), &mut text).and_then(win32::find)
            };
            let function = known.unwrap_or(win32::UNKNOWN | name & 0x7fff_ffff);
            let code = stub(state, &mut stubs, function, false).ok_or(LAYOUT)?;
            state.store(base.wrapping_add(slots).wrapping_add(place), &code.to_le_bytes(), 0).ok_or(DAMAGED)?;
        }
        library = library.wrapping_add(20);
    }
    win32::prepare(state, arguments, STACK).ok_or(MEMORY)?;
    // Returning from the first function ends the program.
    let stack = END - PAGE - 8;
    state.store(stack, &finish.to_le_bytes(), 0).ok_or(MEMORY)?;
    Ok((base.wrapping_add(field(16, 4)), stack))
}

/// Code that passes on the arguments of a Windows function.
unsafe fn stub(state: &mut State, count: &mut usize, function: usize, result: bool) -> Option<usize> {
    let place = STUBS.wrapping_add(count.wrapping_mul(16));
    let [a, b, c, d, ..] = function.to_le_bytes();
    let code = if result {
        // The result of the program becomes the argument.
        [0x89, 0xc1, 0x49, 0x89, 0xca, 0xb8, a, b, c, d, 0x0f, 0x05, 0xcc, 0xcc, 0xcc, 0xcc]
    } else {
        [0x49, 0x89, 0xca, 0xb8, a, b, c, d, 0x0f, 0x05, 0xc3, 0xcc, 0xcc, 0xcc, 0xcc, 0xcc]
    };
    *count = count.wrapping_add(1);
    state.store(place, &code, 0)?;
    Some(place)
}

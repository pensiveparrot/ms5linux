//! Reads programs of Linux (ELF), macOS (Mach-O) and Windows (PE) into a fresh
//! address space. A program has to be complete: shared libraries do not exist
//! here yet, except for the part of kernel32.dll in win32.rs.
use crate::{
    foreign::{number, Program, State, System, END, EXECUTE, PAGE, READ, WRITE},
    handles::{self, Open},
    home,
    page::Page,
    path::Path,
    volume::Node,
    win32,
};

pub type Reason = &'static [u8];
const MEMORY: Reason = b"error: not enough memory for this program\r\n";
const LAYOUT: Reason = b"error: this program needs addresses that are taken\r\n";
const DAMAGED: Reason = b"error: this program file is damaged or cut off\r\n";
const LIBRARIES: Reason = b"error: this program needs shared libraries. Only complete (static) programs run so far\r\n";
const MACHINE: Reason = b"error: this program was made for another processor\r\n";

const STACK: usize = 8 << 20;
/// Where programs without a fixed address go.
const FLOATING: usize = 0x5555_5555_0000;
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

/// The arguments are separated by zeros. The first one is the program's name.
pub unsafe fn load(path: &Path, folder: &Path, node: &Node, arguments: &[u8]) -> Result<Program, Reason> {
    let mut head = Page::new().ok_or(MEMORY)?;
    home::volume().read(node, 0, &mut head[..]).map_err(|_| DAMAGED)?;
    let system = system(&head[..]).ok_or(&b"error: this file is not a program\r\n"[..])?;
    let mut program = Program::new(system).ok_or(MEMORY)?;
    let state = program.state();
    (state.program, state.folder) = (*path, *folder);
    for (handle, kind) in [handles::KEYS, handles::SCREEN, handles::SCREEN].into_iter().enumerate() {
        if let Some(slot) = state.files.get_mut(handle) {
            *slot = Open { kind, writable: true, append: false, at: 0, path: *folder };
        }
    }
    state.add(END.wrapping_sub(STACK), END, READ | WRITE).ok_or(MEMORY)?;
    let (entry, stack) = match system {
        System::Linux => elf(state, node, &head[..], arguments)?,
        System::Mac => macho(state, node, &head[..], arguments)?,
        System::Windows => windows(state, node, &head[..], arguments)?,
    };
    (program.entry, program.stack) = (entry, stack);
    Ok(program)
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

unsafe fn elf(state: &mut State, node: &Node, head: &[u8], arguments: &[u8]) -> Result<(usize, usize), Reason> {
    let get = |at: usize, size: usize| number(head, at, size);
    if get(18, 2) != 62 {
        return Err(MACHINE);
    }
    let base = match get(16, 2) {
        2 => 0,
        3 => FLOATING,
        _ => return Err(DAMAGED),
    };
    let (table, size, count) = (get(32, 8), get(54, 2), get(56, 2));
    if size != 56 || count > 40 || table > PAGE / 2 {
        return Err(DAMAGED);
    }
    let mut headers = 0;
    for index in 0..count {
        let field = |at: usize, size: usize| get(table.wrapping_add(index.wrapping_mul(56)).wrapping_add(at), size);
        let (offset, address, stored, held) = (field(8, 8), field(16, 8).wrapping_add(base), field(32, 8), field(40, 8));
        let flags = field(4, 4);
        let rights = READ | if flags & 2 != 0 { WRITE } else { 0 } | if flags & 1 != 0 { EXECUTE } else { 0 };
        match field(0, 4) {
            1 => {
                part(state, node, (offset, stored), address, held, rights)?;
                if offset <= table && table < offset.saturating_add(stored) {
                    headers = address.wrapping_add(table.wrapping_sub(offset));
                }
            }
            3 => return Err(LIBRARIES),
            _ => {}
        }
    }
    let entry = get(24, 8).wrapping_add(base);
    let facts = [(3, headers), (4, 56), (5, count), (6, PAGE), (7, 0), (8, 0), (9, entry), (11, 0), (12, 0), (13, 0), (14, 0), (16, 0), (17, 100), (23, 0)];
    Ok((entry, stack(state, arguments, &facts)?))
}

/// Arguments, environment and facts about the machine, as both systems of the
/// Unix family expect them on the stack.
unsafe fn stack(state: &mut State, arguments: &[u8], facts: &[(usize, usize)]) -> Result<usize, Reason> {
    const NONE: usize = 0;
    let mut texts = Page::new().ok_or(MEMORY)?;
    let mut words = Page::new().ok_or(MEMORY)?;
    let base = END.wrapping_sub(PAGE);
    let (mut used, mut index) = (0usize, 1usize);
    let mut word = |value: usize| {
        if let Some(slot) = words.get_mut(index.wrapping_mul(8)..).and_then(<[u8]>::first_chunk_mut) {
            *slot = value.to_le_bytes();
        }
        index = index.wrapping_add(1);
    };
    let mut text = |bytes: &[u8]| {
        let place = base.wrapping_add(used);
        for &byte in bytes.iter().chain(&[0]) {
            if let Some(slot) = texts.get_mut(used) {
                *slot = byte;
                used = used.wrapping_add(1);
            }
        }
        place
    };
    let mut count = 0usize;
    for argument in arguments.split(|&b| b == 0).take(64) {
        word(text(argument));
        count = count.wrapping_add(1);
    }
    word(NONE);
    for setting in [&b"HOME=/home"[..], b"PATH=/home/Programs", b"PWD=/home", b"TERM=dumb", b"LANG=C.UTF-8", b"USER=user"] {
        word(text(setting));
    }
    word(NONE);
    let mut seed = [0u8; 16];
    seed.iter_mut().for_each(|slot| *slot = crate::linux::chance().unwrap_or(0) as u8 | 1);
    word(25);
    word(text(&seed));
    word(31);
    word(text(state.program.as_bytes()));
    for &(kind, value) in facts {
        word(kind);
        word(value);
    }
    word(NONE);
    word(NONE);
    let place = base.wrapping_sub(PAGE);
    if let Some(slot) = words.first_chunk_mut() {
        *slot = count.to_le_bytes();
    }
    state.store(base, &texts[..], 0).and_then(|()| state.store(place, &words[..], 0)).ok_or(MEMORY)?;
    Ok(place)
}

unsafe fn macho(state: &mut State, node: &Node, head: &[u8], arguments: &[u8]) -> Result<(usize, usize), Reason> {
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
    if entry == 0 { Err(DAMAGED) } else { Ok((entry, stack(state, arguments, &[])?)) }
}

unsafe fn windows(state: &mut State, node: &Node, head: &[u8], arguments: &[u8]) -> Result<(usize, usize), Reason> {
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

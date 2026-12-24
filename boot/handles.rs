//! Open files, pipes, counters, the terminal and folders of foreign programs.
use crate::{
    facts,
    foreign::{Outcome, State, System, Wait, HANDLES, READ, WRITE},
    frames::Run,
    home, input,
    path::Path,
    serial::{log, print},
    term::{Command, Parser},
    vfs::HOME,
    volume::{Error, Node, Volume},
};
use core::ptr::addr_of_mut;

pub const FREE: u8 = 0;
pub const KEYS: u8 = 1;
pub const SCREEN: u8 = 2;
pub const FILE: u8 = 3;
pub const FOLDER: u8 = 4;
pub const NOTHING: u8 = 5;
pub const ZEROS: u8 = 6;
pub const CHANCE: u8 = 7;
/// The two ends of a pipe.
pub const TAKE: u8 = 8;
pub const GIVE: u8 = 9;
/// Text from the stage before a program in the shell, and for the one after.
pub const FEED: u8 = 10;
pub const CATCH: u8 = 11;
/// A counter that threads wait for, and a list of handles to wait for.
pub const COUNTER: u8 = 12;
pub const LIST: u8 = 13;
/// A file whose text the kernel makes up, like those in /proc.
pub const FACT: u8 = 14;

/// Neighboring pieces that programs wrote to one file and that the volume does
/// not have yet. Whoever looks at a file hands them in first.
struct Held {
    path: Path,
    at: u64,
    used: usize,
    /// How long the file will be then.
    size: u64,
    data: Option<Run>,
    failed: bool,
}
const HELD_MOST: usize = 1 << 20;
/// Most bytes that one call moves, so that the desktop never waits for long.
const ONCE: usize = 4 << 20;
static mut HELD: Held = Held { path: Path::TOP, at: 0, used: 0, size: 0, data: None, failed: false };

pub unsafe fn holding() -> bool {
    HELD.used != 0
}

pub unsafe fn hand_in(volume: &mut Volume<home::Store>) {
    let held = &mut *addr_of_mut!(HELD);
    let used = core::mem::take(&mut held.used);
    if used == 0 {
        return;
    }
    let data = held.data.as_ref().and_then(|run| run.view().get(..used)).unwrap_or_default();
    held.failed |= !inside(&held.path).is_ok_and(|name| volume.patch(name, Some(held.at), data).is_ok());
}

/// The terminal, as the programs of one command see it. They share the line that
/// is being typed.
pub struct Terminal {
    line: [u8; 1024],
    typed: usize,
    taken: usize,
    complete: bool,
    /// Reads the output once more for the serial line, which gets the text
    /// without the sequences of a terminal.
    plain: Parser,
    /// Flags for input, output, the line and the rest, as Linux stores them.
    pub mode: [u8; 36],
    /// The job whose programs read the keyboard and get Ctrl+C and Ctrl+Z.
    /// Zero while the shell of the system has it.
    pub front: usize,
}
/// Lines, echo and the usual control keys: Ctrl+C, Ctrl+\, Backspace, Ctrl+U,
/// Ctrl+D, and Ctrl+Z in the eleventh place.
const USUAL: [u8; 36] = [0, 5, 0, 0, 5, 0, 0, 0, 0xbf, 0, 0, 0, 0x3b, 0x8a, 0, 0, 0, 3, 28, 8, 21, 4, 0, 1, 0, 0, 0, 26, 0, 0, 0, 0, 0, 0, 0, 0];
pub static mut TERMINAL: Terminal = Terminal { line: [0; 1024], typed: 0, taken: 0, complete: false, plain: Parser::NEW, mode: USUAL, front: 0 };

/// Another command begins.
pub unsafe fn begin() {
    let terminal = &mut *addr_of_mut!(TERMINAL);
    (terminal.typed, terminal.taken, terminal.complete, terminal.plain, terminal.mode) = (0, 0, false, Parser::NEW, USUAL);
    terminal.front = 0;
    // Whatever the last command did to the terminal ends here.
    crate::console::calm();
    end();
}

/// A command comes back to the front. Its job gets the keyboard, and the
/// terminal the mode that the command had left it in.
pub unsafe fn front(job: usize, mode: &[u8; 36]) {
    let terminal = &mut *addr_of_mut!(TERMINAL);
    (terminal.typed, terminal.taken, terminal.complete, terminal.plain) = (0, 0, false, Parser::NEW);
    (terminal.mode, terminal.front) = (*mode, job);
}

/// Files that lost their name while they were open wait here for their end.
const HIDDEN: &[u8] = b"/home/.open";

/// Open files outlive their names. Take one that is about to lose its name out
/// of sight. False if nobody has it open.
pub unsafe fn hide(path: &Path) -> Result<bool, Problem> {
    static mut COUNT: u64 = 0;
    if !(*addr_of_mut!(OPEN)).iter().any(|open| open.kind == FILE && open.path == *path) {
        return Ok(false);
    }
    let folder = Path::from(HIDDEN);
    if look(&folder).is_err() {
        home::volume().make_folder(inside(&folder)?)?;
    }
    // Those that nobody has open any more can go.
    for number in 1..=COUNT.min(TABLE as u64) {
        let old = folder.join(crate::vfs::decimal(COUNT.wrapping_sub(number).wrapping_add(1), &mut [0; 20])).ok_or(LongName)?;
        if !(*addr_of_mut!(OPEN)).iter().any(|open| open.kind == FILE && open.path == old) && look(&old).is_ok() {
            home::volume().remove(inside(&old)?, false)?;
        }
    }
    COUNT = COUNT.wrapping_add(1);
    let place = folder.join(crate::vfs::decimal(COUNT, &mut [0; 20])).ok_or(LongName)?;
    home::volume().relocate(inside(path)?, inside(&place)?, b"", true)?;
    renamed(path, &place);
    Ok(true)
}

/// Let open files follow their new name, or that of a folder above them.
pub unsafe fn renamed(from: &Path, to: &Path) {
    for open in (*addr_of_mut!(OPEN)).iter_mut().filter(|open| matches!(open.kind, FILE | FOLDER)) {
        let Some(rest) = open.path.below(from.as_bytes()) else { continue };
        let mut path = *to;
        if rest.split(|&b| b == b'/').filter(|part| !part.is_empty()).all(|part| path.push(part)) {
            open.path = path;
        }
    }
}

/// Nobody writes any more. Save everything and return the memory.
pub unsafe fn end() -> bool {
    let folder = Path::from(HIDDEN);
    // A command that the shell keeps aside may still have such files open.
    if !crate::schedule::kept() && look(&folder).is_ok() {
        let _ = home::volume().remove(inside(&folder).unwrap_or_default(), true);
    }
    let fine = home::settle();
    let held = &mut *addr_of_mut!(HELD);
    held.data = None;
    !core::mem::take(&mut held.failed) && fine
}

impl Terminal {
    /// Does Ctrl+C interrupt programs instead of being read by them?
    pub fn interrupts(&self) -> bool {
        self.mode[12] & 1 != 0
    }
    /// Does Ctrl+Z halt programs? A program can turn that key off alone.
    pub fn pauses(&self) -> bool {
        self.interrupts() && self.mode[27] == 26
    }
    fn lines(&self) -> bool {
        self.mode[12] & 2 != 0
    }
    fn echo(&self, text: &[u8]) {
        if self.mode[12] & 8 != 0 {
            print(text);
        }
    }
    fn push(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            if let Some(slot) = self.line.get_mut(self.typed) {
                *slot = byte;
                self.typed = self.typed.wrapping_add(1);
            }
        }
    }
    /// Is there something to read without waiting?
    pub unsafe fn ready(&self) -> bool {
        self.complete || self.typed > self.taken && !self.lines() || input::pending()
    }
}

#[derive(Clone, Copy)]
pub struct Open {
    pub kind: u8,
    pub writable: bool,
    pub append: bool,
    /// Calls fail instead of waiting.
    pub hasty: bool,
    /// Handles of all programs that lead here. Copies of a program share them.
    users: u16,
    /// Its pipe or list.
    pub pipe: u8,
    pub at: u64,
    pub path: Path,
}

impl Open {
    const NONE: Self = Self::new(FREE, false);

    pub const fn new(kind: u8, writable: bool) -> Self {
        Self { kind, writable, append: false, hasty: false, users: 0, pipe: 0, at: 0, path: Path::TOP }
    }
}

const TABLE: usize = 192;
static mut OPEN: [Open; TABLE] = [Open::NONE; TABLE];

/// Bytes on their way from one program to another.
struct Pipe {
    data: Option<Run>,
    first: usize,
    used: usize,
    readers: u16,
    writers: u16,
}
const PIPES: usize = 16;
const PIPE_BYTES: usize = 65_536;
static mut LINES: [Pipe; PIPES] = [const { Pipe { data: None, first: 0, used: 0, readers: 0, writers: 0 } }; PIPES];

/// Counts changes of pipes and counters, so that others know when to look again.
pub static mut CHANGES: u32 = 0;

unsafe fn changed() {
    CHANGES = CHANGES.wrapping_add(1);
}

/// What one program wants to know about several handles.
#[derive(Clone, Copy)]
pub struct Item {
    pub handle: usize,
    pub events: usize,
    pub data: usize,
    /// CHANGES when it was reported last.
    pub told: u32,
}
pub const ITEMS: usize = 32;
const LISTS: usize = 8;
static mut WATCHED: [(bool, [Option<Item>; ITEMS]); LISTS] = [(false, [None; ITEMS]); LISTS];

pub unsafe fn list(index: u8) -> &'static mut [Option<Item>; ITEMS] {
    &mut (*addr_of_mut!(WATCHED))[index as usize % LISTS].1
}

unsafe fn pipe(index: u8) -> &'static mut Pipe {
    &mut (*addr_of_mut!(LINES))[index as usize % PIPES]
}

/// Is there something to read in a pipe, or room to write?
pub unsafe fn filled(index: u8) -> bool {
    pipe(index).used != 0 || pipe(index).writers == 0
}
pub unsafe fn roomy(index: u8) -> bool {
    pipe(index).used <= PIPE_BYTES - 4096 || pipe(index).readers == 0
}

/// A growing piece of text between a program and the shell.
pub struct Text {
    pub data: Option<Run>,
    pub used: usize,
}
const MOST: usize = 64 << 20;
pub const NO_TEXT: Text = Text { data: None, used: 0 };
pub static mut INPUT: Text = Text { data: None, used: 0 };
pub static mut OUTPUT: Text = Text { data: None, used: 0 };

impl Text {
    pub fn bytes(&self) -> &[u8] {
        self.data.as_ref().and_then(|run| run.view().get(..self.used)).unwrap_or_default()
    }

    pub fn add(&mut self, bytes: &[u8]) -> Option<()> {
        let end = self.used.checked_add(bytes.len())?;
        let room = self.data.as_ref().map_or(0, |run| run.view().len());
        if end > room {
            let mut wider = Run::take(end.max(room.wrapping_mul(2)).max(65_536)).filter(|_| end <= MOST)?;
            if let Some(old) = &self.data {
                wider.bytes().iter_mut().zip(old.view()).take(self.used).for_each(|(slot, byte)| *slot = *byte);
            }
            self.data = Some(wider);
        }
        let place = self.data.as_mut()?.bytes().get_mut(self.used..end)?;
        place.iter_mut().zip(bytes).for_each(|(slot, byte)| *slot = *byte);
        self.used = end;
        Some(())
    }
}

/// Reasons for a refusal. The numbers are those of Linux and macOS.
#[derive(Clone, Copy, PartialEq)]
#[repr(u8)]
pub enum Problem {
    Absent = 2,
    Broken = 5,
    NotOpen = 9,
    Memory = 12,
    Denied = 13,
    Address = 14,
    Exists = 17,
    NotFolder = 20,
    IsFolder = 21,
    Invalid = 22,
    TooMany = 24,
    Full = 28,
    Seek = 29,
    ReadOnly = 30,
    LongName = 36,
    NotEmpty = 39,
    /// Nobody reads the other end of the pipe.
    Pipe = 32,
    Again = 11,
    /// Links that lead in a circle.
    Loops = 40,
    NotAllowed = 1,
    NoProgram = 3,
    TooLong = 7,
    Format = 8,
    NoChild = 10,
    NoTerminal = 25,
    Range = 34,
    NoCall = 38,
    NoNetwork = 97,
    Late = 110,
}
use Problem::*;

impl From<Error> for Problem {
    fn from(error: Error) -> Self {
        match error {
            Error::Absent => Absent,
            Error::Exists => Exists,
            Error::NotFolder => NotFolder,
            Error::IsFolder => IsFolder,
            Error::NotEmpty => NotEmpty,
            Error::Full | Error::TooLarge => Full,
            Error::ReadOnly => ReadOnly,
            Error::Memory => Memory,
            Error::Path => LongName,
            Error::Name | Error::Inside => Invalid,
            Error::Damaged => Broken,
        }
    }
}

pub struct Wish {
    pub write: bool,
    pub create: bool,
    pub fresh: bool,
    pub empty: bool,
    pub append: bool,
}

/// The part of a path below /home. Programs see nothing else.
pub fn inside(path: &Path) -> Result<&[u8], Problem> {
    path.below(HOME).ok_or(Absent)
}

pub unsafe fn look(path: &Path) -> Result<Node, Problem> {
    if !path.in_home() {
        return facts::folder(path).map(Node::blank).ok_or(Absent);
    }
    Ok(home::volume().stat(inside(path)?)?)
}

/// A link is a small file that begins like this and names its target.
pub const LINK: &[u8] = b"!<link>";

/// Target of a link, or nothing for other files.
pub unsafe fn target<'a>(node: &Node, out: &'a mut [u8; 512]) -> Option<&'a [u8]> {
    let size = node.size as usize;
    if node.folder || !(LINK.len() + 1..512).contains(&size) || home::volume().read(node, 0, out).ok()? < size {
        return None;
    }
    out.get(..size)?.strip_prefix(LINK)
}

/// Find what a name means for a program in a folder. Programs see /home. For
/// Linux and macOS programs /proc and /dev are made up, and all other absolute
/// paths lie in /home/Linux, where the files of a distribution can be put.
pub unsafe fn place(folder: &Path, unix: bool, name: &[u8]) -> Option<Path> {
    let below = |start: &[u8]| name.strip_prefix(start).is_some_and(|rest| rest.is_empty() || rest.starts_with(b"/"));
    if !unix || !name.starts_with(b"/") || below(HOME) {
        return Path::resolve(folder, name);
    }
    if below(b"/proc") || below(b"/dev") {
        return Some(Path::from(name));
    }
    let mut path = Path::from(b"/home/Linux");
    for part in Path::from(name).as_bytes().split(|&b| b == b'/').filter(|part| !part.is_empty()) {
        path.push(part).then_some(())?;
    }
    Some(path)
}

/// Follow links, first those in the folders on the way. Only `last` follows the
/// final name as well. A path without links costs one look.
pub unsafe fn follow(path: Path, last: bool) -> Result<Path, Problem> {
    let mut path = path;
    let mut text = [0u8; 512];
    for _ in 0..16 {
        // A file has nothing below it, so a path that exists has no link inside.
        let (mut at, mut rest) = (path, Path::TOP);
        match look(&path) {
            Ok(node) if last && path.in_home() => match target(&node, &mut text) {
                None => return Ok(path),
                Some(target) => path = place(&path.parent(), true, target).ok_or(LongName)?,
            },
            Ok(_) => return Ok(path),
            Err(_) => loop {
                // The nearest part that exists is a folder, or a link to go on from.
                let mut longer = Path::TOP;
                if !longer.push(at.name()) {
                    return Ok(path);
                }
                for part in rest.as_bytes().split(|&b| b == b'/').filter(|part| !part.is_empty()) {
                    longer.push(part).then_some(()).ok_or(LongName)?;
                }
                rest = longer;
                at.pop();
                let Ok(node) = look(&at) else { continue };
                let Some(target) = target(&node, &mut text) else { return Ok(path) };
                let mut next = place(&at.parent(), true, target).ok_or(LongName)?;
                for part in rest.as_bytes().split(|&b| b == b'/').filter(|part| !part.is_empty()) {
                    next.push(part).then_some(()).ok_or(LongName)?;
                }
                path = next;
                break;
            },
        }
    }
    Err(Loops)
}

/// The file that a Linux name means in a folder.
pub unsafe fn find(folder: &Path, name: &[u8]) -> Result<Path, Problem> {
    let path = follow(place(folder, true, name).ok_or(LongName)?, true)?;
    look(&path).map(|_| path)
}

impl State {
    pub unsafe fn locate(&self, folder: &Path, name: &[u8], last: bool) -> Result<Path, Problem> {
        if name.is_empty() {
            return Err(Absent);
        }
        let unix = self.system != System::Windows;
        let path = place(folder, unix, name).ok_or(LongName)?;
        // The link to the file that a program runs leads to that file.
        if let Some(program) = facts::runs(&path).filter(|_| last) {
            return Ok(program);
        }
        if unix { follow(path, last) } else { Ok(path) }
    }

    // --- Handles ---------------------------------------------------------

    /// Put an open file under the lowest free handle from a number on.
    pub unsafe fn keep(&mut self, open: Open, from: usize) -> Result<usize, Problem> {
        let place = (from..HANDLES).find(|&i| self.files.get(i) == Some(&0)).ok_or(TooMany)?;
        let table = &mut *addr_of_mut!(OPEN);
        let index = table.iter().position(|open| open.kind == FREE).ok_or(TooMany)?;
        *table.get_mut(index).ok_or(TooMany)? = Open { users: 1, ..open };
        *self.files.get_mut(place).ok_or(TooMany)? = index as u8 + 1;
        self.closing &= !1u64.wrapping_shl(place as u32);
        Ok(place)
    }

    /// Another handle for the same open file.
    pub unsafe fn double(&mut self, handle: usize, target: Option<usize>, from: usize) -> Result<usize, Problem> {
        self.file(handle)?;
        let target = match target {
            Some(target) if target == handle => return Ok(target),
            Some(target) if target >= HANDLES => return Err(NotOpen),
            Some(target) => {
                let _ = self.close(target);
                target
            }
            None => (from..HANDLES).find(|&i| self.files.get(i) == Some(&0)).ok_or(TooMany)?,
        };
        let index = self.files.get(handle).copied().ok_or(NotOpen)?;
        *self.files.get_mut(target).ok_or(NotOpen)? = index;
        self.closing &= !1u64.wrapping_shl(target as u32);
        let file = self.file(target)?;
        file.users = file.users.wrapping_add(1);
        Ok(target)
    }

    pub unsafe fn close(&mut self, handle: usize) -> Result<(), Problem> {
        let file = self.file(handle)?;
        if let Some(slot) = self.files.get_mut(handle) {
            *slot = 0;
        }
        file.users = file.users.wrapping_sub(1);
        if file.users == 0 {
            let line = pipe(file.pipe);
            match file.kind {
                TAKE => line.readers = line.readers.wrapping_sub(1),
                GIVE => line.writers = line.writers.wrapping_sub(1),
                _ => {}
            }
            if matches!(file.kind, TAKE | GIVE) && line.readers == 0 && line.writers == 0 {
                line.data = None;
            }
            if file.kind == LIST {
                (*addr_of_mut!(WATCHED))[file.pipe as usize % LISTS] = (false, [None; ITEMS]);
            }
            file.kind = FREE;
            changed();
        }
        Ok(())
    }

    /// This is a copy of a program. Both use the same open files from now on.
    pub unsafe fn share(&mut self) {
        for handle in 0..HANDLES {
            if let Ok(file) = self.file(handle) {
                file.users = file.users.wrapping_add(1);
            }
        }
    }

    pub unsafe fn close_all(&mut self) {
        for handle in 0..HANDLES {
            let _ = self.close(handle);
        }
    }

    /// Give the open files to the program that takes the place of this one.
    pub unsafe fn hand_over(&mut self, next: &mut State) {
        for handle in 0..HANDLES {
            if self.closing.wrapping_shr(handle as u32) & 1 != 0 {
                let _ = self.close(handle);
            }
        }
        next.files = core::mem::replace(&mut self.files, [0; HANDLES]);
    }

    /// A handle that waits for others.
    pub unsafe fn watch(&mut self) -> Result<usize, Problem> {
        let lists = &mut *addr_of_mut!(WATCHED);
        let index = lists.iter().position(|(used, _)| !used).ok_or(TooMany)?;
        lists.get_mut(index).ok_or(TooMany)?.0 = true;
        let handle = self.keep(Open { pipe: index as u8, ..Open::new(LIST, false) }, 0);
        if handle.is_err() {
            lists.get_mut(index).ok_or(TooMany)?.0 = false;
        }
        handle
    }

    /// Reading and writing handle of a new pipe.
    pub unsafe fn connect(&mut self) -> Result<(usize, usize), Problem> {
        let lines = &mut *addr_of_mut!(LINES);
        let index = lines.iter().position(|line| line.data.is_none()).ok_or(TooMany)?;
        *lines.get_mut(index).ok_or(TooMany)? = Pipe { data: Some(Run::take(PIPE_BYTES).ok_or(Memory)?), first: 0, used: 0, readers: 1, writers: 1 };
        let end = |kind: u8| Open { pipe: index as u8, ..Open::new(kind, kind == GIVE) };
        let take = self.keep(end(TAKE), 0).inspect_err(|_| pipe(index as u8).data = None)?;
        match self.keep(end(GIVE), 0) {
            Ok(give) => Ok((take, give)),
            Err(problem) => {
                pipe(index as u8).writers = 0;
                self.close(take)?;
                Err(problem)
            }
        }
    }

    /// Give a new program its first handles. Text goes into it from the program
    /// before, from the shell or from the keyboard, and out in the same way.
    pub unsafe fn connect_first(&mut self, before: Option<&mut State>, feed: bool, catch: bool) -> Result<(), Problem> {
        match before {
            Some(before) => {
                // The new pipe has the first two handles of an empty table.
                self.connect()?;
                core::mem::swap(&mut self.files[1], &mut before.files[1]);
                self.close(1)?;
            }
            None => {
                self.keep(Open::new(if feed { FEED } else { KEYS }, !feed), 0)?;
            }
        }
        self.keep(Open::new(if catch { CATCH } else { SCREEN }, true), 1)?;
        self.keep(Open::new(SCREEN, true), 2)?;
        Ok(())
    }

    pub fn file(&mut self, handle: usize) -> Result<&'static mut Open, Problem> {
        let index = usize::from(self.files.get(handle).copied().unwrap_or(0));
        // Kernel calls do not overlap, so nobody else holds this entry.
        unsafe { (*addr_of_mut!(OPEN)).get_mut(index.wrapping_sub(1)).ok_or(NotOpen) }
    }

    pub unsafe fn open(&mut self, folder: &Path, name: &[u8], wish: Wish) -> Result<usize, Problem> {
        let mut open = Open { append: wish.append, ..Open::new(NOTHING, wish.write) };
        if let Some(handle) = facts::handle(name) {
            return self.double(handle, None, 0);
        }
        match name {
            b"/dev/null" => {}
            b"/dev/tty" | b"/dev/console" => open.kind = SCREEN,
            b"/dev/zero" => open.kind = ZEROS,
            b"/dev/random" | b"/dev/urandom" => open.kind = CHANCE,
            _ => {
                open.path = self.locate(folder, name, true)?;
                let node = match look(&open.path) {
                    Ok(_) if wish.create && wish.fresh => return Err(Exists),
                    Ok(node) if node.folder && wish.write => return Err(IsFolder),
                    Ok(node) => node,
                    Err(Absent) if wish.create => {
                        home::volume().write(inside(&open.path)?, b"", true)?;
                        look(&open.path)?
                    }
                    Err(problem) => return Err(problem),
                };
                if wish.empty && wish.write && node.size != 0 {
                    home::volume().write(inside(&open.path)?, b"", false)?;
                }
                open.kind = if node.folder { FOLDER } else if open.path.in_home() { FILE } else { FACT };
            }
        }
        self.keep(open, 0)
    }

    /// Read from a file at a place, or from its own position.
    pub unsafe fn get(&mut self, handle: usize, to: usize, size: usize, at: Option<u64>) -> Result<Outcome, Problem> {
        let file = *self.file(handle)?;
        let size = size.min(ONCE);
        match file.kind {
            KEYS | SCREEN => return self.keys(to, size, file.hasty),
            NOTHING | CATCH => return Ok(Outcome::Done(0)),
            FOLDER => return Err(IsFolder),
            GIVE => return Err(NotOpen),
            LIST => return Err(Invalid),
            COUNTER => {
                if file.at == 0 {
                    return if file.hasty { Err(Again) } else { Ok(Outcome::Again(Wait::Change(CHANGES, false))) };
                }
                self.write(to, &file.at.to_le_bytes()).ok_or(Address)?;
                self.file(handle)?.at = 0;
                changed();
                return Ok(Outcome::Done(8));
            }
            FACT => {
                let text = facts::text(&file.path).ok_or(Memory)?;
                let from = at.unwrap_or(file.at) as usize;
                let rest = text.bytes().get(from..).unwrap_or_default();
                let part = rest.get(..size.min(rest.len())).unwrap_or_default();
                self.write(to, part).ok_or(Address)?;
                if at.is_none() {
                    self.file(handle)?.at = from.wrapping_add(part.len()) as u64;
                }
                return Ok(Outcome::Done(part.len()));
            }
            ZEROS | CHANCE => {
                let filled = self.fill(to, size, WRITE, |_, part| {
                    for byte in part {
                        *byte = if file.kind == ZEROS { 0 } else { crate::linux::chance()? as u8 };
                    }
                    Some(())
                });
                return filled.map(|()| Outcome::Done(size)).ok_or(Broken);
            }
            FEED => {
                let rest = (*addr_of_mut!(INPUT)).bytes().get(file.at as usize..).unwrap_or_default();
                let part = rest.get(..size.min(rest.len())).unwrap_or_default();
                self.write(to, part).ok_or(Address)?;
                self.file(handle)?.at = file.at.wrapping_add(part.len() as u64);
                return Ok(Outcome::Done(part.len()));
            }
            TAKE => {
                let line = pipe(file.pipe);
                if line.used == 0 && line.writers != 0 && size != 0 {
                    return if file.hasty { Err(Again) } else { Ok(Outcome::Again(Wait::Take(file.pipe))) };
                }
                let held = line.data.as_ref().and_then(|run| run.view().get(line.first..line.first.wrapping_add(line.used))).unwrap_or_default();
                let part = held.get(..size.min(held.len())).unwrap_or_default();
                self.write(to, part).ok_or(Address)?;
                line.first = line.first.wrapping_add(part.len());
                line.used = line.used.wrapping_sub(part.len());
                changed();
                return Ok(Outcome::Done(part.len()));
            }
            _ => {}
        }
        let node = look(&file.path)?;
        let from = at.unwrap_or(file.at);
        let size = node.size.saturating_sub(from).min(size as u64) as usize;
        let filled = self.fill(to, size, WRITE, |done, part| {
            home::volume().read(&node, from.wrapping_add(done as u64), part).ok().map(|_| ())
        });
        filled.ok_or(Address)?;
        if at.is_none() {
            self.file(handle)?.at = from.wrapping_add(size as u64);
        }
        Ok(Outcome::Done(size))
    }

    /// Write to a file at a place, or at its own position.
    pub unsafe fn put(&mut self, handle: usize, from: usize, size: usize, place: Option<u64>) -> Result<Outcome, Problem> {
        let file = *self.file(handle)?;
        let size = size.min(ONCE);
        match file.kind {
            KEYS | SCREEN => return self.show(from, size).map(|()| Outcome::Done(size)).ok_or(Address),
            NOTHING | ZEROS | CHANCE => return Ok(Outcome::Done(size)),
            _ if !file.writable => return Err(NotOpen),
            GIVE => return self.send(&file, from, size),
            COUNTER => {
                let more = self.word(from).ok_or(Address)? as u64;
                self.file(handle)?.at = file.at.checked_add(more).ok_or(Again)?;
                changed();
                return Ok(Outcome::Done(8));
            }
            CATCH => {
                let taken = self.pieces(from, size, READ, |page, _, part| {
                    (*addr_of_mut!(OUTPUT)).add(core::slice::from_raw_parts(page, part))
                });
                return taken.map(|()| Outcome::Done(size)).ok_or(Full);
            }
            _ => {}
        }
        if size == 0 {
            return Ok(Outcome::Done(0));
        }
        let held = &mut *addr_of_mut!(HELD);
        if core::mem::take(&mut held.failed) {
            return Err(Full);
        }
        let same = held.used != 0 && held.path == file.path;
        let at = match place {
            Some(place) => place,
            None if file.append => if same { held.size } else { look(&file.path)?.size },
            None => file.at,
        };
        let mut done = 0usize;
        while done < size {
            let next = at.wrapping_add(done as u64);
            let follows = held.used != 0 && held.path == file.path && next == held.at.wrapping_add(held.used as u64);
            if !follows || held.used >= HELD_MOST {
                // Begin anew. What was held before goes to the volume now.
                let node = look(&file.path)?;
                let volume = home::volume();
                if !volume.writable() {
                    return Err(ReadOnly);
                }
                if volume.space().free < 1024 {
                    return Err(Full);
                }
                if held.data.is_none() {
                    held.data = Some(Run::take(HELD_MOST).ok_or(Memory)?);
                }
                (held.path, held.at, held.size) = (file.path, next, node.size);
            }
            let part = size.wrapping_sub(done).min(HELD_MOST.wrapping_sub(held.used));
            let room = held.data.as_mut().and_then(|run| run.bytes().get_mut(held.used..)?.get_mut(..part)).ok_or(Memory)?;
            self.read(from.wrapping_add(done), room).ok_or(Address)?;
            held.used = held.used.wrapping_add(part);
            done = done.wrapping_add(part);
            held.size = held.size.max(next.wrapping_add(part as u64));
        }
        if place.is_none() {
            self.file(handle)?.at = at.wrapping_add(size as u64);
        }
        Ok(Outcome::Done(size))
    }

    /// Put bytes into a pipe. Small pieces go in whole or wait for room.
    unsafe fn send(&mut self, file: &Open, from: usize, size: usize) -> Result<Outcome, Problem> {
        let line = pipe(file.pipe);
        if line.readers == 0 {
            return Err(Pipe);
        }
        let room = PIPE_BYTES.wrapping_sub(line.used);
        if room < size.min(4096) {
            return if file.hasty { Err(Again) } else { Ok(Outcome::Again(Wait::Give(file.pipe))) };
        }
        let size = size.min(room);
        let data = line.data.as_mut().ok_or(Broken)?.bytes();
        if line.first.wrapping_add(line.used).wrapping_add(size) > data.len() {
            core::ptr::copy(data.as_ptr().add(line.first), data.as_mut_ptr(), line.used);
            line.first = 0;
        }
        let place = line.first.wrapping_add(line.used);
        self.read(from, data.get_mut(place..place.wrapping_add(size)).ok_or(Broken)?).ok_or(Address)?;
        line.used = line.used.wrapping_add(size);
        changed();
        Ok(Outcome::Done(size))
    }

    /// Cut a file off or let it grow with zeros.
    pub unsafe fn resize(&mut self, path: &Path, size: u64) -> Result<(), Problem> {
        let node = look(path)?;
        let name = inside(path)?;
        if size > node.size {
            home::volume().patch(name, Some(size.wrapping_sub(1)), &[0])?;
        } else if size < node.size {
            let mut data = Run::take(size as usize).ok_or(Memory)?;
            let data = data.bytes().get_mut(..size as usize).ok_or(Memory)?;
            home::volume().read(&node, 0, data)?;
            home::volume().write(name, data, false)?;
        }
        Ok(())
    }

    pub unsafe fn seek(&mut self, handle: usize, offset: isize, from: usize) -> Result<usize, Problem> {
        let file = *self.file(handle)?;
        if matches!(file.kind, KEYS | SCREEN | TAKE | GIVE | FEED | CATCH | COUNTER | LIST) {
            return Err(Seek);
        }
        let base = match from {
            0 => 0,
            1 => file.at,
            2 if file.kind == FILE => look(&file.path)?.size,
            2 => 0,
            _ => return Err(Invalid),
        };
        let at = (base as isize).checked_add(offset).filter(|at| *at >= 0).ok_or(Invalid)?;
        self.file(handle)?.at = at as u64;
        Ok(at as usize)
    }

    // --- Terminal --------------------------------------------------------

    /// Print bytes of the program. The display takes them with the colors and
    /// the movements that the program asks of a terminal. The serial line gets
    /// the text alone.
    unsafe fn show(&mut self, from: usize, size: usize) -> Option<()> {
        let terminal = &mut *addr_of_mut!(TERMINAL);
        let returns = terminal.mode[4] & 5 == 5;
        self.pieces(from, size, READ, |page, _, part| {
            let bytes = core::slice::from_raw_parts(page, part);
            crate::console::program(bytes, returns);
            // Text between sequences goes out in pieces, not byte by byte.
            let mut text = [0u8; 128];
            let mut used = 0usize;
            for &byte in bytes {
                // Bytes above 127 pass as they are, whatever letters they make.
                terminal.plain.feed(char::from(byte), &mut |command| {
                    let Command::Text(ch) = command else { return };
                    let control = [ch as u8];
                    for byte in match ch {
                        '\x07' => b"".as_slice(),
                        '\n' if returns => b"\r\n",
                        '\0'..='\x1f' => control.as_slice(),
                        // A sign that the program drew with a letter stays that letter.
                        _ => core::slice::from_ref(&byte),
                    } {
                        if let Some(slot) = text.get_mut(used) {
                            *slot = *byte;
                            used = used.wrapping_add(1);
                        }
                    }
                });
                if used.wrapping_add(2) > text.len() {
                    log(text.get(..core::mem::take(&mut used)).unwrap_or_default());
                }
            }
            log(text.get(..used).unwrap_or_default());
            Some(())
        })
    }

    /// Read one line from the keyboard, or single keys if the program asked for
    /// them, as a terminal delivers them.
    unsafe fn keys(&mut self, to: usize, size: usize, hasty: bool) -> Result<Outcome, Problem> {
        let terminal = &mut *addr_of_mut!(TERMINAL);
        // The keyboard belongs to one job at a time. A program of another one
        // halts until it gets the keyboard, unless it refuses to.
        if self.job != terminal.front || self.aside != 0 {
            if self.handlers.get(crate::signal::KEYBOARD - 1).is_some_and(|handler| handler.address == 1) {
                return Err(Broken);
            }
            crate::schedule::send_job(self.job, crate::signal::KEYBOARD);
            return Ok(Outcome::Again(Wait::Keys));
        }
        let lines = terminal.lines();
        while !terminal.complete {
            let Some(event) = input::next() else {
                if !lines && (terminal.typed != 0 || terminal.mode[23] == 0) {
                    break;
                }
                return if hasty { Err(Again) } else { Ok(Outcome::Again(Wait::Keys)) };
            };
            let bytes = (event as u32).to_le_bytes();
            let length = bytes.iter().position(|&b| b == 0).unwrap_or(4);
            // Marks and keys that are no letters have numbers from 256 to 1023.
            let letter = bytes.get(..length).filter(|_| matches!(event, 32..=126 | 128..=255 | 1024..));
            let other = if event & !0xff == input::OTHER as usize { crate::term::key(event as u8, crate::console::arrows()) } else { b"" };
            if matches!(event, 3 | 28) && terminal.interrupts() || event == 26 && terminal.pauses() {
                print(match event {
                    3 => b"^C\r\n".as_slice(),
                    26 => b"^Z\r\n",
                    _ => b"^\\\r\n",
                });
                (terminal.typed, terminal.taken) = (0, 0);
                crate::schedule::interrupt(event);
                return Ok(Outcome::Again(Wait::Keys));
            }
            if !lines {
                let code = event as u8;
                terminal.push(match event {
                    _ if letter.is_some() => letter.unwrap_or_default(),
                    // Cursor keys and their neighbors, as a terminal sends them.
                    _ if !other.is_empty() => other,
                    13 if terminal.mode[1] & 1 != 0 => b"\n",
                    0..=31 | 127 => core::slice::from_ref(&code),
                    _ => b"",
                });
                if terminal.typed > 512 {
                    break;
                }
                continue;
            }
            match event {
                4 => terminal.complete = true,
                13 => {
                    terminal.echo(b"\r\n");
                    terminal.push(b"\n");
                    terminal.complete = true;
                }
                8 => {
                    while terminal.typed != 0 {
                        terminal.typed = terminal.typed.wrapping_sub(1);
                        if terminal.line.get(terminal.typed).is_none_or(|byte| byte & 0xc0 != 0x80) {
                            terminal.echo(b"\x08 \x08");
                            break;
                        }
                    }
                }
                _ => {
                    let letter = letter.unwrap_or_default();
                    if terminal.typed.wrapping_add(8) < terminal.line.len() {
                        terminal.push(letter);
                        terminal.echo(letter);
                    }
                }
            }
        }
        let rest = terminal.line.get(terminal.taken..terminal.typed).unwrap_or_default();
        let part = rest.get(..rest.len().min(size)).unwrap_or_default();
        self.write(to, part).ok_or(Address)?;
        terminal.taken = terminal.taken.wrapping_add(part.len());
        let done = part.len();
        if terminal.taken >= terminal.typed {
            (terminal.typed, terminal.taken, terminal.complete) = (0, 0, false);
        }
        Ok(Outcome::Done(done))
    }

    /// What a program could do with a file right now: 1 to read, 4 to write,
    /// 16 if the other end is gone.
    pub unsafe fn ready(&mut self, handle: usize) -> Result<usize, Problem> {
        let file = *self.file(handle)?;
        let line = pipe(file.pipe);
        Ok(match file.kind {
            KEYS | SCREEN => 4 | (*addr_of_mut!(TERMINAL)).ready() as usize,
            TAKE => (line.used != 0) as usize | if line.writers == 0 { 16 } else { 0 },
            GIVE => if line.readers == 0 { 20 } else if roomy(file.pipe) { 4 } else { 0 },
            COUNTER => 4 | (file.at != 0) as usize,
            LIST => 0,
            _ => 5,
        })
    }
}

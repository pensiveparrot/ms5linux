//! Open files, the terminal and folders of a foreign program.
use crate::{
    foreign::{Outcome, State, HANDLES, WRITE},
    frames::Run,
    home, input,
    path::Path,
    serial::print,
    vfs::HOME,
    volume::{Error, Node},
};

pub const FREE: u8 = 0;
pub const KEYS: u8 = 1;
pub const SCREEN: u8 = 2;
pub const FILE: u8 = 3;
pub const FOLDER: u8 = 4;
pub const NOTHING: u8 = 5;

#[derive(Clone, Copy)]
pub struct Open {
    pub kind: u8,
    pub writable: bool,
    pub append: bool,
    pub at: u64,
    pub path: Path,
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
    Ok(home::volume().stat(inside(path)?)?)
}

impl State {
    pub fn locate(&self, name: &[u8]) -> Result<Path, Problem> {
        if name.is_empty() {
            return Err(Absent);
        }
        Path::resolve(&self.folder, name).ok_or(LongName)
    }

    pub fn file(&mut self, handle: usize) -> Result<&mut Open, Problem> {
        self.files.get_mut(handle).filter(|file| file.kind != FREE).ok_or(NotOpen)
    }

    pub unsafe fn open(&mut self, name: &[u8], wish: Wish) -> Result<usize, Problem> {
        let mut open = Open { kind: NOTHING, writable: wish.write, append: wish.append, at: 0, path: self.folder };
        match name {
            b"/dev/null" => {}
            b"/dev/tty" => open.kind = SCREEN,
            _ => {
                open.path = self.locate(name)?;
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
                open.kind = if node.folder { FOLDER } else { FILE };
            }
        }
        for index in 3..HANDLES {
            if let Some(slot) = self.files.get_mut(index).filter(|file| file.kind == FREE) {
                *slot = open;
                return Ok(index);
            }
        }
        Err(TooMany)
    }

    /// Read from a file at a place, or from its own position.
    pub unsafe fn get(&mut self, handle: usize, to: usize, size: usize, at: Option<u64>) -> Result<Outcome, Problem> {
        let file = *self.file(handle)?;
        match file.kind {
            KEYS | SCREEN => return self.keys(to, size),
            NOTHING => return Ok(Outcome::Done(0)),
            FOLDER => return Err(IsFolder),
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
    pub unsafe fn put(&mut self, handle: usize, from: usize, size: usize, place: Option<u64>) -> Result<usize, Problem> {
        let file = *self.file(handle)?;
        match file.kind {
            KEYS | SCREEN => return self.show(from, size).map(|()| size).ok_or(Address),
            NOTHING => return Ok(size),
            _ if !file.writable => return Err(NotOpen),
            _ => {}
        }
        // One write is one change on the disk, whatever its size.
        let size = size.min(1 << 20);
        if size == 0 {
            return Ok(0);
        }
        let mut data = Run::take(size).ok_or(Memory)?;
        let data = data.bytes().get_mut(..size).ok_or(Memory)?;
        self.read(from, data).ok_or(Address)?;
        let at = if let Some(place) = place { place } else if file.append { look(&file.path)?.size } else { file.at };
        home::volume().patch(inside(&file.path)?, Some(at), data)?;
        if place.is_none() {
            self.file(handle)?.at = at.wrapping_add(size as u64);
        }
        Ok(size)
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
        let base = match from {
            0 => 0,
            1 => file.at,
            2 if file.kind == FILE => look(&file.path)?.size,
            _ => return Err(Invalid),
        };
        if matches!(file.kind, KEYS | SCREEN) {
            return Err(Seek);
        }
        let at = (base as isize).checked_add(offset).filter(|at| *at >= 0).ok_or(Invalid)?;
        self.file(handle)?.at = at as u64;
        Ok(at as usize)
    }

    // --- Terminal --------------------------------------------------------

    /// Print bytes of the program. Colors and cursor movement are left out.
    unsafe fn show(&mut self, from: usize, size: usize) -> Option<()> {
        let mut done = 0;
        while done < size {
            let mut data = [0u8; 128];
            let part = size.wrapping_sub(done).min(data.len());
            let data = data.get_mut(..part)?;
            self.read(from.checked_add(done)?, data)?;
            for &byte in &*data {
                match (self.escape, byte) {
                    (0, 27) => self.escape = 1,
                    (0, b'\n') => print(b"\r\n"),
                    (0, 7) => {}
                    (0, _) => print(&[byte]),
                    (1, b'[') => self.escape = 2,
                    (1, _) | (_, 0x40..=0x7e) => self.escape = 0,
                    _ => {}
                }
            }
            done = done.wrapping_add(part);
        }
        Some(())
    }

    /// Read one line from the keyboard, as a terminal delivers it.
    unsafe fn keys(&mut self, to: usize, size: usize) -> Result<Outcome, Problem> {
        while !self.complete {
            let Some(event) = input::next() else {
                self.reading = true;
                return Ok(Outcome::Again);
            };
            match event {
                3 => {
                    print(b"^C\r\n");
                    return Ok(Outcome::Exit(130));
                }
                4 => self.complete = true,
                13 => {
                    print(b"\r\n");
                    self.push(b'\n');
                    self.complete = true;
                }
                8 => {
                    while self.typed != 0 {
                        self.typed = self.typed.wrapping_sub(1);
                        if self.line.get(self.typed).is_none_or(|byte| byte & 0xc0 != 0x80) {
                            print(b"\x08 \x08");
                            break;
                        }
                    }
                }
                32..=126 | 128.. if event != 260 => {
                    let bytes = (event as u32).to_le_bytes();
                    let length = bytes.iter().position(|&b| b == 0).unwrap_or(4);
                    let bytes = bytes.get(..length).unwrap_or_default();
                    if self.typed.wrapping_add(8) < self.line.len() && (event < 256 || length > 1) {
                        bytes.iter().for_each(|&byte| self.push(byte));
                        print(bytes);
                    }
                }
                _ => {}
            }
        }
        let rest = self.line.get(self.taken..self.typed).unwrap_or_default();
        let size = rest.len().min(size);
        let mut copy = [0u8; 512];
        copy.iter_mut().zip(rest).for_each(|(slot, byte)| *slot = *byte);
        self.write(to, copy.get(..size).unwrap_or_default()).ok_or(Address)?;
        self.taken = self.taken.wrapping_add(size);
        if self.taken >= self.typed {
            (self.typed, self.taken, self.complete) = (0, 0, false);
        }
        Ok(Outcome::Done(size))
    }

    fn push(&mut self, byte: u8) {
        if let Some(slot) = self.line.get_mut(self.typed) {
            *slot = byte;
            self.typed = self.typed.wrapping_add(1);
        }
    }

    /// Is there something to read without waiting?
    pub unsafe fn waiting(&self) -> bool {
        self.complete || input::pending()
    }
}

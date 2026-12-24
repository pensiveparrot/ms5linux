//! Calls and shared layout between the kernel and the ring-3 desktop.
//! Both sides compile this file. Requests live in the exchange block at the
//! start of the desktop's private arena. File contents and listings use a
//! range further into the same arena, which the kernel checks on every call.
use crate::path::Path;

/// Base of the 1 GiB region that holds every mapping of the desktop task.
pub const REGION: usize = 1 << 32;
pub const IMAGE: usize = REGION + 0x1000_0000;
pub const STACK_TOP: usize = REGION + 0x2000_0000;
pub const STACK_PAGES: usize = 64;
pub const ARENA: usize = REGION + 0x3000_0000;
/// The back buffer follows the exchange block, one u32 per pixel, no padding.
pub const PIXELS: usize = ARENA + 0x20000;

/// Storage after the pixel layers: glyphs and pictures, then file contents.
pub const DRAWING: usize = 8 << 20;
pub const DOCUMENTS: usize = 28 << 20;

/// Call numbers. The shell and the catalog programs cannot use them.
pub const WAIT: usize = 64; // (ticks | WATCH_CONSOLE) -> WAKE_* bits, zero after a sleep
pub const EVENT: usize = 65; // () -> packed event, zero when the queue is empty
pub const PRESENT: usize = 66; // (x | y<<16 | w<<32 | h<<48) copies a rectangle
pub const INFO: usize = 67; // () fills Exchange::info
pub const CONSOLE: usize = 68; // () fills the console state, cells and looks
pub const RESIZE: usize = 69; // (columns | rows<<16)
pub const KEY: usize = 70; // (code) queues one shell input event
pub const FILES: usize = 71; // () fills both file tables
pub const SAVE: usize = 72; // (length | CREATE) writes Exchange::record
pub const DELETE: usize = 73; // () removes the file named by record[..16]
pub const RENAME: usize = 74; // () renames record[..16] to record[16..32]
pub const EXIT: usize = 75; // (POWER_OFF or TO_CONSOLE)
pub const LOG: usize = 76; // (length) writes Exchange::record to COM1 only
pub const LAYOUT: usize = 77; // (0..=4) selects a keyboard layout
pub const TICKS: usize = 78; // () -> timer interrupts since boot
pub const TREE: usize = 79; // (operation | flags) runs Exchange::request on the file tree
pub const OPENED: usize = 80; // () moves the path of an OPEN event into Exchange::request
pub const TASKS: usize = 81; // () fills Exchange::tasks -> number of programs
pub const END: usize = 82; // (number) ends that program
pub const VIEW: usize = 83; // (rows) shows the console so many rows back

pub const WATCH_CONSOLE: usize = 1 << 32;
pub const WAKE_INPUT: usize = 1;
pub const WAKE_CONSOLE: usize = 2;
pub const CREATE: usize = 1 << 16;
pub const POWER_OFF: usize = 0;
pub const TO_CONSOLE: usize = 1;

/// Results of the file calls.
pub const OK: usize = 0;
pub const BAD_NAME: usize = 1;
pub const EXISTS: usize = 2;
pub const ABSENT: usize = 3;
pub const FULL: usize = 4;
pub const BAD_TEXT: usize = 5;
pub const NOT_FOLDER: usize = 6;
pub const IS_FOLDER: usize = 7;
pub const NOT_EMPTY: usize = 8;
/// The destination lies inside the folder being moved or copied.
pub const INSIDE: usize = 9;
pub const LONG_PATH: usize = 10;
pub const TOO_LARGE: usize = 11;
pub const READ_ONLY: usize = 12;
pub const DAMAGED: usize = 13;
pub const NO_MEMORY: usize = 14;
/// Someone saved the file after the caller read it.
pub const CHANGED: usize = 15;
/// Only settings can live here, and no folders.
pub const SETTINGS_ONLY: usize = 16;
pub const NO_VOLUME: usize = 17;
pub const DENIED: usize = usize::MAX;

/// Operations on the file tree.
pub const LIST: usize = 1; // items of the folder `path` into the buffer
pub const STAT: usize = 2; // describes `path`
pub const READ: usize = 3; // part of the file `path` from `offset`
pub const WRITE: usize = 4; // saves the buffer as `path`, atomically
pub const FOLDER: usize = 5; // creates the folder `path`
pub const REMOVE: usize = 6; // deletes `path` and everything inside for good
pub const MOVE: usize = 7; // `path` to `other`
pub const COPY: usize = 8; // `path` to `other`
pub const TRASH: usize = 9; // moves `path` to the trash
pub const RESTORE: usize = 10; // returns the trash item `path`, its place in `other`
pub const SPACE: usize = 11; // capacity and health of the home volume
pub const FIND: usize = 12; // items below `path` that match the name in `other`
pub const CHECK: usize = 13; // reads everything and counts damaged items
/// WRITE only replaces the file while its tag still equals `tag`.
pub const MATCH: usize = 1 << 17;
/// MOVE and COPY may take the place of a file.
pub const REPLACE: usize = 1 << 18;
/// MOVE and COPY pick a free name if the wanted one is taken.
pub const KEEP_BOTH: usize = 1 << 19;
/// FIND also looks inside files.
pub const CONTENTS: usize = 1 << 20;

/// Event kinds in the low byte. Keys: scan code in bits 8..16, KEY_EXTENDED,
/// and the shell input code in the high half. Pointer: buttons in bits 8..16,
/// signed wheel in 16..24 and two signed 16-bit deltas or absolute positions.
pub const KEY_DOWN: u64 = 1;
pub const KEY_UP: u64 = 2;
pub const POINTER: u64 = 3;
pub const POINTER_AT: u64 = 4;
/// The shell asked to show a file or folder. OPENED returns its path.
pub const OPEN: u64 = 5;
pub const KEY_EXTENDED: u64 = 1 << 16;

pub const FILE_COUNT: usize = 32;
pub const NAME_BYTES: usize = 16;
pub const TEXT_BYTES: usize = 240;
pub const CELL_STRIDE: usize = 160;
pub const CELL_ROWS: usize = 80;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Info {
    pub width: u32,
    pub height: u32,
    pub live: u32,
    pub layout: u32,
    pub ticks: u64,
    pub cycles: u64,
    pub idle_cycles: u64,
    /// Seconds, minutes, hours, day, month in ascending bytes, then the year.
    pub clock: u64,
    pub free_frames: u64,
    pub total_frames: u64,
    pub arena_bytes: u64,
    pub keyboard_irqs: u32,
    pub pointer_irqs: u32,
    pub serial_irqs: u32,
    pub storage_irqs: u32,
    pub lost_events: u32,
    pub children: u32,
    pub pointer: u32, // 0 absent, 1 PS/2, 2 PS/2 with wheel, 3 absolute
    pub reserved: u32,
    /// Changes whenever anything under /home changes. Zero without a volume.
    pub home: u64,
}

pub const TASK_COUNT: usize = 24;

/// A program of another system that runs now.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Task {
    /// Zero marks an unused entry.
    pub number: u32,
    pub parent: u32,
    pub threads: u32,
    /// Zero while it waits for something, one while one of its threads works,
    /// two while it is paused.
    pub busy: u32,
    pub bytes: u64,
    pub name: [u8; 32],
}
pub const NO_TASK: Task = Task { number: 0, parent: 0, threads: 0, busy: 0, bytes: 0, name: [0; 32] };

#[repr(C)]
#[derive(Clone, Copy)]
pub struct File {
    pub name: [u8; NAME_BYTES],
    pub text: [u8; TEXT_BYTES],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Console {
    pub cols: u32,
    pub rows: u32,
    pub x: u32,
    pub y: u32,
    pub scale: u32,
    pub contrast: u32,
    pub changes: u32,
    pub flags: u32,
    /// How many rows the view is moved back, and how many rows scrolled away.
    pub back: u32,
    pub past: u32,
}

/// The events of the two cursor keys that the wheel presses for a program
/// which draws the whole window.
pub const ARROW_UP: u32 = 0x301;
pub const ARROW_DOWN: u32 = 0x302;

/// Bits of Console::flags. A program hides the cursor, or it draws the whole
/// screen itself and no row is tinted by how it begins.
pub const CURSOR_HIDDEN: u32 = 1;
pub const WHOLE_SCREEN: u32 = 2;

/// Bits of a look: the number of the ink, bold and underlined letters, and
/// the number of the paper. Zero is the usual color, 1 to 16 are the sixteen
/// colors of a terminal, and 17 is the usual color of the other side.
pub const LOOK_COLOR: u16 = 0x1f;
pub const LOOK_BOLD: u16 = 0x40;
pub const LOOK_UNDERLINED: u16 = 0x80;
pub const LOOK_SWAPPED: u16 = 17;

/// Kinds of items in the file tree.
pub const FILE: u32 = 1;
pub const DIRECTORY: u32 = 2;
/// A settings file on the system volume.
pub const SETTING: u32 = 3;

/// One operation on the file tree. The kernel fills the fields below `offset`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Request {
    pub path: Path,
    pub other: Path,
    /// Range inside the arena for contents and listings.
    pub buffer: u64,
    pub length: u64,
    /// Where to read from, or used bytes after SPACE.
    pub offset: u64,
    /// Bytes of a file, bytes stored in the buffer, or capacity in bytes.
    pub size: u64,
    /// Bytes of everything inside a folder, or free bytes.
    pub total: u64,
    /// Seconds since 1970 on the computer's clock.
    pub modified: u64,
    pub tag: u64,
    pub count: u32,
    pub kind: u32,
    /// A listing did not fit, or the volume state for SPACE.
    pub flags: u32,
    pub reserved: u32,
}

pub const NO_REQUEST: Request = Request {
    path: Path::TOP, other: Path::TOP, buffer: 0, length: 0, offset: 0, size: 0, total: 0,
    modified: 0, tag: 0, count: 0, kind: 0, flags: 0, reserved: 0,
};

/// Values of Request::flags after SPACE.
pub const HEALTHY: u32 = 0;
pub const USED_OLDER: u32 = 1;
pub const HAS_DAMAGE: u32 = 2;
pub const STOPPED: u32 = 3;

/// One item of a listing. Its name and note follow, padded to eight bytes.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Item {
    /// Bytes of a file, or of everything inside a folder.
    pub size: u64,
    pub modified: u64,
    pub tag: u64,
    pub count: u32,
    pub kind: u32,
}
const ITEM: usize = 40;

impl Item {
    fn bytes(name: usize, note: usize) -> usize {
        ITEM.wrapping_add(name).wrapping_add(note).wrapping_add(7) & !7
    }

    /// Bytes used, or None if the buffer is too small.
    pub fn pack(&self, name: &[u8], note: &[u8], out: &mut [u8]) -> Option<usize> {
        let size = Self::bytes(name.len(), note.len());
        let out = out.get_mut(..size)?;
        let lengths = name.len() as u64 | (note.len() as u64) << 32;
        let header = [self.size, self.modified, self.tag, u64::from(self.count) | u64::from(self.kind) << 32, lengths];
        let bytes = header.iter().flat_map(|word| word.to_le_bytes());
        for (slot, byte) in out.iter_mut().zip(bytes.chain(name.iter().chain(note).copied()).chain([0; 7])) {
            *slot = byte;
        }
        Some(size)
    }

    /// Item, name, note and the remaining records.
    #[allow(dead_code)] // only the desktop reads records
    pub fn unpack(data: &[u8]) -> Option<(Self, &[u8], &[u8], &[u8])> {
        let word = |at: usize| data.get(at..).and_then(<[u8]>::first_chunk).map(|b| u64::from_le_bytes(*b));
        let (counts, lengths) = (word(24)?, word(32)?);
        let (name, note) = (lengths as u32 as usize, (lengths >> 32) as usize);
        let item = Self { size: word(0)?, modified: word(8)?, tag: word(16)?, count: counts as u32, kind: (counts >> 32) as u32 };
        let (text, after) = data.get(ITEM..)?.split_at_checked(name)?;
        Some((item, text, after.get(..note)?, data.get(Self::bytes(name, note)..)?))
    }
}

#[repr(C)]
pub struct Exchange {
    pub info: Info,
    pub console: Console,
    pub generation: u32,
    pub has_previous: u32,
    pub record: [u8; 256],
    pub request: Request,
    pub files: [File; FILE_COUNT],
    pub previous: [File; FILE_COUNT],
    pub cells: [u16; CELL_STRIDE * CELL_ROWS],
    /// Ink and paper of every cell, in the low and the high byte.
    pub looks: [u16; CELL_STRIDE * CELL_ROWS],
    pub tasks: [Task; TASK_COUNT],
}
const _: () = assert!(core::mem::size_of::<Exchange>() <= PIXELS - ARENA);

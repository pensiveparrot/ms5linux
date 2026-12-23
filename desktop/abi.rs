//! Calls and shared layout between the kernel and the ring-3 desktop.
//! Both sides compile this file. The desktop never passes pointers: every
//! buffer lives in the exchange block at the start of its private arena.

/// Base of the 1 GiB region that holds every mapping of the desktop task.
pub const REGION: usize = 1 << 32;
pub const IMAGE: usize = REGION + 0x1000_0000;
pub const STACK_TOP: usize = REGION + 0x2000_0000;
pub const STACK_PAGES: usize = 64;
pub const ARENA: usize = REGION + 0x3000_0000;
/// The back buffer follows the exchange block, one u32 per pixel, no padding.
pub const PIXELS: usize = ARENA + 0x10000;

/// Call numbers. The shell and the catalog programs cannot use them.
pub const WAIT: usize = 64; // (ticks | WATCH_CONSOLE) -> WAKE_* bits, zero after a sleep
pub const EVENT: usize = 65; // () -> packed event, zero when the queue is empty
pub const PRESENT: usize = 66; // (x | y<<16 | w<<32 | h<<48) copies a rectangle
pub const INFO: usize = 67; // () fills Exchange::info
pub const CONSOLE: usize = 68; // () fills the console state and cells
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
pub const DENIED: usize = usize::MAX;

/// Event kinds in the low byte. Keys: scan code in bits 8..16, KEY_EXTENDED,
/// and the shell input code in the high half. Pointer: buttons in bits 8..16,
/// signed wheel in 16..24 and two signed 16-bit deltas or absolute positions.
pub const KEY_DOWN: u64 = 1;
pub const KEY_UP: u64 = 2;
pub const POINTER: u64 = 3;
pub const POINTER_AT: u64 = 4;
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
}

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
    pub reserved: u32,
}

#[repr(C)]
pub struct Exchange {
    pub info: Info,
    pub console: Console,
    pub generation: u32,
    pub has_previous: u32,
    pub record: [u8; 256],
    pub files: [File; FILE_COUNT],
    pub previous: [File; FILE_COUNT],
    pub cells: [u16; CELL_STRIDE * CELL_ROWS],
}
const _: () = assert!(core::mem::size_of::<Exchange>() <= PIXELS - ARENA);

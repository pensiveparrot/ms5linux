//! Kernel side of the graphical desktop, a single ring-3 task.
//! It draws into a private back buffer. Only the kernel touches the
//! framebuffer, the shell console and files, and it checks every argument.
//! All entry points run with interrupts masked on the boot CPU.
use crate::{
    frames::{release, take_raw, Frame},
    fs::Root,
    keyboard::Layout,
    mouse::Motion,
    path::Path,
    schedule, serial,
};
use core::ptr::{addr_of_mut, copy_nonoverlapping};

#[path = "../desktop/abi.rs"]
pub mod abi;
use abi::Exchange;

// Setup media stay small and keep to the console.
#[cfg(not(any(installer, recovery)))]
const PROGRAM: &[u8] = include_bytes!("../build/desktop.bin");
#[cfg(any(installer, recovery))]
const PROGRAM: &[u8] = &[];

const NX: usize = 1 << 63;
const PAGE: usize = 4096;
const HEADER: usize = 80;

/// Owns every frame reachable below its directory for the 4 to 5 GiB region.
pub struct Space {
    root: Frame,
    _upper: Frame,
    directory: Frame,
    pub entry: usize,
}

impl Space {
    pub fn root(&self) -> usize {
        self.root.address()
    }

    unsafe fn map(&mut self, address: usize, access: usize) -> Option<usize> {
        let offset = address.checked_sub(abi::REGION).filter(|&n| n < 1 << 30)?;
        let slot = (self.directory.address() as *mut usize).add(offset >> 21);
        if *slot == 0 {
            *slot = take_raw()? | 7;
        }
        let leaf = ((*slot & !0xfff) as *mut usize).add((offset >> 12) & 511);
        if *leaf != 0 {
            return None;
        }
        let frame = take_raw()?;
        *leaf = frame | access;
        Some(frame)
    }

    /// An early return drops the unfinished space and frees what it mapped.
    unsafe fn load(pixels: usize) -> Option<Self> {
        let word = |at: usize| -> Option<usize> {
            let bytes = PROGRAM.get(at..at.checked_add(4)?)?;
            Some(u32::from_le_bytes(bytes.try_into().ok()?) as usize)
        };
        if PROGRAM.get(..8)? != b"MS5GUI01" {
            return None;
        }
        let mut space = Self {
            root: Frame::take()?,
            _upper: Frame::take()?,
            directory: Frame::take()?,
            entry: abi::IMAGE.checked_add(word(8)?)?,
        };
        let upper = space._upper.address() as *mut usize;
        *(space.root.address() as *mut usize) = upper as usize | 7;
        copy_nonoverlapping(crate::process::supervisor(), upper.cast::<u64>(), 4);
        *upper.add(4) = space.directory.address() | 7;

        let mut source = PROGRAM.get(HEADER..)?.chunks_exact(PAGE);
        for index in 0..word(12)?.min(4) {
            let at = index.checked_mul(16)?.checked_add(16)?;
            let [start, mapped, stored, kind] =
                [word(at)?, word(at.checked_add(4)?)?, word(at.checked_add(8)?)?, word(at.checked_add(12)?)?];
            // Writable pages never execute and code is never writable.
            let access = match kind {
                0 => 5 | NX,
                1 => 5,
                2 => 7 | NX,
                _ => return None,
            };
            if start % PAGE != 0 || start < PAGE || stored > mapped || mapped > 8192 {
                return None;
            }
            for page in 0..mapped {
                let address = abi::IMAGE.checked_add(start)?.checked_add(page.checked_mul(PAGE)?)?;
                let frame = space.map(address, access)?;
                if page < stored {
                    copy_nonoverlapping(source.next()?.as_ptr(), frame as *mut u8, PAGE);
                }
            }
        }
        // The page below the stack stays absent.
        for page in 1..=abi::STACK_PAGES {
            space.map(abi::STACK_TOP.checked_sub(page.checked_mul(PAGE)?)?, 7 | NX)?;
        }
        for page in 0..arena(pixels)?.div_ceil(PAGE) {
            space.map(abi::ARENA.checked_add(page.checked_mul(PAGE)?)?, 7 | NX)?;
        }
        Some(space)
    }
}

/// Exchange block, four screen-size layers, drawing storage and documents.
fn arena(pixels: usize) -> Option<usize> {
    pixels.checked_mul(16)?.checked_add(abi::PIXELS - abi::ARENA)?.checked_add(abi::DRAWING + abi::DOCUMENTS)
}

impl Drop for Space {
    // The scheduler has already switched away from this address space.
    fn drop(&mut self) {
        unsafe {
            let directory = self.directory.address() as *const usize;
            for slot in 0..512 {
                let table = *directory.add(slot) & !(NX | 0xfff);
                if table == 0 {
                    continue;
                }
                for index in 0..512 {
                    let frame = *(table as *const usize).add(index) & !(NX | 0xfff);
                    if frame != 0 {
                        release(frame);
                    }
                }
                release(table);
            }
        }
    }
}

const QUEUE: usize = 256;
struct Seat {
    events: [u64; QUEUE],
    head: usize,
    used: usize,
    lost: u32,
    /// Console revision most recently copied out by the desktop.
    seen: u32,
    /// Set while a terminal window wants to follow console output.
    watch: bool,
    size: (usize, usize),
}
/// Item that the shell asked to show, until the desktop fetches it.
static mut WANTED: Option<Path> = None;
static mut SEAT: Seat = Seat { events: [0; QUEUE], head: 0, used: 0, lost: 0, seen: 0, watch: false, size: (0, 0) };

pub unsafe fn active() -> bool {
    schedule::desktop_running()
}

unsafe fn push(event: u64) {
    let seat = &mut *addr_of_mut!(SEAT);
    let last = seat.head.wrapping_add(seat.used).wrapping_sub(1) % QUEUE;
    if seat.used != 0 {
        if let Some(previous) = seat.events.get_mut(last) {
            // Merge motion that arrives faster than frames. Never merge across
            // a button change or a wheel step.
            if event as u8 as u64 == abi::POINTER && *previous as u32 == event as u32 && event & 0xff0000 == 0 {
                let add = |shift: u32| {
                    let sum = ((*previous >> shift) as i16).saturating_add((event >> shift) as i16);
                    u64::from(sum as u16) << shift
                };
                *previous = u64::from(event as u32) | add(32) | add(48);
                return;
            }
            if event as u8 as u64 == abi::POINTER_AT && *previous as u32 == event as u32 && event & 0xff0000 == 0 {
                *previous = event;
                return;
            }
        }
    }
    if seat.used == QUEUE {
        // Drop the oldest entry. A key release or button state still arrives.
        seat.head = seat.head.wrapping_add(1) % QUEUE;
        seat.used = QUEUE - 1;
        seat.lost = seat.lost.saturating_add(1);
    }
    if let Some(slot) = seat.events.get_mut(seat.head.wrapping_add(seat.used) % QUEUE) {
        *slot = event;
    }
    seat.used = seat.used.wrapping_add(1);
}

pub unsafe fn pointer(motion: &Motion) {
    if active() {
        // With a host pointer the packet carries buttons, wheel and a wake-up.
        let (kind, x, y) = match crate::vmmdev::position() {
            Some((x, y)) => (abi::POINTER_AT, x, y),
            None => (abi::POINTER, motion.dx as u16, motion.dy as u16),
        };
        push(kind | u64::from(motion.buttons) << 8 | u64::from(motion.wheel as u8) << 16
            | u64::from(x) << 32 | u64::from(y) << 48);
    }
}

pub unsafe fn key(scan: u8, extended: bool, code: u32) {
    if scan == 0xe0 || scan == 0xe1 {
        return;
    }
    let kind = if scan & 0x80 == 0 { abi::KEY_DOWN } else { abi::KEY_UP };
    push(kind | u64::from(scan & 0x7f) << 8
        | if extended { abi::KEY_EXTENDED } else { 0 } | u64::from(code) << 32);
}

pub unsafe fn reveal(path: Path) {
    WANTED = Some(path);
    push(abi::OPEN);
}

/// Bits describing why the desktop should run now. Zero keeps it asleep.
pub unsafe fn wake() -> usize {
    let seat = &*addr_of_mut!(SEAT);
    let mut bits = 0;
    if seat.used != 0 {
        bits |= abi::WAKE_INPUT;
    }
    if seat.watch && seat.seen != crate::console::changes() {
        bits |= abi::WAKE_CONSOLE;
    }
    bits
}

pub unsafe fn start() {
    if active() {
        return serial::print(b"desktop already running\r\n");
    }
    if PROGRAM.is_empty() {
        return serial::print(b"error: this image has no desktop\r\n");
    }
    let Some((width, height)) = crate::console::size() else {
        return serial::print(b"error: desktop needs a framebuffer\r\n");
    };
    let Some(space) = Space::load(width.saturating_mul(height)) else {
        return serial::print(b"error: not enough free memory for the desktop\r\n");
    };
    *addr_of_mut!(SEAT) = Seat { events: [0; QUEUE], head: 0, used: 0, lost: 0, seen: 0, watch: false, size: (width, height) };
    serial::print(b"MS5 desktop=ring3 buffer=private\r\n");
    crate::console::attach(true);
    crate::vmmdev::track(crate::mouse::kind() != 0);
    schedule::start_desktop(space);
}

/// Called once the desktop task no longer owns CR3.
pub unsafe fn stopped(fault: usize) {
    crate::vmmdev::track(false);
    crate::console::attach(false);
    serial::print(match fault {
        0 => b"MS5 desktop closed. Type desktop or press F7 to reopen it.\r\n",
        6 => b"MS5 desktop stopped fault=6. Type desktop to restart it.\r\n",
        13 => b"MS5 desktop stopped fault=13. Type desktop to restart it.\r\n",
        _ => b"MS5 desktop stopped fault=14. Type desktop to restart it.\r\n",
    });
}

fn cycles() -> u64 {
    unsafe { core::arch::x86_64::_rdtsc() }
}

unsafe fn describe(info: &mut abi::Info) {
    let seat = &*addr_of_mut!(SEAT);
    let [keyboard, pointer, uart, lost] = crate::input::counters();
    *info = abi::Info {
        width: seat.size.0 as u32,
        height: seat.size.1 as u32,
        live: cfg!(live) as u32,
        layout: Layout::current().index(),
        ticks: crate::task::ticks(),
        cycles: cycles(),
        idle_cycles: schedule::idle_cycles(),
        clock: crate::clock::now(),
        free_frames: crate::frames::free() as u64,
        total_frames: crate::frames::total() as u64,
        arena_bytes: arena(seat_pixels()).unwrap_or(0) as u64,
        keyboard_irqs: keyboard,
        pointer_irqs: pointer,
        serial_irqs: uart,
        storage_irqs: crate::disk::completions(),
        lost_events: lost.saturating_add(seat.lost),
        children: schedule::children(),
        pointer: if crate::vmmdev::tracking() { 3 } else { crate::mouse::kind() },
        reserved: 0,
        home: crate::home::generation(),
    };
}

// The current CR3 maps the caller's arena for the whole call.
pub unsafe fn dispatch(root: &mut Root, op: usize, arg: usize) -> usize {
    let exchange = &mut *(abi::ARENA as *mut Exchange);
    match op {
        abi::WAIT => {
            (*addr_of_mut!(SEAT)).watch = arg & abi::WATCH_CONSOLE != 0;
            let bits = wake();
            let ticks = arg & (abi::WATCH_CONSOLE - 1);
            if bits == 0 && ticks != 0 {
                schedule::wait_desktop(ticks as u64);
            }
            bits
        }
        abi::EVENT => {
            let seat = &mut *addr_of_mut!(SEAT);
            if seat.used == 0 {
                return 0;
            }
            let event = seat.events.get(seat.head).copied().unwrap_or(0);
            seat.head = seat.head.wrapping_add(1) % QUEUE;
            seat.used = seat.used.wrapping_sub(1);
            event as usize
        }
        abi::TICKS => crate::task::ticks() as usize,
        abi::PRESENT => {
            let field = |shift: usize| (arg >> shift) & 0xffff;
            crate::console::present(abi::PIXELS as *const u32, field(0), field(16), field(32), field(48))
        }
        abi::INFO => {
            describe(&mut exchange.info);
            abi::OK
        }
        abi::CONSOLE => {
            let seat = &mut *addr_of_mut!(SEAT);
            seat.seen = crate::console::changes();
            crate::console::copy(&mut exchange.console, &mut exchange.cells, &mut exchange.looks);
            abi::OK
        }
        abi::RESIZE => {
            crate::console::resize(arg & 0xffff, arg >> 16);
            abi::OK
        }
        abi::KEY => {
            if u32::try_from(arg).is_ok_and(|code| crate::input::inject(code)) {
                // Whoever types wants to see where the letters go.
                crate::console::view(0);
                abi::OK
            } else {
                abi::DENIED
            }
        }
        abi::VIEW => {
            crate::console::view(arg);
            abi::OK
        }
        abi::FILES => {
            root.tables(exchange);
            abi::OK
        }
        abi::SAVE | abi::DELETE | abi::RENAME => {
            // Work on a copy so the checked bytes are the stored bytes.
            let record = exchange.record;
            root.update(op, arg, &record)
        }
        abi::EXIT => {
            if arg == abi::POWER_OFF {
                crate::task::power_off(root);
            } else if arg == abi::TO_CONSOLE {
                schedule::stop_desktop(0);
            }
            abi::DENIED
        }
        abi::LOG => match exchange.record.get(..arg) {
            Some(text) if !text.is_empty() && crate::text::valid(text) => {
                serial::log(b"MS5 desktop: ");
                serial::log(text);
                serial::log(b"\r\n");
                abi::OK
            }
            _ => abi::DENIED,
        },
        abi::LAYOUT => match Layout::from_index(arg) {
            Some(layout) => {
                layout.apply();
                abi::OK
            }
            None => abi::DENIED,
        },
        abi::TREE => {
            // Work on a copy, so the desktop cannot change a checked request.
            let mut request = exchange.request;
            let (start, length) = (request.buffer as usize, request.length as usize);
            let last = arena(seat_pixels()).and_then(|size| size.checked_add(abi::ARENA)).unwrap_or(0);
            let buffer = if length == 0 {
                &mut [][..]
            } else if start >= abi::PIXELS && start.checked_add(length).is_some_and(|end| end <= last) {
                core::slice::from_raw_parts_mut(start as *mut u8, length)
            } else {
                return abi::DENIED;
            };
            let result = root.tree().serve(arg, &mut request, buffer);
            exchange.request = request;
            result
        }
        abi::OPENED => match (*addr_of_mut!(WANTED)).take() {
            Some(path) => {
                exchange.request.path = path;
                abi::OK
            }
            None => abi::ABSENT,
        },
        abi::TASKS => {
            exchange.tasks = [abi::NO_TASK; abi::TASK_COUNT];
            schedule::tasks(&mut exchange.tasks)
        }
        abi::END => if schedule::end(arg) { abi::OK } else { abi::ABSENT },
        _ => abi::DENIED,
    }
}

unsafe fn seat_pixels() -> usize {
    let seat = &*addr_of_mut!(SEAT);
    seat.size.0.saturating_mul(seat.size.1)
}

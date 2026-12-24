//! VirtualBox x86-64 input. Producers and the consumer run on the boot CPU
//! with maskable interrupts off. No interrupt handler calls the console.
use crate::{desktop, keyboard, mouse, serial, term};
use core::ptr::addr_of_mut;

struct Queue {
    events: [u32; 512],
    decoder: crate::text::Decoder,
    escape: u8,
    head: u16,
    tail: u16,
    keyboard: u32,
    pointer: u32,
    uart: u32,
    lost: u32,
    /// Pages that the view of the console shall move to older rows, or back.
    turn: i8,
    /// Someone typed on the keyboard since the view was looked after.
    typed: bool,
}

const EMPTY: Queue = Queue {
    events: [0; 512],
    decoder: crate::text::Decoder::EMPTY,
    escape: 0,
    head: 0,
    tail: 0,
    keyboard: 0,
    pointer: 0,
    uart: 0,
    lost: 0,
    turn: 0,
    typed: false,
};

static mut INPUT: Queue = EMPTY;

// Scalars travel as packed UTF-8 bytes. Other tags cannot collide with them
// because the second byte of a UTF-8 sequence is never 1, 2 or 3.
/// Keys that are no letters travel as this plus their number in term.rs.
pub const OTHER: u32 = 0x300;
/// Nobody gets this one. It only wakes whoever reads the keys, so that the
/// view of the console moves while a program is busy.
const VIEW: u32 = OTHER | 11;

/// What the shell of the system gets for an event. It knows the cursor keys
/// by the codes of Ctrl with a letter, and has no use for the rest.
pub fn plain(event: usize) -> Option<usize> {
    if event & !0xff != OTHER as usize {
        return Some(event);
    }
    Some(match event as u8 {
        term::UP => 16,
        term::DOWN => 14,
        term::RIGHT => 6,
        term::LEFT => 2,
        term::HOME => 1,
        term::END => 5,
        term::DELETE => 4,
        _ => return None,
    })
}

fn character(ch: char) -> u32 {
    if !ch.is_ascii() && !crate::text::printable(ch) {
        return 257;
    }
    let mut bytes = [0; 4];
    ch.encode_utf8(&mut bytes);
    u32::from_le_bytes(bytes)
}

fn code(key: &keyboard::Key) -> u32 {
    match key {
        keyboard::Key::Text(ch) => character(*ch),
        keyboard::Key::Commit => 259,
        keyboard::Key::Korean(key) => 512 + u32::from(*key),
        keyboard::Key::Other(key) => OTHER | u32::from(*key),
    }
}

impl Queue {

    fn serial_byte(&mut self, byte: u8) {
        // Decode terminal keys before multiplexing serial and PS/2 events.
        // Retain incomplete sequences across FIFO reads, never across lines.
        if self.decoder.complete() {
            let state = self.escape;
            self.escape = 0;
            let key = match (state, byte) {
                (_, 27) => {
                    self.escape = 27;
                    return;
                }
                (27, b'[' | b'O') => {
                    self.escape = byte;
                    return;
                }
                (b'[', b'1'..=b'8') => {
                    self.escape = byte;
                    return;
                }
                (b'[' | b'O', b'A') => OTHER | u32::from(term::UP),
                (b'[' | b'O', b'B') => OTHER | u32::from(term::DOWN),
                (b'[' | b'O', b'C') => OTHER | u32::from(term::RIGHT),
                (b'[' | b'O', b'D') => OTHER | u32::from(term::LEFT),
                (b'[' | b'O', b'H') | (b'1' | b'7', b'~') => OTHER | u32::from(term::HOME),
                (b'[' | b'O', b'F') | (b'4' | b'8', b'~') => OTHER | u32::from(term::END),
                (b'2', b'~') => OTHER | u32::from(term::INSERT),
                (b'3', b'~') => OTHER | u32::from(term::DELETE),
                (b'5', b'~') => OTHER | u32::from(term::PAGE_UP),
                (b'6', b'~') => OTHER | u32::from(term::PAGE_DOWN),
                (0, _) => 0,
                _ => {
                    self.push(258);
                    if matches!(byte, 10 | 13) {
                        self.push(byte as u32);
                    }
                    return;
                }
            };
            if key != 0 {
                self.push(key);
                return;
            }
        }
        match self.decoder.feed(byte) {
            Ok(Some(ch)) => self.push(character(ch)),
            Ok(None) => {}
            Err(()) => {
                self.push(257);
                // Preserve the line delimiter after a truncated sequence.
                if matches!(byte, 10 | 13) {
                    self.push(byte as u32);
                }
            }
        }
    }

    fn push(&mut self, event: u32) {
        let tail = self.tail.wrapping_add(1) & 511;
        if tail == self.head {
            // Reject the partial command through its next newline.
            self.head = self.tail;
            self.events[usize::from(self.tail & 511)] = 256;
            self.tail = tail;
            self.lost = self.lost.saturating_add(1);
        }
        self.events[usize::from(self.tail & 511)] = event;
        self.tail = self.tail.wrapping_add(1) & 511;
    }

    fn pop(&mut self) -> Option<usize> {
        let q = self;
        if q.head == q.tail {
            return None;
        }
        let event = q.events[usize::from(q.head & 511)];
        q.head = q.head.wrapping_add(1) & 511;
        Some(event as usize)
    }
}

// Exercise both wraparound and the overflow marker before enabling delivery.
fn check_queue() -> bool {
    let mut q = EMPTY;
    for i in 0..511 {
        q.push(i as u8 as u32);
    }
    for i in 0..511 {
        if q.pop() != Some(i & 255) {
            return false;
        }
    }
    for _ in 0..511 {
        q.push(b'x' as u32);
    }
    q.push(13);
    q.lost == 1 && q.pop() == Some(256) && q.pop() == Some(13) && q.pop().is_none()
}

pub unsafe fn next() -> Option<usize> {
    turn();
    loop {
        let event = (*addr_of_mut!(INPUT)).pop()?;
        if event != VIEW as usize {
            return Some(event);
        }
    }
}

/// Shift with Page Up or Page Down shows older rows of the text console, and
/// typing returns to the screen. No interrupt handler calls the console, so
/// this happens where the keys are read.
pub unsafe fn turn() {
    let q = &mut *addr_of_mut!(INPUT);
    if core::mem::take(&mut q.typed) {
        crate::console::view(0);
    }
    let pages = core::mem::take(&mut q.turn);
    for _ in 0..pages.unsigned_abs() {
        crate::console::page(pages > 0);
    }
}

pub unsafe fn pending() -> bool {
    let q = &*addr_of_mut!(INPUT);
    q.head != q.tail
}

/// Changes with every event that arrives.
pub unsafe fn count() -> u16 {
    (*addr_of_mut!(INPUT)).tail
}

/// Look for Ctrl+C and Ctrl+Z, if programs do not read them themselves, and
/// for Ctrl+\ among the waiting events. Drops everything up to it.
pub unsafe fn interrupted(both: bool, pause: bool) -> Option<usize> {
    let q = &mut *addr_of_mut!(INPUT);
    let (head, tail) = (q.head, q.tail);
    while let Some(event) = q.pop() {
        if event == 28 || event == 3 && both || event == 26 && pause {
            return Some(event);
        }
    }
    (q.head, q.tail) = (head, tail);
    None
}

static mut LOOKED: u64 = 0;

/// A device whose interrupt got lost would stay silent for good. So look once
/// per tick whether a byte waits, and fetch it as if the interrupt had come.
pub unsafe fn check() {
    let now = crate::task::ticks();
    if core::mem::replace(&mut *addr_of_mut!(LOOKED), now) == now {
        return;
    }
    if serial::waiting() {
        interrupt(4);
    }
    if keyboard::waiting() {
        interrupt(1);
    }
}

/// Queue one event for the shell on behalf of the desktop's terminal window.
/// Accept only codes that the keyboard decoder itself can produce.
pub unsafe fn inject(event: u32) -> bool {
    let scalar = event.to_le_bytes();
    let length = scalar.iter().position(|&b| b == 0).unwrap_or(4);
    let text = event < 0x80 || (scalar[0] >= 0x80
        && scalar.get(..length).is_some_and(crate::text::valid)
        && event.checked_shr((length as u32).saturating_mul(8)).unwrap_or(0) == 0);
    let other = (OTHER | u32::from(term::UP)..=OTHER | u32::from(term::PAGE_DOWN)).contains(&event);
    if !text && !other && event != 259 && !(512 + 65..=512 + 122).contains(&event) {
        return false;
    }
    (*addr_of_mut!(INPUT)).push(event);
    true
}

/// Ask the shell to show its prompt again after a kernel message.
pub unsafe fn refresh() {
    (*addr_of_mut!(INPUT)).push(260);
}

/// Keyboard, pointer and serial interrupt counts, then lost shell events.
pub unsafe fn counters() -> [u32; 4] {
    let q = &*addr_of_mut!(INPUT);
    [q.keyboard, q.pointer, q.uart, q.lost]
}

pub unsafe fn report() {
    let q = &*addr_of_mut!(INPUT);
    for (label, count) in [
        (&b"ps2="[..], q.keyboard),
        (&b" com1="[..], q.uart),
        (&b" overflow="[..], q.lost),
        (&b" sata="[..], crate::disk::completions()),
    ] {
        serial::print(label);
        let mut digits = [0u8; 8];
        for (i, d) in digits.iter_mut().rev().enumerate() {
            *d = b"0123456789abcdef"[((count >> (4 * i)) & 15) as usize];
        }
        serial::print(&digits);
    }
    serial::print(b"\r\n");
}

// Fixed physical destination and active-high edge triggering for ISA lines.
pub unsafe fn enable(ps2: bool) -> bool {
    if !check_queue() {
        return false;
    }
    if !crate::irq::route(1, 65, false) || !crate::irq::route(4, 66, false) {
        return false;
    }
    let uart = serial::enable_irq();
    let keys = ps2 && keyboard::enable_irq();
    // The pointer shares the controller. A missing one never blocks boot.
    let pointer = keys && crate::irq::route(12, 68, false) && mouse::init();
    serial::print(if pointer { b"MS5 pointer=ps2\r\n" } else { b"MS5 pointer=unavailable\r\n" });
    uart || keys
}

// The controller has one output buffer. Whichever interrupt arrives first
// drains it, so route each byte by the port that produced it.
unsafe fn controller(q: &mut Queue) {
    for _ in 0..64 {
        let Some((byte, pointer)) = keyboard::poll() else {
            break;
        };
        if pointer {
            if let Some(motion) = mouse::feed(byte) {
                desktop::pointer(&motion);
            }
            continue;
        }
        let extended = keyboard::extended();
        let event = keyboard::decode(byte).as_ref().map_or(0, code);
        if desktop::active() {
            desktop::key(byte, extended, event);
        } else if keyboard::shifted() && [OTHER | u32::from(term::PAGE_UP), OTHER | u32::from(term::PAGE_DOWN)].contains(&event) {
            q.turn = q.turn.saturating_add(if event == OTHER | u32::from(term::PAGE_UP) { 1 } else { -1 });
            q.push(VIEW);
        } else if event != 0 {
            q.typed = true;
            q.push(event);
        }
    }
}

pub unsafe fn interrupt(irq: usize) {
    let q = &mut *addr_of_mut!(INPUT);
    if irq == 1 || irq == 12 {
        if irq == 1 {
            q.keyboard = q.keyboard.saturating_add(1);
        } else {
            q.pointer = q.pointer.saturating_add(1);
        }
        controller(q);
    } else {
        q.uart = q.uart.saturating_add(1);
        for i in 0..512 {
            let Some(byte) = serial::receive() else {
                break;
            };
            q.serial_byte(byte);
            if i == 511 {
                // Reassert an edge if the FIFO is still nonempty at the limit.
                serial::enable_irq();
            }
        }
    }
}

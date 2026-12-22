//! VirtualBox x86-64 input. Producers and the consumer run on the boot CPU
//! with maskable interrupts off. No interrupt handler calls the console.
use crate::{keyboard, serial};
use core::ptr::addr_of_mut;

struct Queue {
    events: [u32; 512],
    decoder: crate::text::Decoder,
    escape: u8,
    head: u16,
    tail: u16,
    keyboard: u32,
    uart: u32,
    lost: u32,
}

const EMPTY: Queue = Queue {
    events: [0; 512],
    decoder: crate::text::Decoder::EMPTY,
    escape: 0,
    head: 0,
    tail: 0,
    keyboard: 0,
    uart: 0,
    lost: 0,
};

static mut INPUT: Queue = EMPTY;

impl Queue {
    fn character(&mut self, ch: char) {
        if !ch.is_ascii() && !crate::text::printable(ch) {
            self.push(257);
            return;
        }
        let mut bytes = [0; 4];
        ch.encode_utf8(&mut bytes);
        self.push(u32::from_le_bytes(bytes));
    }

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
                (b'[', b'1' | b'3' | b'4' | b'7' | b'8') => {
                    self.escape = byte;
                    return;
                }
                (b'[' | b'O', b'A') => 16,
                (b'[' | b'O', b'B') => 14,
                (b'[' | b'O', b'C') => 6,
                (b'[' | b'O', b'D') => 2,
                (b'[' | b'O', b'H') | (b'1' | b'7', b'~') => 1,
                (b'[' | b'O', b'F') | (b'4' | b'8', b'~') => 5,
                (b'3', b'~') => 4,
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
            Ok(Some(ch)) => self.character(ch),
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
    (*addr_of_mut!(INPUT)).pop()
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
    uart || keys
}

pub unsafe fn interrupt(irq: usize) {
    let q = &mut *addr_of_mut!(INPUT);
    if irq == 1 {
        q.keyboard = q.keyboard.saturating_add(1);
        for _ in 0..64 {
            let Some(key) = keyboard::receive() else {
                break;
            };
            // These tags cannot be packed UTF-8 (second byte is never 1 or 2).
            match key {
                keyboard::Key::Text(ch) => q.character(ch),
                keyboard::Key::Commit => q.push(259),
                keyboard::Key::Korean(key) => q.push(512 + u32::from(key)),
            }
        }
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

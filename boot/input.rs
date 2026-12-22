//! VirtualBox x86-64 input. Producers and the consumer run on the boot CPU
//! with maskable interrupts off. No interrupt handler calls the console.
use crate::{keyboard, serial};
use core::ptr::addr_of_mut;

struct Queue {
    bytes: [u16; 512],
    head: u16,
    tail: u16,
    keyboard: u32,
    uart: u32,
    lost: u32,
}

const EMPTY: Queue = Queue {
    bytes: [0; 512],
    head: 0,
    tail: 0,
    keyboard: 0,
    uart: 0,
    lost: 0,
};

static mut INPUT: Queue = EMPTY;

impl Queue {
    fn push(&mut self, byte: u8) {
        let tail = self.tail.wrapping_add(1) & 511;
        if tail == self.head {
            // Reject the partial command through its next newline.
            self.head = self.tail;
            self.bytes[usize::from(self.tail & 511)] = 256;
            self.tail = tail;
            self.lost = self.lost.saturating_add(1);
        }
        self.bytes[usize::from(self.tail & 511)] = byte as u16;
        self.tail = self.tail.wrapping_add(1) & 511;
    }

    fn pop(&mut self) -> Option<usize> {
        let q = self;
        if q.head == q.tail {
            return None;
        }
        let event = q.bytes[usize::from(q.head & 511)];
        q.head = q.head.wrapping_add(1) & 511;
        Some(event as usize)
    }
}

// Exercise both wraparound and the overflow marker before enabling delivery.
fn check_queue() -> bool {
    let mut q = EMPTY;
    for i in 0..511 {
        q.push(i as u8);
    }
    for i in 0..511 {
        if q.pop() != Some(i & 255) {
            return false;
        }
    }
    for _ in 0..511 {
        q.push(b'x');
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
            let Some(byte) = keyboard::receive() else {
                break;
            };
            q.push(byte);
        }
    } else {
        q.uart = q.uart.saturating_add(1);
        for i in 0..512 {
            let Some(byte) = serial::receive() else {
                break;
            };
            q.push(byte);
            if i == 511 {
                // Reassert an edge if the FIFO is still nonempty at the limit.
                serial::enable_irq();
            }
        }
    }
}

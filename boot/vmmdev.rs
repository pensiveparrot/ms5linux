//! Absolute pointer positions from VirtualBox's guest device. The guest writes
//! the physical address of a request to an I/O port, and the device answers in
//! place before that write completes. It is used for the pointer only: no
//! shared folders, clipboard, time sync or display changes.
use core::{
    arch::asm,
    ptr::{addr_of, addr_of_mut, read_volatile, write_volatile},
};

const HEADER: usize = 24;
const WORDS: usize = 6;

// Aligned so the whole request stays inside one page.
#[repr(C, align(64))]
struct Request {
    size: u32,
    version: u32,
    kind: u32,
    result: i32,
    reserved: [u32; 2],
    body: [u32; WORDS],
}
static mut REQUEST: Request =
    Request { size: 0, version: 0, kind: 0, result: 0, reserved: [0; 2], body: [0; WORDS] };
static mut PORT: u16 = 0;
static mut TRACKING: bool = false;

const DEVICE: u32 = 0xcafe_80ee;
const GET_MOUSE: u32 = 1;
const SET_MOUSE: u32 = 2;
const SET_SHAPE: u32 = 3;
const REPORT_GUEST: u32 = 50;
const GUEST_ABSOLUTE: u32 = 1;
const HOST_ABSOLUTE: u32 = 2;

unsafe fn output(port: u16, value: u32) {
    asm!("out dx, eax", in("dx") port, in("eax") value, options(nostack, preserves_flags));
}

unsafe fn config(address: u32) -> u32 {
    let value;
    output(0xcf8, address);
    asm!("in eax, dx", in("dx") 0xcfcu16, out("eax") value, options(nostack, preserves_flags));
    value
}

/// Send one request and return its body once the device accepted it.
unsafe fn call(kind: u32, body: &[u32]) -> Option<[u32; WORDS]> {
    let request = addr_of_mut!(REQUEST);
    let address = u32::try_from(request as usize).ok()?;
    let mut words = [0; WORDS];
    for (out, &word) in words.iter_mut().zip(body) {
        *out = word;
    }
    let size = HEADER.wrapping_add(body.len().min(WORDS).wrapping_mul(4)) as u32;
    write_volatile(request, Request { size, version: 0x10001, kind, result: -1, reserved: [0; 2], body: words });
    output(PORT, address);
    (read_volatile(addr_of!((*request).result)) == 0).then(|| read_volatile(addr_of!((*request).body)))
}

/// Find the device on the first bus and introduce this guest to it.
unsafe fn connect() -> Option<()> {
    if PORT == 0 {
        let address = (0..32u32).map(|slot| 0x8000_0000 | (slot << 11)).find(|&a| config(a) == DEVICE)?;
        let bar = config(address | 0x10);
        if bar & 1 == 0 || bar & 0xfffc == 0 {
            return None;
        }
        // Let the device decode its ports and read guest memory.
        let command = config(address | 4);
        output(0xcf8, address | 4);
        output(0xcfc, command & 0xffff | 5);
        PORT = (bar & 0xfffc) as u16;
        // Interface version 1.4, unlisted 64-bit system.
        if call(REPORT_GUEST, &[0x0001_0004, 0x100]).is_none() {
            PORT = 0;
            return None;
        }
    }
    Some(())
}

/// Follow the host pointer while the desktop draws its own. Otherwise return
/// to captured relative motion. Needs a PS/2 pointer for buttons and wake-ups.
pub unsafe fn track(wanted: bool) {
    TRACKING = false;
    if (!wanted && PORT == 0) || connect().is_none() {
        return;
    }
    let features = if wanted { GUEST_ABSOLUTE } else { 0 };
    TRACKING = call(SET_MOUSE, &[features, 0, 0]).is_some() && wanted;
    // Hide the host's arrow over the guest's own, and show it again later.
    call(SET_SHAPE, &[!TRACKING as u32, 0, 0, 0, 0, 0]);
}

pub fn tracking() -> bool {
    unsafe { TRACKING }
}

/// Position in 65536ths of the display, unless the host captured the pointer.
pub unsafe fn position() -> Option<(u16, u16)> {
    if !TRACKING {
        return None;
    }
    let [features, x, y, ..] = call(GET_MOUSE, &[0, 0, 0])?;
    if features & HOST_ABSOLUTE == 0 {
        return None;
    }
    Some((x.min(0xffff) as u16, y.min(0xffff) as u16))
}

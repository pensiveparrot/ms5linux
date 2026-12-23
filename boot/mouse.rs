//! PS/2 pointer on the second i8042 port. Decode the standard three-byte
//! packet and the four-byte wheel variant. The IRQ handler feeds bytes here.
use crate::keyboard::{poll, send};

static mut WHEEL: bool = false;
static mut PRESENT: bool = false;
static mut PACKET: [u8; 4] = [0; 4];
static mut USED: usize = 0;

pub struct Motion {
    pub buttons: u8,
    pub dx: i16,
    pub dy: i16,
    pub wheel: i8,
}

// Commands reach the pointer through a controller prefix. Discard keyboard
// bytes while waiting, since interrupts are still masked during setup.
fn reply() -> Option<u8> {
    for _ in 0..20000 {
        if let Some((byte, true)) = poll() {
            return Some(byte);
        }
    }
    None
}

fn command(byte: u8) -> Option<()> {
    if !send(0x64, 0xd4) || !send(0x60, byte) {
        return None;
    }
    (reply()? == 0xfa).then_some(())
}

fn configure() -> Option<bool> {
    if !send(0x64, 0xa8) {
        return None;
    }
    // Keyboard and pointer clocks on, both interrupts on, scan set 1 output.
    if !send(0x64, 0x60) || !send(0x60, 0x47) {
        return None;
    }
    command(0xf6)?;
    // This rate sequence unlocks the wheel and changes the reported identity.
    for rate in [200, 100, 80] {
        command(0xf3)?;
        command(rate)?;
    }
    command(0xf2)?;
    let wheel = reply()? == 3;
    for byte in [0xe8, 3, 0xf3, 100, 0xf4] {
        command(byte)?;
    }
    Some(wheel)
}

/// Runs with interrupts masked, after the keyboard has been enabled.
pub unsafe fn init() -> bool {
    match configure() {
        Some(wheel) => {
            WHEEL = wheel;
            PRESENT = true;
        }
        None => {
            // Leave the pointer port off so stray bytes cannot reach the keyboard.
            send(0x64, 0xa7);
            send(0x64, 0x60);
            send(0x60, 0x65);
        }
    }
    PRESENT
}

pub unsafe fn kind() -> u32 {
    match (PRESENT, WHEEL) {
        (false, _) => 0,
        (true, false) => 1,
        (true, true) => 2,
    }
}

pub unsafe fn feed(byte: u8) -> Option<Motion> {
    if !PRESENT {
        return None;
    }
    // Bit 3 is always set in the first byte. Use it to regain sync.
    if USED == 0 && byte & 8 == 0 {
        return None;
    }
    let size = if WHEEL { 4 } else { 3 };
    if let Some(slot) = (*core::ptr::addr_of_mut!(PACKET)).get_mut(USED) {
        *slot = byte;
    }
    USED = USED.wrapping_add(1);
    if USED < size {
        return None;
    }
    USED = 0;
    let [flags, x, y, z] = PACKET;
    if flags & 0xc0 != 0 {
        return None; // overflowed deltas have no usable magnitude
    }
    let extend = |value: u8, negative: bool| i16::from_le_bytes([value, if negative { 255 } else { 0 }]);
    Some(Motion {
        buttons: flags & 7,
        dx: extend(x, flags & 16 != 0),
        // The device counts upwards. Screens count downwards.
        dy: extend(y, flags & 32 != 0).wrapping_neg(),
        wheel: if WHEEL { ((z << 4) as i8) >> 4 } else { 0 },
    })
}

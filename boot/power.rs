//! S5 power-off for the VirtualBox ACPI profile. Discover tables while the
//! firmware's physical mappings are active. Keep only the validated port/value.
use core::{arch::asm, slice};

#[repr(C)]
pub struct Config {
    guid: [u32; 4],
    address: usize,
}

static mut POWER: Option<(u16, u16)> = None;

fn valid(bytes: &[u8]) -> bool {
    bytes.iter().fold(0u8, |sum, &b| sum.wrapping_add(b)) == 0
}

fn word(bytes: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        bytes.get(offset..offset.checked_add(4)?)?.try_into().ok()?,
    ))
}

// Addresses come from trusted UEFI configuration and firmware ACPI tables.
// Reject unsupported high memory and implausible lengths before dereference.
unsafe fn physical(addr: usize, len: usize) -> Option<&'static [u8]> {
    if addr < 4096 || len > 1048576 || addr.checked_add(len)? > 1usize << 32 {
        return None;
    }
    Some(slice::from_raw_parts(addr as *const u8, len))
}

unsafe fn table(addr: usize, tag: &[u8; 4]) -> Option<&'static [u8]> {
    let header = physical(addr, 36)?;
    if !header.starts_with(tag) {
        return None;
    }
    let length = word(header, 4)? as usize;
    if length < 36 {
        return None;
    }
    let bytes = physical(addr, length)?;
    valid(bytes).then_some(bytes)
}

// Accept the static two-byte S5 package used by the tested VBox DSDT.
// Reject duplicates. No general AML interpretation or method execution.
fn sleep_type(aml: &[u8]) -> Option<u16> {
    let mut found = None;
    for item in aml.windows(12) {
        if let [8, b'_', b'S', b'5', b'_', 18, 6, 2, 10, a @ 0..=7, 10, b] = item {
            if a != b || found.is_some() {
                return None;
            }
            found = Some(*a as u16);
        }
    }
    found
}

unsafe fn discover(addr: usize) -> Option<(u16, u16)> {
    let rsdp = physical(addr, 20)?;
    if !rsdp.starts_with(b"RSD PTR ") || !valid(rsdp) {
        return None;
    }
    if rsdp.get(9..15) != Some(b"VBOX  ") {
        return None;
    }
    let rsdt = table(word(rsdp, 16)? as usize, b"RSDT")?;
    let fadt = rsdt
        .get(36..)?
        .chunks_exact(4)
        .find_map(|entry| table(word(entry, 0)? as usize, b"FACP"))?;
    let port = word(fadt, 64)?;
    if !matches!(port, 0xb004 | 0x4004) || word(fadt, 68)? != 0 || fadt.get(89) != Some(&2) {
        return None;
    }
    let dsdt = table(word(fadt, 40)? as usize, b"DSDT")?;
    if dsdt.get(10..14) != Some(b"VBOX") {
        return None;
    }
    let typ = sleep_type(dsdt.get(36..)?)?;
    Some((port as u16, (typ << 10) | (1 << 13)))
}

pub unsafe fn init(entries: *const Config, count: usize) {
    if entries.is_null() || count > 1024 {
        return;
    }
    for entry in slice::from_raw_parts(entries, count) {
        if matches!(
            entry.guid,
            [0x8868e871, 0x11d3e4f1, 0x800022bc, 0x81883cc7]
                | [0xeb9d2d30, 0x11d32d88, 0x9000169a, 0x4dc13f27]
        ) {
            if let Some(pair) = discover(entry.address) {
                POWER = Some(pair);
                return;
            }
        }
    }
}

pub unsafe fn shutdown() {
    let Some((port, value)) = POWER else {
        crate::serial::print(b"error: ACPI S5 unavailable\r\n");
        return;
    };
    #[cfg(live)]
    crate::serial::print(b"MS5 shutdown discarding RAM files\r\n");
    #[cfg(not(live))]
    crate::serial::print(b"MS5 shutdown flushed\r\n");
    let previous: u16;
    asm!("in ax, dx",in("dx") port,out("ax") previous);
    asm!("out dx, ax",in("dx") port,in("ax") (previous & !0x3c00) | value);
    crate::halt();
}

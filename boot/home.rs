//! The mounted home volume. The boot CPU owns it, with interrupts masked.
use crate::{disk::Disk, serial::print, volume::{State, Volume}};
pub use crate::disk::Store;
use core::ptr::addr_of_mut;

static mut HOME: Volume<Store> = Volume::new(Store::NONE);

/// Borrow the volume for one kernel call and give it the current time.
///
/// # Safety
/// Kernel calls do not overlap, so no second borrow exists.
pub unsafe fn volume() -> &'static mut Volume<Store> {
    let volume = &mut *addr_of_mut!(HOME);
    volume.now = crate::date::seconds(crate::clock::now());
    volume
}

/// Number of the last saved change, or zero without a volume.
pub unsafe fn generation() -> u64 {
    let volume = &*addr_of_mut!(HOME);
    if volume.state == State::Offline { 0 } else { volume.generation() }
}

pub unsafe fn start(disk: &mut Disk) {
    let volume = volume();
    let mounted = match volume.device.open(disk) {
        Some(blocks) => volume.mount(blocks).is_ok(),
        None => false,
    };
    if !mounted {
        #[cfg(not(recovery))]
        print(b"MS5 home=absent\r\n");
        return;
    }
    print(if cfg!(live) { b"MS5 home=ram ms5fs-v3\r\n" } else { b"MS5 home=ahci ms5fs-v3\r\n" });
    match volume.state {
        State::Restored => print(b"WARN home was repaired. The last change may be missing\r\n"),
        State::Damaged => print(b"WARN home is damaged and read-only\r\n"),
        _ => {}
    }
}

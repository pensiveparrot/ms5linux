//! The mounted home volume. The boot CPU owns it, with interrupts masked.
use crate::{disk::Disk, serial::print, volume::{State, Volume}};
pub use crate::disk::Store;
use core::ptr::addr_of_mut;

static mut HOME: Volume<Store> = Volume::new(Store::NONE);

/// Ticks that changes of programs wait for others before they are saved.
const PATIENCE: u64 = 64;
static mut SINCE: u64 = 0;

/// Borrow the volume for one kernel call and give it the current time.
///
/// # Safety
/// Kernel calls do not overlap, so no second borrow exists.
pub unsafe fn volume() -> &'static mut Volume<Store> {
    let volume = &mut *addr_of_mut!(HOME);
    volume.now = crate::clock::real().0;
    volume.lazy = crate::schedule::is_foreign();
    crate::handles::hand_in(volume);
    volume
}

/// Save what programs changed. False if some of it got lost.
pub unsafe fn settle() -> bool {
    let fine = volume().settle();
    SINCE = 0;
    fine
}

/// Have changes of programs waited long enough?
pub unsafe fn overdue() -> bool {
    if !(*addr_of_mut!(HOME)).waiting() && !crate::handles::holding() {
        SINCE = 0;
        return false;
    }
    let now = crate::task::ticks();
    if SINCE == 0 {
        SINCE = now;
    }
    now.wrapping_sub(SINCE) >= PATIENCE
}

/// Number of the last saved change, or zero without a volume.
pub unsafe fn generation() -> u64 {
    let volume = &*addr_of_mut!(HOME);
    if volume.state == State::Offline { 0 } else { volume.generation() }
}

pub unsafe fn start(disk: &mut Disk) {
    let volume = volume();
    let mounted = match volume.device.open(disk) {
        Some(blocks) => {
            // An eighth of the memory, up to 128 MiB, holds copies of blocks.
            #[cfg(not(live))]
            volume.device.remember((crate::frames::free() / 8).min(32_768));
            volume.mount(blocks).is_ok()
        }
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

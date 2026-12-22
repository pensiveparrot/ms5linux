//! EFI block discovery for the separate installer and read-only recovery media.
use crate::{Services, System};
use core::ptr::{addr_of_mut, null_mut};

#[cfg(install_check)]
#[path = "../tools/check_install.rs"]
mod check;

const BLOCK_IO: [u32; 4] = [0x964e5b21, 0x11d26459, 0xa000398e, 0x3b7269c9];
const SECTORS: u64 = 64 * 1024 * 2048;
#[cfg(installer)]
const PLAN: &[u8] = include_bytes!("../build/installer/plan.bin");
#[cfg(installer)]
const _: () = assert!(PLAN.len() > 0 && PLAN.len() % 520 == 0);

#[repr(C)]
struct Media {
    id: u32,
    removable: u8,
    present: u8,
    partition: u8,
    read_only: u8,
    caching: u8,
    size: u32,
    align: u32,
    last: u64,
}

type Transfer = extern "efiapi" fn(*mut BlockIo, u32, u64, usize, *mut u8) -> usize;

#[repr(C)]
struct BlockIo {
    revision: u64,
    media: *const Media,
    reset: usize,
    read: Transfer,
    write: Transfer,
    flush: extern "efiapi" fn(*mut BlockIo) -> usize,
}

#[repr(align(4096))]
struct Buffer([u8; 512]);
static mut BUFFER: Buffer = Buffer([0; 512]);

#[derive(PartialEq)]
struct Target {
    handle: usize,
    io: *mut BlockIo,
    media: u32,
    label: [u8; 16],
    checksum: [u8; 4],
}

#[cfg(installer)]
#[derive(PartialEq)]
struct Review {
    matched: u32,
    missing: u32,
    // One bit per plan record. Equal totals can describe different writes.
    pending: [u8; (PLAN.len() / 520).div_ceil(8)],
}

impl Target {
    unsafe fn read(&self, lba: u64) -> Option<[u8; 512]> {
        let buf = addr_of_mut!(BUFFER.0);
        if lba >= SECTORS || ((*self.io).read)(self.io, self.media, lba, 512, buf.cast()) != 0 {
            return None;
        }
        Some(buf.read_volatile())
    }

    #[cfg(installer)]
    unsafe fn write(&self, lba: u64, bytes: &[u8]) -> Option<()> {
        let buf = addr_of_mut!(BUFFER.0);
        if lba >= SECTORS || bytes.len() != 512 {
            return None;
        }
        (*buf).copy_from_slice(bytes);
        if ((*self.io).write)(self.io, self.media, lba, 512, buf.cast()) != 0 {
            return None;
        }
        Some(())
    }

    // Verify persisted contents before consuming the preparation marker.
    #[cfg(installer)]
    unsafe fn verify_payload(&self) -> Option<()> {
        for record in PLAN.chunks_exact(520) {
            let lba = u64::from_le_bytes(record.get(..8)?.try_into().ok()?);
            if lba != 0 && self.read(lba)? != record.get(8..)? {
                return None;
            }
        }
        Some(())
    }

    // Each pass accepts only empty sectors or exact data from this build.
    #[cfg(installer)]
    unsafe fn apply(&self, approved: Option<&Review>) -> Option<Review> {
        let write = approved.is_some();
        let mut review = Review {
            matched: 0,
            missing: 0,
            pending: [0; (PLAN.len() / 520).div_ceil(8)],
        };
        for (index, record) in PLAN.chunks_exact(520).enumerate() {
            let lba = u64::from_le_bytes(record.get(..8)?.try_into().ok()?);
            let expected = record.get(8..)?;
            // The last three records publish backup GPT, primary GPT and MBR.
            if write && (lba == SECTORS - 1 || lba <= 1) {
                if ((*self.io).flush)(self.io) != 0 {
                    return None;
                }
                #[cfg(install_cut = "data")]
                if lba == SECTORS - 1 {
                    crate::serial::print(b"CUT installer data flushed\r\n");
                    crate::halt()
                }
                #[cfg(install_cut = "backup")]
                if lba == 1 {
                    crate::serial::print(b"CUT installer backup flushed\r\n");
                    crate::halt()
                }
                if lba == 0 {
                    if cfg!(install_cut = "primary") {
                        crate::serial::print(b"CUT installer primary flushed\r\n");
                        crate::halt()
                    }
                    #[cfg(install_lost_write)]
                    {
                        crate::serial::print(b"TEST installer lost ESP sector\r\n");
                        self.write(2048, &[0; 512])?;
                    }
                    self.verify_payload()?;
                }
            }
            let current = self.read(lba)?;
            if lba != 0 {
                let missing = current != expected;
                let mask = 1u8 << (index % 8);
                if let Some(prior) = approved {
                    if (prior.pending.get(index / 8)? & mask != 0) != missing {
                        return None;
                    }
                }
                if !missing {
                    if expected.iter().any(|&b| b != 0) {
                        review.matched = review.matched.checked_add(1)?;
                    }
                    continue;
                }
                if current.iter().any(|&b| b != 0) {
                    return None;
                }
                review.missing = review.missing.checked_add(1)?;
                *review.pending.get_mut(index / 8)? |= mask;
            } else if !current.starts_with(b"MS5NEW01")
                || current[8..24] != self.label
                || current[24..28] != self.checksum
                || current[28..].iter().any(|&b| b != 0)
            {
                return None;
            }
            if write {
                self.write(lba, expected)?;
                // On resume, matching sectors skip this hook. Stop before
                // readback or any explicit firmware flush of the new write.
                #[cfg(install_cut = "sector")]
                {
                    let checkpoint: &[u8] = match lba {
                        2 => b"2",
                        2048 => b"2048",
                        5155 => b"5155",
                        198656 => b"198656",
                        134217695 => b"134217695",
                        _ => b"",
                    };
                    if !checkpoint.is_empty() {
                        crate::serial::print(b"CUT installer sector ");
                        crate::serial::print(checkpoint);
                        crate::serial::print(b"\r\n");
                        crate::halt()
                    }
                }
                if self.read(lba)? != expected {
                    return None;
                }
            }
        }
        if write && ((*self.io).flush)(self.io) != 0 {
            return None;
        }
        #[cfg(install_cut = "mbr")]
        if write {
            crate::serial::print(b"CUT installer mbr flushed\r\n");
            crate::halt()
        }
        Some(review)
    }
}

unsafe fn discover(bs: &Services, checksum: &[u8; 4]) -> Option<Target> {
    let mut handles = [0usize; 64];
    let mut bytes = core::mem::size_of_val(&handles);
    if (bs.handles)(2, BLOCK_IO.as_ptr(), 0, &mut bytes, handles.as_mut_ptr()) != 0 {
        return None;
    }
    let mut found = None;
    for &handle in handles.get(..bytes / 8)? {
        let mut ptr = null_mut();
        if (bs.protocol)(handle, BLOCK_IO.as_ptr(), &mut ptr) != 0 {
            return None;
        }
        let io = ptr.cast::<BlockIo>();
        let m = io.as_ref()?.media.as_ref()?;
        if m.partition != 0
            || m.removable != 0
            || m.present == 0
            || m.size != 512
            || m.last != SECTORS - 1
        {
            continue;
        }
        if m.align > 4096 {
            return None;
        }
        let mut target = Target {
            handle,
            io,
            media: m.id,
            label: [0; 16],
            checksum: *checksum,
        };
        let sector = target.read(0)?;
        if cfg!(recovery) {
            if found.is_some() || sector.starts_with(b"MS5NEW01") {
                return None;
            }
            found = Some(target);
            continue;
        }
        if !sector.starts_with(b"MS5NEW01") {
            continue;
        }
        if found.is_some()
            || m.read_only != 0
            || &sector[24..28] != checksum
            || sector[28..].iter().any(|&b| b != 0)
            || !sector[8..24].iter().all(u8::is_ascii_hexdigit)
        {
            return None;
        }
        target.label = sector[8..24].try_into().ok()?;
        found = Some(target);
    }
    found
}

unsafe fn show(system: &System, message: &[u8]) {
    if let Some(console) = system.stdout.as_ref() {
        let mut text = [0u16; 128];
        for (out, &byte) in text.iter_mut().take(127).zip(message) {
            *out = byte as u16;
        }
        (console.output)(system.stdout, text.as_ptr());
    }
}

unsafe fn keypress(system: &System) -> Option<u8> {
    loop {
        let mut key = [0u16; 2];
        // Firmware multiplexes PS/2 and COM1. Direct UART polling here
        // would reorder input already buffered by the EFI console.
        let byte = if !system.stdin.is_null() {
            let read: extern "efiapi" fn(*mut usize, *mut u16) -> usize =
                core::mem::transmute(*system.stdin.add(1));
            if read(system.stdin, key.as_mut_ptr()) != 0 {
                continue;
            }
            if key[1] > 127 {
                return None;
            }
            key[1] as u8
        } else {
            return None;
        };
        return Some(byte);
    }
}

unsafe fn show_number(system: &System, value: u32) {
    show_decimal(system, value);
    show(system, b"\r\n");
}

unsafe fn show_decimal(system: &System, mut value: u32) {
    let mut digits = [0u8; 10];
    let mut start = digits.len();
    for digit in digits.iter_mut().rev() {
        *digit = b'0' + (value % 10) as u8;
        start -= 1;
        value /= 10;
        if value == 0 {
            break;
        }
    }
    show(system, digits.get(start..).unwrap_or_default());
}

#[cfg(recovery)]
const PAGE_SIZE: u32 = 6;

#[cfg(recovery)]
unsafe fn show_snapshot(system: &System, snapshot: &crate::fs::Snapshot, start: Option<u32>) -> bool {
    show_number(system, snapshot.version());
    let mut count = 0u32;
    let mut total = 0u32;
    for (name, bytes) in snapshot.inventory() {
        if start.is_some_and(|first| (first..first.saturating_add(PAGE_SIZE)).contains(&count)) {
            show(system, b"  ");
            show(system, name);
            show(system, b"  bytes ");
            show_number(system, bytes);
        }
        count = count.saturating_add(1);
        total = total.saturating_add(bytes);
    }
    show(system, b"  Files ");
    show_decimal(system, count);
    show(system, b"  Text bytes ");
    show_number(system, total);
    start.is_some_and(|first| count > first.saturating_add(PAGE_SIZE))
}

#[cfg(recovery)]
unsafe fn matching_gpt(target: &Target, backup: bool) -> bool {
    const GPT: &[u8; 66 * 512] = include_bytes!("../build/recovery/gpt.bin");
    let (first, expected) = if backup {
        (SECTORS - 33, &GPT[33 * 512..])
    } else {
        (1, &GPT[..33 * 512])
    };
    (first..).zip(expected.chunks_exact(512)).all(|(lba, sector)| {
        target.read(lba).as_ref().map(|s| s.as_slice()) == Some(sector)
    })
}

#[cfg(recovery)]
pub unsafe fn recover(system: &System, bs: &Services) {
    show(system, b"MS5 recovery - disk read only, edits in RAM\r\n");
    let Some(target) = discover(bs, &[0; 4]) else {
        show(system, b"STOP attach one installed 64 GiB disk\r\n");
        crate::halt()
    };
    if !matching_gpt(&target, false) {
        if !matching_gpt(&target, true) {
            show(system, b"STOP no matching GPT\r\n");
            crate::halt()
        }
        show(system, b"Using backup GPT\r\n");
    }
    let result = crate::fs::recover(
        |offset| target.read(198656u64.checked_add(offset)?),
        |latest, previous| {
            let mut start = None;
            loop {
                show(system, b"1 Latest generation ");
                let mut more = show_snapshot(system, latest, start);
                if let Some(snapshot) = previous {
                    show(system, b"2 Previous generation ");
                    more |= show_snapshot(system, snapshot, start);
                }
                if more {
                    show(system, b"L for next page. ");
                } else {
                    show(system, b"L lists files. ");
                }
                show(system, b"Choose a listed number. Esc cancels.\r\n");
                match keypress(system) {
                    Some(b'l' | b'L') => {
                        start = Some(if more {
                            start.unwrap_or_default().saturating_add(PAGE_SIZE)
                        } else {
                            0
                        });
                    },
                    Some(b'1') => return Some(false),
                    Some(b'2') if previous.is_some() => return Some(true),
                    _ => {
                        show(system, b"MS5 recovery cancelled\r\n");
                        crate::halt()
                    }
                }
            }
        },
    );
    if result.is_none() {
        show(system, b"STOP unreadable or conflicting snapshots\r\n");
        crate::halt()
    }
    show(system, b"Snapshot copied to RAM\r\n");
}

#[cfg(installer)]
unsafe fn confirm(system: &System, label: &[u8; 16]) -> bool {
    let mut expected = b"ERASE ".iter().chain(label);
    loop {
        let Some(byte) = keypress(system) else {
            return false;
        };
        if byte == 13 {
            return expected.next().is_none();
        }
        if expected.next() != Some(&byte) {
            return false;
        }
        show(system, &[byte]);
    }
}

#[cfg(installer)]
pub unsafe fn run(system: &System, bs: &Services) -> ! {
    show(
        system,
        b"MS5 experimental installer - disposable VirtualBox targets only\r\n",
    );
    let checksum = (!crate::fs::crc_update(u32::MAX, PLAN)).to_le_bytes();
    let Some(target) = discover(bs, &checksum) else {
        show(system, b"STOP no unique prepared 64 GiB disk\r\n");
        crate::halt()
    };
    let Some(review) = target.apply(None) else {
        show(system, b"STOP conflicting target data\r\n");
        crate::halt()
    };
    show(system, b"Nonzero plan sectors excluding MBR\r\nAlready matched: ");
    show_number(system, review.matched);
    show(system, b"Still to write: ");
    show_number(system, review.missing);
    show(system, b"Final write: replace preparation marker with MBR\r\n");
    show(system, b"Target 64 GiB ID ");
    show(system, &target.label);
    show(
        system,
        b"\r\nErase prepared disk. Back up first. GPT: 96 MiB EFI, 17 KiB root, 42.5 KiB apps.\r\n",
    );
    show(
        system,
        b"Type ERASE followed by a space and the ID, then Enter. Esc cancels.\r\n",
    );
    if !confirm(system, &target.label) {
        show(system, b"\r\nMS5 installation cancelled\r\n");
    } else if discover(bs, &checksum).as_ref() != Some(&target) || target.apply(None).as_ref() != Some(&review) {
        show(system, b"\r\nSTOP target changed\r\n");
    } else if target.apply(Some(&review)).is_none() {
        show(
            system,
            b"\r\nSTOP write or verification failed. Preserve disk for inspection.\r\n",
        );
    } else {
        show(
            system,
            b"\r\nMS5 installation verified. Power off, remove ISO, then boot SATA port zero.\r\n",
        );
    }
    crate::halt()
}

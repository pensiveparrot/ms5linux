//! Single-owner interrupt-driven AHCI for the VirtualBox ICH8 controller, port zero.
//! Uses inherited identity mappings only. Never point this build at physical media.
use super::{Program, APPS, EXTRA, LBA, SECTORS};
use core::{
    arch::asm,
    ptr::{addr_of_mut, read_volatile, write_volatile},
    sync::atomic::{fence, AtomicU32, Ordering},
};

const DATA: usize = 2048;
#[repr(align(4096))]
struct Page([u8; 4096]);
static mut DMA: Page = Page([0; 4096]);

unsafe fn pci(address: u32) -> u32 {
    let value;
    asm!("out dx, eax", in("dx") 0xcf8u16, in("eax") address);
    asm!("in eax, dx", in("dx") 0xcfcu16, out("eax") value);
    value
}

const ERRORS: u32 = 0x7d000000;
const EVENTS: u32 = ERRORS | 1; // Device-to-host register FIS or error.
static mut HBA: *mut u32 = core::ptr::null_mut();
static STATUS: AtomicU32 = AtomicU32::new(0);
static COMPLETED: AtomicU32 = AtomicU32::new(0);

pub fn completions() -> u32 {
    COMPLETED.load(Ordering::Relaxed)
}

// Never borrow the interrupted Disk or its DMA buffer. Clear port status
// before global status and before the interrupt stub acknowledges the APIC.
pub unsafe fn interrupt() {
    let hba = HBA;
    if hba.is_null() || read_volatile(hba.add(2)) & 1 == 0 {
        return;
    }
    let port = hba.add(64);
    let status = read_volatile(port.add(4));
    write_volatile(port.add(4), status);
    write_volatile(hba.add(2), 1);
    if status & EVENTS != 0 {
        STATUS.fetch_or(status, Ordering::Release);
    }
}

pub struct Disk {
    offline: bool,
    pub(super) extra: [Program; EXTRA],
    pub(super) count: usize,
    port: *mut u32,
    dma: *mut u8,
}

impl Disk {
    unsafe fn read(&self, offset: usize) -> u32 {
        read_volatile(self.port.add(offset / 4))
    }
    unsafe fn write(&self, offset: usize, value: u32) {
        write_volatile(self.port.add(offset / 4), value);
    }
    unsafe fn wait_clear(&self, offset: usize, mask: u32) -> bool {
        for _ in 0..1000000 {
            if self.read(offset) & mask == 0 {
                return true;
            }
            core::hint::spin_loop();
        }
        false
    }

    // Command list at 0, received FIS at 1024, command table at 1280.
    unsafe fn issue(&mut self, opcode: u8, sector: u32) -> bool {
        if self.offline || !self.wait_clear(0x20, 0x88) {
            return false;
        }
        let base = self.dma as u32;
        let flush = opcode == 0xea;
        let flags = if flush {
            5
        } else if opcode == 0x35 {
            0x10045
        } else {
            0x10005
        };
        let words = self.dma.cast::<u32>();
        write_volatile(words, flags);
        write_volatile(words.add(1), 0);
        write_volatile(words.add(2), base | 1280);
        let table = words.add(320);
        write_volatile(table, 0x8027 | ((opcode as u32) << 16));
        write_volatile(table.add(1), 0x40000000 | sector);
        write_volatile(table.add(3), (!flush) as u32);
        write_volatile(table.add(32), base | DATA as u32);
        write_volatile(table.add(35), 511);
        STATUS.store(0, Ordering::Relaxed);
        let start = crate::task::ticks();
        fence(Ordering::SeqCst);
        self.write(0x38, 1);
        loop {
            let status = STATUS.load(Ordering::Acquire);
            if status != 0 {
                fence(Ordering::SeqCst);
                if status & ERRORS == 0 && self.read(0x38) & 1 == 0 && self.read(0x20) & 1 == 0 {
                    COMPLETED.fetch_add(1, Ordering::Relaxed);
                    return true;
                }
                break;
            }
            if crate::task::ticks().wrapping_sub(start) >= 256 {
                crate::serial::print(b"FAIL ahci-irq-timeout\r\n");
                break;
            }
            // No task switch from kernel mode. STI delays delivery through HLT.
            asm!("sti", "hlt", "cli");
        }
        // A late completion must never race a new user of the DMA page.
        self.write(0x14, 0);
        self.offline = true;
        false
    }

    unsafe fn matches(&self, offset: usize, expected: &[u8]) -> bool {
        expected
            .iter()
            .enumerate()
            .all(|(i, &v)| read_volatile(self.dma.add(DATA).add(offset).add(i)) == v)
    }

    pub unsafe fn mount() -> Option<Self> {
        let address = (0..256u32)
            .map(|slot| 0x80000000 | (slot << 8))
            .find(|&a| pci(a) == 0x28298086)?;
        let bar = pci(address | 0x24);
        let dma = addr_of_mut!(DMA.0).cast::<u8>();
        if bar < 0x1000 || bar & 15 != 0 || dma as usize > 0xfffff000 || pci(address | 4) & 6 != 6 {
            return None;
        }
        let controller = bar as *mut u32;
        if read_volatile(controller.add(1)) & 0x80000000 == 0
            || read_volatile(controller.add(3)) & 1 == 0
        {
            return None;
        }
        let mut disk = Disk {
            offline: false,
            extra: [Program {
                name: [0; 16],
                checksum: [0; 4],
            }; EXTRA],
            count: 0,
            port: controller.add(64),
            dma,
        };
        if disk.read(0x28) & 15 != 3 {
            return None;
        }
        disk.write(0x18, disk.read(0x18) & !1);
        if !disk.wait_clear(0x18, 1 << 15) {
            return None;
        }
        disk.write(0x18, disk.read(0x18) & !16);
        if !disk.wait_clear(0x18, 1 << 14) || disk.read(0x38) != 0 {
            return None;
        }
        disk.write(0x14, 0);
        disk.write(0, dma as u32);
        disk.write(4, 0);
        disk.write(8, dma as u32 | 1024);
        disk.write(12, 0);
        disk.write(0x30, u32::MAX);
        disk.write(0x18, disk.read(0x18) | 16);
        disk.write(0x18, disk.read(0x18) | 1);
        let line = pci(address | 0x3c);
        if (line >> 8) & 255 != 1 || line & 255 != 10 || pci(address | 4) & 0x400 != 0 {
            return None;
        }
        HBA = controller;
        disk.write(0x10, u32::MAX);
        write_volatile(controller.add(2), 1);
        if !crate::irq::route(10, 67, true) {
            return None;
        }
        disk.write(0x14, EVENTS);
        write_volatile(controller.add(1), read_volatile(controller.add(1)) | 2);
        // Match the dedicated second GPT partition and its versioned record.
        if !disk.issue(0x25, 2)
            || !disk.matches(
                144,
                &[
                    0x95, 0x6d, 0x30, 0x55, 7, 6, 0x85, 0x48, 0x92, 0x38, 0x2e, 1, 0x81, 10, 0x19,
                    0xa7,
                ],
            )
            || !disk.matches(160, &u64::from(LBA).to_le_bytes())
            || !disk.matches(168, &u64::from(APPS - 1).to_le_bytes())
        {
            return None;
        }
        if disk.discover().is_none() {
            disk.count = 0;
            crate::serial::print(b"WARN extra programs unavailable\r\n");
        }
        Some(disk)
    }

    pub fn load(&mut self, second: bool, image: &mut [[u8; 512]; 17]) -> bool {
        let base = LBA + u32::from(second) * SECTORS;
        for (sector, block) in (base..base + SECTORS).zip(image) {
            if !self.read_sector(sector, block) {
                return false;
            }
        }
        true
    }

    pub(super) fn read_sector(&mut self, sector: u32, bytes: &mut [u8; 512]) -> bool {
        unsafe {
            if !self.issue(0x25, sector) {
                return false;
            }
            for (i, byte) in bytes.iter_mut().enumerate() {
                *byte = read_volatile(self.dma.add(DATA).add(i));
            }
        }
        true
    }

    fn write_sector(&mut self, sector: u32, bytes: &[u8; 512]) -> bool {
        if self.offline || !(LBA..APPS).contains(&sector) {
            return false;
        }
        unsafe {
            for (i, &byte) in bytes.iter().enumerate() {
                write_volatile(self.dma.add(DATA).add(i), byte);
            }
            self.issue(0x35, sector)
        }
    }

    pub fn flush(&mut self) -> bool {
        unsafe { self.issue(0xea, 0) }
    }

    // Present only in the disposable power-interruption test image.
    #[cfg(power_test)]
    fn boundary(&self, stage: &[u8]) -> bool {
        crate::serial::print(stage);
        loop {
            match crate::serial::receive() {
                Some(b'+') => return false,
                Some(b'?') => return true,
                Some(b'!') => {
                    // Exercise timeout without modifying the command or its data.
                    unsafe {
                        self.write(0x14, 0);
                    }
                    return false;
                }
                _ => core::hint::spin_loop(),
            }
        }
    }

    #[cfg(power_test)]
    fn damage(&mut self, sector: u32, expected: &[u8; 512]) -> bool {
        let mut changed = *expected;
        changed[511] ^= 1;
        self.write_sector(sector, &changed) && self.flush()
    }

    fn verify_sector(&mut self, sector: u32, expected: &[u8; 512]) -> bool {
        // The single DMA buffer is exclusively owned until the next command.
        unsafe { self.issue(0x25, sector) && self.matches(0, expected) }
    }

    pub fn unchanged(&mut self, second: bool, image: &[[u8; 512]; 17]) -> bool {
        let base = LBA + u32::from(second) * SECTORS;
        (base..base + SECTORS)
            .zip(image)
            .all(|(sector, block)| self.verify_sector(sector, block))
    }

    pub fn save(&mut self, second: bool, image: &[[u8; 512]; 17]) -> Result<(), &'static [u8]> {
        const WRITE: &[u8] = b"FAIL write-or-flush\r\n";
        let base = LBA + u32::from(second) * SECTORS;
        let records = (base + 1..base + SECTORS).zip(&image[1..]);
        for (sector, block) in records.clone() {
            if !self.write_sector(sector, block) {
                return Err(WRITE);
            }
        }
        #[cfg(power_test)]
        self.boundary(b"CUT data-pending\r\n");
        if !self.flush() {
            return Err(WRITE);
        }
        #[cfg(power_test)]
        if self.boundary(b"CUT data-flushed\r\n") && !self.damage(base + 16, &image[16]) {
            return Err(WRITE);
        }
        // Keep the current slot intact. Publish the generation only when all
        // data in the other slot matches the image used to compute its CRC.
        for (sector, block) in records {
            if !self.verify_sector(sector, block) {
                return Err(b"FAIL snapshot-data-readback\r\n");
            }
        }
        if !self.write_sector(base, &image[0]) {
            return Err(WRITE);
        }
        #[cfg(power_test)]
        self.boundary(b"CUT header-pending\r\n");
        if !self.flush() {
            return Err(WRITE);
        }
        #[cfg(power_test)]
        if self.boundary(b"CUT header-flushed\r\n") && !self.damage(base, &image[0]) {
            return Err(WRITE);
        }
        if !self.verify_sector(base, &image[0]) {
            return Err(b"FAIL snapshot-header-readback\r\n");
        }
        Ok(())
    }
}

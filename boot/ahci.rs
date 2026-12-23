//! Single-owner interrupt-driven AHCI for the VirtualBox ICH8 controller, port zero.
//! Uses inherited identity mappings only. Never point this build at physical media.
use super::{Program, APPS, EXTRA, LBA, SECTORS};
use crate::buffer::{Buffered, Bulk, Span, READS, RUN, WRITES};
use crate::volume::BLOCK;
use core::{
    arch::asm,
    ptr::{addr_of_mut, read_volatile, write_volatile},
    sync::atomic::{fence, AtomicBool, AtomicU32, Ordering},
};

const DATA: usize = 2048;
#[repr(align(4096))]
struct Page([u8; 4096]);
static mut DMA: Page = Page([0; 4096]);
/// Runs of the home volume: one to write and one read ahead.
#[repr(align(4096))]
struct Runs([[u8; RUN * BLOCK]; 2]);
static mut BULK: Runs = Runs([[0; RUN * BLOCK]; 2]);

unsafe fn pci(address: u32) -> u32 {
    let value;
    asm!("out dx, eax", in("dx") 0xcf8u16, in("eax") address);
    asm!("in eax, dx", in("dx") 0xcfcu16, out("eax") value);
    value
}

const ERRORS: u32 = 0x7d000000;
const EVENTS: u32 = ERRORS | 1; // Device-to-host register FIS or error.
/// Timer ticks before a command counts as lost: about 30 seconds, because a
/// host drive may have to wake up first. The power test does not wait so long.
const PATIENCE: u64 = if cfg!(power_test) { 256 } else { 1875 };
static mut HBA: *mut u32 = core::ptr::null_mut();
static STATUS: AtomicU32 = AtomicU32::new(0);
static COMPLETED: AtomicU32 = AtomicU32::new(0);
/// Set after a command fails. Nothing is sent to the disk any more.
static OFFLINE: AtomicBool = AtomicBool::new(false);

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

/// Registers and command memory. One command runs at a time.
#[derive(Clone, Copy)]
struct Port {
    registers: *mut u32,
    dma: *mut u8,
}

pub struct Disk {
    pub(super) extra: [Program; EXTRA],
    pub(super) count: usize,
    port: Port,
}

impl Port {
    unsafe fn read(&self, offset: usize) -> u32 {
        read_volatile(self.registers.add(offset / 4))
    }
    unsafe fn write(&self, offset: usize, value: u32) {
        write_volatile(self.registers.add(offset / 4), value);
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
    unsafe fn issue(&self, opcode: u8, sector: u32, count: usize, data: u32) -> bool {
        if OFFLINE.load(Ordering::Relaxed) || !self.wait_clear(0x20, 0x88) {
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
        write_volatile(table.add(3), if flush { 0 } else { count as u32 });
        write_volatile(table.add(32), data);
        write_volatile(table.add(35), (count.max(1) as u32).wrapping_mul(512).wrapping_sub(1));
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
            if crate::task::ticks().wrapping_sub(start) >= PATIENCE {
                crate::serial::print(b"FAIL ahci-irq-timeout\r\n");
                break;
            }
            // No task switch from kernel mode. STI delays delivery through HLT.
            asm!("sti", "hlt", "cli");
        }
        // A late completion must never race a new user of the DMA page.
        self.write(0x14, 0);
        OFFLINE.store(true, Ordering::Relaxed);
        false
    }
}

#[cfg(power_test)]
impl Port {
    // Present only in the disposable power-interruption test image.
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
}

impl Disk {
    unsafe fn issue(&mut self, opcode: u8, sector: u32) -> bool {
        self.port.issue(opcode, sector, 1, self.port.dma as u32 | DATA as u32)
    }

    unsafe fn matches(&self, offset: usize, expected: &[u8]) -> bool {
        expected
            .iter()
            .enumerate()
            .all(|(i, &v)| read_volatile(self.port.dma.add(DATA).add(offset).add(i)) == v)
    }

    pub unsafe fn mount() -> Option<Self> {
        let address = (0..256u32)
            .map(|slot| 0x80000000 | (slot << 8))
            .find(|&a| pci(a) == 0x28298086)?;
        let bar = pci(address | 0x24);
        let dma = addr_of_mut!(DMA.0).cast::<u8>();
        let bulk = addr_of_mut!(BULK.0) as usize;
        if bar < 0x1000 || bar & 15 != 0 || dma as usize > 0xfffff000 || bulk > 0xffe00000 || pci(address | 4) & 6 != 6 {
            return None;
        }
        let controller = bar as *mut u32;
        if read_volatile(controller.add(1)) & 0x80000000 == 0
            || read_volatile(controller.add(3)) & 1 == 0
        {
            return None;
        }
        let mut disk = Disk {
            extra: [Program {
                name: [0; 16],
                checksum: [0; 4],
            }; EXTRA],
            count: 0,
            port: Port { registers: controller.add(64), dma },
        };
        let port = disk.port;
        if port.read(0x28) & 15 != 3 {
            return None;
        }
        port.write(0x18, port.read(0x18) & !1);
        if !port.wait_clear(0x18, 1 << 15) {
            return None;
        }
        port.write(0x18, port.read(0x18) & !16);
        if !port.wait_clear(0x18, 1 << 14) || port.read(0x38) != 0 {
            return None;
        }
        port.write(0x14, 0);
        port.write(0, dma as u32);
        port.write(4, 0);
        port.write(8, dma as u32 | 1024);
        port.write(12, 0);
        port.write(0x30, u32::MAX);
        port.write(0x18, port.read(0x18) | 16);
        port.write(0x18, port.read(0x18) | 1);
        let line = pci(address | 0x3c);
        if (line >> 8) & 255 != 1 || line & 255 != 10 || pci(address | 4) & 0x400 != 0 {
            return None;
        }
        HBA = controller;
        port.write(0x10, u32::MAX);
        write_volatile(controller.add(2), 1);
        if !crate::irq::route(10, 67, true) {
            return None;
        }
        port.write(0x14, EVENTS);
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
                *byte = read_volatile(self.port.dma.add(DATA).add(i));
            }
        }
        true
    }

    fn write_sector(&mut self, sector: u32, bytes: &[u8; 512]) -> bool {
        if !(LBA..APPS).contains(&sector) {
            return false;
        }
        unsafe {
            for (i, &byte) in bytes.iter().enumerate() {
                write_volatile(self.port.dma.add(DATA).add(i), byte);
            }
            self.issue(0x35, sector)
        }
    }

    pub fn flush(&mut self) -> bool {
        unsafe { self.issue(0xea, 0) }
    }

    #[cfg(power_test)]
    fn boundary(&self, stage: &[u8]) -> bool {
        self.port.boundary(stage)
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

/// The home partition, behind buffers that join neighboring blocks.
pub struct Partition {
    port: Option<Port>,
    start: u32,
}
pub type Store = Buffered<Partition>;

const HOME_TYPE: [u8; 16] = [
    0xcd, 0xc5, 0x43, 0x3a, 0x95, 0x8b, 0x99, 0x4d, 0x90, 0x47, 0x8a, 0x93, 0xda, 0x11,
    0x96, 0x44,
];

impl Store {
    pub const NONE: Self = Self::new(Partition { port: None, start: 0 }, 0);

    /// Find the fourth partition. Older disks do not have it.
    pub fn open(&mut self, disk: &mut Disk) -> Option<u32> {
        let mut block = [0; 512];
        let field = |block: &[u8; 512], at: usize| {
            block.get(at..).and_then(<[u8]>::first_chunk).map(|b| u64::from_le_bytes(*b))
        };
        if !disk.read_sector(2, &mut block) || !block.get(384..)?.starts_with(&HOME_TYPE) {
            return None;
        }
        let (start, end) = (u32::try_from(field(&block, 416)?).ok()?, u32::try_from(field(&block, 424)?).ok()?);
        let apps = u32::try_from(field(&block, 296)?).ok()?;
        if start <= apps || start % 8 != 0 {
            return None;
        }
        let blocks = end.checked_sub(start)?.checked_add(1)? / 8;
        *self = Self::new(Partition { port: Some(disk.port), start }, blocks);
        Some(blocks)
    }
}

impl Partition {
    fn transfer(&mut self, opcode: u8, span: Span, which: usize) -> bool {
        let Some(sector) = span.first.checked_mul(8).and_then(|n| n.checked_add(self.start)) else { return false };
        let data = self.buffer(which).as_mut_ptr() as u32;
        let Some(port) = &self.port else { return false };
        unsafe { port.issue(opcode, sector, span.count.wrapping_mul(8) as usize, data) }
    }
}

impl Bulk for Partition {
    fn buffer(&mut self, which: usize) -> &mut [u8] {
        let runs = unsafe { &mut *addr_of_mut!(BULK.0) };
        runs.get_mut(which).map_or(&mut [], |run| run)
    }

    fn load(&mut self, span: Span) -> bool {
        self.transfer(0x25, span, READS)
    }

    fn save(&mut self, span: Span) -> bool {
        self.transfer(0x35, span, WRITES)
    }

    fn stopped(&self) -> bool {
        OFFLINE.load(Ordering::Relaxed)
    }

    #[cfg_attr(not(power_test), allow(unused_variables))]
    fn flush(&mut self, header: bool) -> bool {
        let Some(port) = &self.port else { return false };
        #[cfg(power_test)]
        port.boundary(if header { b"CUT home-header-pending\r\n" } else { b"CUT home-data-pending\r\n" });
        let done = unsafe { port.issue(0xea, 0, 0, 0) };
        #[cfg(power_test)]
        if done {
            port.boundary(if header { b"CUT home-header-flushed\r\n" } else { b"CUT home-data-flushed\r\n" });
        }
        done
    }
}

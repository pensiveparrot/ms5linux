//! Single-owner polled AHCI for the VirtualBox ICH8 controller, port zero.
//! Uses inherited identity mappings only. Never point this build at physical media.
use core::{
    arch::asm,
    ptr::{addr_of_mut, read_volatile, write_volatile},
    sync::atomic::{fence, Ordering},
};

const DATA: usize = 2048;
const LBA: u32 = 198656;
const SECTORS: u32 = 17;
const APPS: u32 = LBA + 2 * SECTORS;
const INDEX: &[u8] = include_bytes!("../build/apps.idx");
const RECORD: usize = 21;

pub fn apps() -> impl Iterator<Item = &'static [u8]> {
    INDEX.chunks_exact(RECORD).map(|row| {
        row.get(..16)
            .unwrap_or_default()
            .split(|&c| c == 0)
            .next()
            .unwrap_or_default()
    })
}

pub fn lookup(name: &[u8]) -> Option<usize> {
    for (slot, app) in (0..INDEX.len() / RECORD).zip(apps()) {
        if app == name {
            return Some(slot);
        }
    }
    None
}

pub fn reads_file(slot: usize) -> bool {
    INDEX
        .chunks_exact(RECORD)
        .nth(slot)
        .and_then(|row| row.last())
        == Some(&1)
}

#[repr(align(4096))]
struct Page([u8; 4096]);
static mut DMA: Page = Page([0; 4096]);

unsafe fn pci(address: u32) -> u32 {
    let value;
    asm!("out dx, eax", in("dx") 0xcf8u16, in("eax") address);
    asm!("in eax, dx", in("dx") 0xcfcu16, out("eax") value);
    value
}

pub struct Disk {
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
        if !self.wait_clear(0x20, 0x88) {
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
        self.write(0x10, u32::MAX);
        fence(Ordering::SeqCst);
        self.write(0x38, 1);
        let ok = self.wait_clear(0x38, 1)
            && self.read(0x10) & 0x7d000000 == 0
            && self.read(0x20) & 1 == 0;
        fence(Ordering::SeqCst);
        ok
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

    // Only this bounded read path reaches the third GPT partition.
    pub fn load_app(
        &mut self,
        slot: usize,
        code: &mut [u8; 4096],
        data: &mut [u8; 4096],
    ) -> Option<usize> {
        let record = INDEX.chunks_exact(RECORD).nth(slot)?;
        let start = APPS + (slot as u32) * 17;
        let end = APPS - 1 + (INDEX.len() / RECORD) as u32 * 17;
        let mut block = [0u8; 512];
        if !self.read_sector(2, &mut block)
            || block[288..296] != u64::from(APPS).to_le_bytes()
            || block[296..304] != u64::from(end).to_le_bytes()
            || !self.read_sector(start, &mut block)
            || &block[..8] != b"MS5APP02"
            || block[12..28] != *record.get(..16)?
        {
            return None;
        }
        let entry = u32::from_le_bytes([block[8], block[9], block[10], block[11]]) as usize;
        if !(4096..8192).contains(&entry) {
            return None;
        }
        let mut crc = crate::fs::crc_update(u32::MAX, &block);
        let chunks = code.chunks_exact_mut(512).chain(data.chunks_exact_mut(512));
        for (sector, chunk) in (start + 1..start + 17).zip(chunks) {
            if !self.read_sector(sector, &mut block) {
                return None;
            }
            crc = crate::fs::crc_update(crc, &block);
            chunk.copy_from_slice(&block);
        }
        if (!crc).to_le_bytes() != *record.get(16..20)? {
            return None;
        }
        Some(crate::task::BASE | entry)
    }

    fn read_sector(&mut self, sector: u32, bytes: &mut [u8; 512]) -> bool {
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
        if !(LBA..APPS).contains(&sector) {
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
    fn boundary(stage: &[u8]) {
        crate::serial::print(stage);
        while crate::serial::poll() != Some(b'+') {
            core::hint::spin_loop();
        }
    }

    pub fn save(&mut self, second: bool, image: &[[u8; 512]; 17]) -> bool {
        let base = LBA + u32::from(second) * SECTORS;
        // Flush all records before publishing the generation and its CRC.
        for (sector, block) in (base + 1..base + SECTORS).zip(&image[1..]) {
            if !self.write_sector(sector, block) {
                return false;
            }
        }
        #[cfg(power_test)]
        Self::boundary(b"CUT data-pending\r\n");
        if !self.flush() {
            return false;
        }
        #[cfg(power_test)]
        Self::boundary(b"CUT data-flushed\r\n");
        if !self.write_sector(base, &image[0]) {
            return false;
        }
        #[cfg(power_test)]
        Self::boundary(b"CUT header-pending\r\n");
        if !self.flush() {
            return false;
        }
        #[cfg(power_test)]
        Self::boundary(b"CUT header-flushed\r\n");
        true
    }
}

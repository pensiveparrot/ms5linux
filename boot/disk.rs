//! Single-owner interrupt-driven AHCI for the VirtualBox ICH8 controller, port zero.
//! Uses inherited identity mappings only. Never point this build at physical media.
use core::{
    arch::asm,
    ptr::{addr_of_mut, read_volatile, write_volatile},
    sync::atomic::{fence, AtomicU32, Ordering},
};

const DATA: usize = 2048;
const LBA: u32 = 198656;
const SECTORS: u32 = 17;
const APPS: u32 = LBA + 2 * SECTORS;
const INDEX: &[u8] = include_bytes!("../build/apps.idx");
const RECORD: usize = 21;

fn builtins<'a>() -> impl Iterator<Item = &'a [u8]> {
    INDEX.chunks_exact(RECORD).map(|row| {
        row.get(..16)
            .unwrap_or_default()
            .split(|&c| c == 0)
            .next()
            .unwrap_or_default()
    })
}

const BUILTINS: usize = INDEX.len() / RECORD;
const EXTRA: usize = 8;

#[derive(Clone, Copy)]
struct Program {
    name: [u8; 16],
    checksum: [u8; 4],
}

impl Program {
    fn name(&self) -> &[u8] {
        self.name.split(|&b| b == 0).next().unwrap_or_default()
    }
    fn parse(header: &[u8; 512]) -> Option<Self> {
        let program = Self {
            name: header[12..28].try_into().ok()?,
            checksum: header[28..32].try_into().ok()?,
        };
        let name = program.name();
        let len = u16::from_le_bytes([header[32], header[33]]) as usize;
        if &header[..8] != b"MS5APP03"
            || name.is_empty()
            || !name.iter().all(u8::is_ascii_alphanumeric)
            || program.name.get(name.len()..)?.iter().any(|&b| b != 0)
            || len > 256
            || header.get(34 + len..)?.iter().any(|&b| b != 0)
        {
            return None;
        }
        Some(program)
    }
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
    extra: [Program; EXTRA],
    count: usize,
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

    pub fn apps(&self) -> impl Iterator<Item = &[u8]> {
        builtins().chain(self.extra.iter().take(self.count).map(Program::name))
    }

    pub fn lookup(&self, name: &[u8]) -> Option<usize> {
        (0..BUILTINS + EXTRA)
            .zip(self.apps())
            .find_map(|(i, candidate)| (candidate == name).then_some(i))
    }

    // GPT3 contains the pinned programs first, then up to eight native images.
    fn extent(&mut self) -> Option<usize> {
        let mut block = [0u8; 512];
        if !self.read_sector(2, &mut block)
            || block[288..296] != u64::from(APPS).to_le_bytes()
            || block[304..312] != (1u64 << 60).to_le_bytes()
        {
            return None;
        }
        let end = u64::from_le_bytes(block[296..304].try_into().ok()?);
        let size = end.checked_sub(u64::from(APPS) - 1)?;
        if size % 17 != 0 {
            return None;
        }
        let count = (size / 17) as usize;
        (BUILTINS..=BUILTINS + EXTRA)
            .contains(&count)
            .then_some(count)
    }

    fn discover(&mut self) -> Option<()> {
        let count = self.extent()?;
        if count > BUILTINS + EXTRA {
            return None;
        }
        for slot in BUILTINS..count {
            let mut block = [0u8; 512];
            if !self.read_sector(APPS + slot as u32 * 17, &mut block) {
                return None;
            }
            let program = Program::parse(&block)?;
            if self.lookup(program.name()).is_some() {
                return None;
            }
            *self.extra.get_mut(slot - BUILTINS)? = program;
            self.count = slot - BUILTINS + 1;
        }
        Some(())
    }

    pub fn load_app(
        &mut self,
        slot: usize,
        code: &mut [u8; 4096],
        data: &mut [u8; 4096],
        tls: &mut [u8; 4096],
    ) -> Option<usize> {
        if self.count > EXTRA || slot >= BUILTINS + self.count || slot >= self.extent()? {
            return None;
        }
        let start = APPS + (slot as u32) * 17;
        let mut block = [0u8; 512];
        if !self.read_sector(start, &mut block) {
            return None;
        }
        let expected: [u8; 4] = if slot < BUILTINS {
            let record = INDEX.chunks_exact(RECORD).nth(slot)?;
            if &block[..8] != b"MS5APP02" || block[12..28] != *record.get(..16)? {
                return None;
            }
            record.get(16..20)?.try_into().ok()?
        } else {
            let saved = self.extra.get(slot - BUILTINS)?;
            let program = Program::parse(&block)?;
            if program.name != saved.name || program.checksum != saved.checksum {
                return None;
            }
            let len = u16::from_le_bytes([block[32], block[33]]) as usize;
            tls.get_mut(..len)?
                .copy_from_slice(block.get(34..34 + len)?);
            block[28..32].fill(0);
            saved.checksum
        };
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
        if (!crc).to_le_bytes() != expected {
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
    fn boundary(&self, stage: &[u8]) {
        crate::serial::print(stage);
        loop {
            match crate::serial::receive() {
                Some(b'+') => return,
                Some(b'!') => {
                    // Exercise timeout without modifying the command or its data.
                    unsafe {
                        self.write(0x14, 0);
                    }
                    return;
                }
                _ => core::hint::spin_loop(),
            }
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
        self.boundary(b"CUT data-pending\r\n");
        if !self.flush() {
            return false;
        }
        #[cfg(power_test)]
        self.boundary(b"CUT data-flushed\r\n");
        if !self.write_sector(base, &image[0]) {
            return false;
        }
        #[cfg(power_test)]
        self.boundary(b"CUT header-pending\r\n");
        if !self.flush() {
            return false;
        }
        #[cfg(power_test)]
        self.boundary(b"CUT header-flushed\r\n");
        true
    }
}

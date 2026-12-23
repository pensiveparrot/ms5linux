//! Optical boot uses an embedded program catalog and a volatile root.
//! No PCI storage probe, AHCI command or firmware disk service is available here.
use super::{Program, APPS, BUILTINS, EXTRA};
use crate::{
    page::Page,
    volume::{Block, Device, BLOCK, LEAST},
};

const PROGRAMS: &[u8] = include_bytes!("../build/live/programs.bin");
const _: () = assert!(PROGRAMS.len() == BUILTINS * 17 * 512);

pub struct Disk {
    pub(super) extra: [Program; EXTRA],
    pub(super) count: usize,
}

pub fn completions() -> u32 {
    0
}
pub unsafe fn interrupt() {}

impl Disk {
    pub unsafe fn mount() -> Option<Self> {
        Some(Self {
            extra: [Program {
                name: [0; 16],
                checksum: [0; 4],
            }; EXTRA],
            count: 0,
        })
    }

    pub(super) fn extent(&mut self) -> Option<usize> {
        Some(BUILTINS)
    }

    pub(super) fn read_sector(&mut self, sector: u32, bytes: &mut [u8; 512]) -> bool {
        let Some(index) = sector.checked_sub(APPS) else {
            return false;
        };
        let Some(source) = PROGRAMS.chunks_exact(512).nth(index as usize) else {
            return false;
        };
        bytes.copy_from_slice(source);
        true
    }
}

/// First generation of the home volume, as pairs of block number and contents.
#[cfg(not(recovery))]
const HOME: &[u8] = include_bytes!("../build/home.bin");
#[cfg(recovery)]
const HOME: &[u8] = &[];

/// Frames that stay free for programs, drawing and virtual disks.
const KEPT: usize = 16384;
const TABLE: usize = BLOCK / 8;

/// Home volume in memory. A block takes a page only while something uses it.
pub struct Store {
    tables: [Option<Page>; TABLE],
}

impl Store {
    pub const NONE: Self = Self { tables: [const { None }; TABLE] };

    pub fn open(&mut self, _disk: &mut Disk) -> Option<u32> {
        // A quarter of the memory at most. Free pages limit it further.
        let capacity = (unsafe { crate::frames::total() } / 4).min(TABLE * TABLE) as u32;
        for record in HOME.chunks_exact(4 + BLOCK) {
            let (number, data) = record.split_first_chunk::<4>()?;
            self.write(u32::from_le_bytes(*number), data.first_chunk()?).then_some(())?;
        }
        (!HOME.is_empty() && capacity >= LEAST).then_some(capacity)
    }

    fn entry(&mut self, block: u32) -> Option<&mut [u8; 8]> {
        let table = self.tables.get_mut(block as usize / TABLE)?.as_mut()?;
        table.get_mut(block as usize % TABLE * 8..)?.first_chunk_mut()
    }

    fn page(&mut self, block: u32) -> usize {
        self.entry(block).map_or(0, |entry| usize::from_le_bytes(*entry))
    }
}

impl Device for Store {
    fn read(&mut self, block: u32, data: &mut Block) -> bool {
        match self.page(block) {
            0 => data.fill(0),
            page => *data = unsafe { *(page as *const Block) },
        }
        true
    }

    fn write(&mut self, block: u32, data: &Block) -> bool {
        let mut page = self.page(block);
        if page == 0 {
            let Some(table) = self.tables.get_mut(block as usize / TABLE) else { return false };
            if table.is_none() {
                *table = Page::new();
            }
            let Some(fresh) = (unsafe { crate::frames::take_raw() }) else { return false };
            page = fresh;
            match self.entry(block) {
                Some(entry) => *entry = page.to_le_bytes(),
                None => {
                    unsafe { crate::frames::release(page) };
                    return false;
                }
            }
        }
        unsafe { *(page as *mut Block) = *data };
        true
    }

    fn flush(&mut self) -> bool {
        true
    }

    fn discard(&mut self, block: u32) {
        let page = self.page(block);
        if page != 0 {
            if let Some(entry) = self.entry(block) {
                *entry = [0; 8];
            }
            unsafe { crate::frames::release(page) };
        }
    }

    fn room(&self) -> u32 {
        unsafe { crate::frames::free() }.saturating_sub(KEPT) as u32
    }
}

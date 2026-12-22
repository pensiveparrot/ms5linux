//! Optical boot uses an embedded program catalog and a volatile root.
//! No PCI storage probe, AHCI command or firmware disk service is available here.
use super::{Program, APPS, BUILTINS, EXTRA};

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

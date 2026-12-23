//! Shared native program catalog and image verification.
#[cfg(not(live))]
#[path = "ahci.rs"]
mod backend;
#[cfg(live)]
#[path = "live.rs"]
mod backend;
pub use backend::{completions, interrupt, Disk, Store};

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

impl Disk {
    pub fn apps(&self) -> impl Iterator<Item = &[u8]> {
        builtins().chain(self.extra.iter().take(self.count).map(Program::name))
    }

    pub fn lookup(&self, name: &[u8]) -> Option<usize> {
        (0..BUILTINS + EXTRA)
            .zip(self.apps())
            .find_map(|(i, candidate)| (candidate == name).then_some(i))
    }

    #[cfg(not(live))]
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

    #[cfg(not(live))]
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
}

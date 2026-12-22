//! Save a bounded sparse RAM disk in one MS5FS002 snapshot.
//! The shell owns the pipeline workspace exclusively during these commands.
use super::{Scratch, Status, SECTOR};
use crate::fs::{crc_update, decimal, print, store, unpack, valid_name, Review, Root, Snapshot, TEXT_BYTES};

const MAGIC: &[u8; 8] = b"MS5RAM01";
const HEADER: usize = 20;
const RECORD: usize = 688; // Base64 of little-endian LBA and 512 bytes.
const ARCHIVE_LIMIT: usize = (32 * TEXT_BYTES - HEADER) / RECORD;
const INVALID: &[u8] = b"error: invalid or incomplete RAM disk archive\r\n";
const BAD_NAME: &[u8] = b"error: archive name must be a valid filename of at most 13 bytes\r\n";
const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

// Header fields and sector records are multiples of three. No padding.
fn encode(raw: &[u8], text: &mut [u8]) {
    for (src, dst) in raw.chunks_exact(3).zip(text.chunks_exact_mut(4)) {
        let n = u32::from_be_bytes([0, src[0], src[1], src[2]]);
        for (out, shift) in dst.iter_mut().zip([18, 12, 6, 0]) {
            *out = BASE64[((n >> shift) & 63) as usize];
        }
    }
}

fn decode(text: &[u8], raw: &mut [u8]) -> Status {
    for (src, dst) in text.chunks_exact(4).zip(raw.chunks_exact_mut(3)) {
        let mut n = 0u32;
        for ch in src {
            let digit = BASE64.iter().position(|b| b == ch).ok_or(INVALID)?;
            n = (n << 6) | digit as u32;
        }
        dst.copy_from_slice(&n.to_be_bytes()[1..]);
    }
    Ok(())
}

fn part(name: &[u8], index: usize) -> [u8; 16] {
    let mut key = [0; 16];
    let suffix = [b'.', b'0' + (index / 10 % 10) as u8, b'0' + (index % 10) as u8];
    let tail = if index == 0 { &[][..] } else { &suffix[..] };
    for (out, &byte) in key.iter_mut().zip(name.iter().chain(tail)) {
        *out = byte;
    }
    key
}

fn checksum(header: &[u8; 9], records: &[u8]) -> u32 {
    !crc_update(crc_update(u32::MAX, &header[..5]), records)
}

impl Scratch {
    fn archive(&self, workspace: &mut [u8]) -> Result<usize, &'static [u8]> {
        let count = self.occupied();
        if count > ARCHIVE_LIMIT {
            return Err(b"error: archive holds at most 11 nonzero sectors\r\n");
        }
        workspace.fill(0);
        let size = HEADER.saturating_add(count.saturating_mul(RECORD));
        let output = workspace.get_mut(..size).ok_or(INVALID)?;
        let (prefix, records) = output.split_at_mut_checked(HEADER).ok_or(INVALID)?;
        for (&lba, record) in self.keys.iter().flatten().zip(records.chunks_exact_mut(RECORD)) {
            let mut raw = [0; 4 + SECTOR];
            raw[..4].copy_from_slice(&lba.to_le_bytes());
            self.read(lba, (&mut raw[4..]).try_into().map_err(|_| INVALID)?)?;
            encode(&raw, record);
        }
        let mut header = [0; 9];
        header[..4].copy_from_slice(&self.sectors.to_le_bytes());
        header[4] = count as u8;
        let crc = checksum(&header, records);
        header[5..].copy_from_slice(&crc.to_le_bytes());
        let (magic, fields) = prefix.split_at_mut_checked(8).ok_or(INVALID)?;
        magic.copy_from_slice(MAGIC);
        encode(&header, fields);
        Ok(size)
    }

    fn from_archive(header: &[u8; 9], records: &[u8]) -> Result<Self, &'static [u8]> {
        let sectors = u32::from_le_bytes(header[..4].try_into().map_err(|_| INVALID)?);
        if !(2048..=536870912).contains(&sectors) || sectors % 2048 != 0
            || header[5..] != checksum(header, records).to_le_bytes()
        {
            return Err(INVALID);
        }
        let mut disk = Self::blank(sectors);
        for record in records.chunks_exact(RECORD) {
            let mut raw = [0; 4 + SECTOR];
            decode(record, &mut raw)?;
            let lba = u32::from_le_bytes(raw[..4].try_into().map_err(|_| INVALID)?);
            let data = &raw[4..];
            if lba >= sectors || disk.keys.contains(&Some(lba)) || data.iter().all(|&b| b == 0) {
                return Err(INVALID);
            }
            disk.write(lba, data.try_into().map_err(|_| INVALID)?)?;
        }
        Ok(disk)
    }
}

fn read_archive(snapshot: &Snapshot, workspace: &mut [u8], name: &[u8])
    -> Result<(Scratch, usize), &'static [u8]>
{
    if !valid_name(name) || name.len() > 13 {
        return Err(BAD_NAME);
    }
    let first = Root::file_bytes(snapshot, name).ok_or(&b"error: absent\r\n"[..])?;
    let mut header = [0; 9];
    decode(first.strip_prefix(MAGIC).and_then(|s| s.get(..12)).ok_or(INVALID)?, &mut header)?;
    let count = header[4] as usize;
    if count > ARCHIVE_LIMIT {
        return Err(INVALID);
    }
    let size = HEADER + count * RECORD;
    let archive = workspace.get_mut(..size).ok_or(INVALID)?;
    for (i, dst) in (0..32).zip(archive.chunks_mut(TEXT_BYTES)) {
        let src = Root::file_bytes(snapshot, unpack(&part(name, i))).ok_or(INVALID)?;
        if src.len() != dst.len() {
            return Err(INVALID);
        }
        dst.copy_from_slice(src);
    }
    let records = archive.get(HEADER..).ok_or(INVALID)?;
    let disk = Scratch::from_archive(&header, records)?;
    Ok((disk, size.saturating_add(TEXT_BYTES - 1) / TEXT_BYTES))
}

impl Root {
    fn archive_source(&mut self, previous: bool)
        -> Result<(&Snapshot, &mut [u8], &mut super::Table), &'static [u8]>
    {
        let snapshot = if previous {
            if !self.has_previous {
                return Err(b"error: no previous snapshot\r\n");
            }
            &*self.previous
        } else {
            &*self.current
        };
        Ok((snapshot, self.pipeline, self.handles))
    }

    pub(in crate::fs) fn restore_media(&mut self, name: &[u8], previous: bool)
        -> Result<u32, &'static [u8]>
    {
        let (snapshot, workspace, handles) = self.archive_source(previous)?;
        handles.store_disk(|_| read_archive(snapshot, workspace, name).map(|(disk, _)| disk))
    }

    pub(in crate::fs) fn list_archives(&mut self, previous: bool) -> Status {
        let (snapshot, workspace, _) = self.archive_source(previous)?;
        print(b"Archive generation=");
        decimal(snapshot.version());
        print(b"\r\n");
        let mut valid = 0u32;
        let mut invalid = 0u32;
        for file in &snapshot.files {
            if !file.text.starts_with(MAGIC) {
                continue;
            }
            let name = unpack(&file.name);
            match read_archive(snapshot, workspace, name) {
                Ok((disk, parts)) => {
                    print(name);
                    print(b" MiB=");
                    decimal(disk.sectors / 2048);
                    print(b" nonzero=");
                    decimal(disk.occupied() as u32);
                    print(b" files=");
                    decimal(parts as u32);
                    print(b"\r\n");
                    valid = valid.saturating_add(1);
                }
                Err(super::OOM) => return Err(super::OOM),
                Err(_) => {
                    print(b"Invalid archive: ");
                    print(name);
                    print(b"\r\n");
                    invalid = invalid.saturating_add(1);
                }
            }
        }
        print(b"Archives valid=");
        decimal(valid);
        print(b" invalid=");
        decimal(invalid);
        print(b"\r\n");
        Ok(())
    }

    pub(in crate::fs) fn remove_archive(
        &mut self, name: &[u8], confirm: bool, reviewed: Option<Review>,
    ) -> Status {
        if !valid_name(name) || name.len() > 13 {
            return Err(BAD_NAME);
        }
        let request = Review::RemoveArchive(part(name, 0));
        if confirm {
            if reviewed != Some(request) {
                return Err(b"error: preview removal of this archive first\r\n");
            }
            let (_, parts) = read_archive(self.current, self.pipeline, name)?;
            self.publish_media(name, parts, 0);
            return Ok(());
        }
        let (_, parts) = read_archive(self.current, self.pipeline, name)?;
        print(b"Remove archive files=");
        decimal(parts as u32);
        print(b"\r\n");
        for i in 0..parts {
            print(unpack(&part(name, i)));
            print(b"\r\n");
        }
        print(b"To remove, type vm media remove ");
        print(name);
        print(b" confirm\r\n");
        self.review = Some(request);
        Ok(())
    }

    // Only a fully validated archive can contribute reusable slots.
    fn stage_media(&mut self, id: u32, name: &[u8], old: usize) -> Result<usize, &'static [u8]> {
        let size = self.handles.detached(id)?.archive(self.pipeline)?;
        let parts = size.saturating_add(TEXT_BYTES - 1) / TEXT_BYTES;
        for i in old..parts {
            if self.read(unpack(&part(name, i))).is_some() {
                return Err(b"error: archive filename exists\r\n");
            }
        }
        let extra = parts.saturating_sub(old);
        if self.current.files.iter().filter(|f| f.name[0] == 0).take(extra).count() < extra {
            return Err(b"error: insufficient free file slots for archive\r\n");
        }
        Ok(parts)
    }

    fn publish_media(&mut self, name: &[u8], old: usize, parts: usize) {
        self.preserve();
        for file in &mut self.current.files {
            if (0..old).any(|i| file.name == part(name, i)) {
                file.name.fill(0);
                file.text.fill(0);
            }
        }
        let slots = self.current.files.iter_mut().filter(|f| f.name[0] == 0);
        let chunks = self.pipeline.chunks_exact(TEXT_BYTES).take(parts);
        for (i, (file, bytes)) in (0..32).zip(slots.zip(chunks)) {
            file.name = part(name, i);
            store(&mut file.text, bytes);
        }
        self.publish();
    }

    pub(in crate::fs) fn save_media(&mut self, id: u32, name: &[u8]) -> Status {
        if !valid_name(name) || name.len() > 13 {
            return Err(BAD_NAME);
        }
        let parts = self.stage_media(id, name, 0)?;
        self.publish_media(name, 0, parts);
        Ok(())
    }

    pub(in crate::fs) fn update_media(
        &mut self, id: u32, name: &[u8], confirm: bool, reviewed: Option<Review>,
    ) -> Status {
        if !valid_name(name) || name.len() > 13 {
            return Err(BAD_NAME);
        }
        let request = Review::Archive(id, part(name, 0));
        if confirm && reviewed != Some(request) {
            return Err(b"error: preview this disk and archive first\r\n");
        }
        let (saved, old) = read_archive(self.current, self.pipeline, name)?;
        let changed = saved.differences(self.handles.detached(id)?)?;
        if changed == 0 {
            print(b"Archive unchanged\r\n");
            return Ok(());
        }
        let parts = self.stage_media(id, name, old)?;
        if confirm {
            self.publish_media(name, old, parts);
        } else {
            print(b"Changed sectors=");
            decimal(changed);
            print(b" file slots=");
            decimal(old as u32);
            print(b" -> ");
            decimal(parts as u32);
            print(b"\r\nTo replace, type vm media update ");
            decimal(id);
            print(b" ");
            print(name);
            print(b" confirm\r\n");
            self.review = Some(Review::Archive(id, part(name, 0)));
        }
        Ok(())
    }
}

//! Flat text filesystem. Each sector is a full independent snapshot.
//! Publish only after the inactive sector has been written and flushed.
use crate::{disk::Disk, serial::print};

pub fn crc_update(mut crc: u32, bytes: &[u8]) -> u32 {
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ if crc & 1 != 0 { 0xedb88320 } else { 0 };
        }
    }
    crc
}

const MAGIC: &[u8; 8] = b"MS5FS001";

#[repr(C)]
struct File {
    name: [u8; 16],
    text: [u8; 80],
}

fn unpack(field: &[u8]) -> &[u8] {
    field.split(|&b| b == 0).next().unwrap_or_default()
}

fn valid_name(name: &[u8]) -> bool {
    (1..=16).contains(&name.len())
        && name != b"."
        && name != b".."
        && name
            .iter()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'_'))
}

fn store(field: &mut [u8], bytes: &[u8]) {
    for (out, val) in field
        .iter_mut()
        .zip(bytes.iter().copied().chain(core::iter::repeat(0)))
    {
        *out = val;
    }
}

#[repr(C)]
struct Snapshot {
    magic: [u8; 8],
    generation: [u8; 4],
    reserved: [u8; 16],
    files: [File; 5],
    checksum: [u8; 4],
}

impl Snapshot {
    // All fields are byte arrays. No padding or invalid bit patterns.
    fn decode(raw: [u8; 512]) -> Self {
        unsafe { core::mem::transmute(raw) }
    }

    fn bytes(&self) -> &[u8; 512] {
        unsafe { &*(self as *const Self as *const [u8; 512]) }
    }

    fn crc(&self) -> [u8; 4] {
        (!crc_update(u32::MAX, &self.bytes()[..508])).to_le_bytes()
    }

    fn valid(&self) -> bool {
        if &self.magic != MAGIC || self.checksum != self.crc() || self.reserved != [0; 16] {
            return false;
        }
        for (i, file) in self.files.iter().enumerate() {
            let name = unpack(&file.name);
            let value = unpack(&file.text);
            if file.name.iter().skip(name.len()).any(|&c| c != 0)
                || file.text.iter().skip(value.len()).any(|&c| c != 0)
                || !value.iter().all(|v| (32..=126).contains(v))
            {
                return false;
            }
            if name.is_empty() {
                if !value.is_empty() {
                    return false;
                }
            } else if !valid_name(name)
                || value.is_empty()
                || self.files.iter().take(i).any(|f| f.name == file.name)
            {
                return false;
            }
        }
        true
    }

    fn version(&self) -> u32 {
        u32::from_le_bytes(self.generation)
    }
}

pub struct Root {
    disk: Disk,
    current: Snapshot,
    second: bool,
}

impl Root {
    pub fn read(&self, name: &[u8]) -> Option<&[u8]> {
        if !valid_name(name) {
            return None;
        }
        self.current
            .files
            .iter()
            .find(|f| unpack(&f.name) == name)
            .map(|f| unpack(&f.text))
    }

    pub fn load_app(
        &mut self,
        slot: usize,
        code: &mut [u8; 4096],
        data: &mut [u8; 4096],
    ) -> Option<usize> {
        self.disk.load_app(slot, code, data)
    }

    pub fn mount(mut disk: Disk) -> Option<Self> {
        let mut raw = [0; 512];
        if !disk.load(false, &mut raw) {
            return None;
        }
        let a = Snapshot::decode(raw);
        if !disk.load(true, &mut raw) {
            return None;
        }
        let b = Snapshot::decode(raw);
        let second = match (a.valid(), b.valid()) {
            (false, false) => return None,
            (true, true) => {
                if a.version() == b.version() && a.bytes() != b.bytes() {
                    return None;
                }
                b.version() > a.version()
            }
            (_, good_b) => {
                print(b"WARN recovered single snapshot\r\n");
                good_b
            }
        };
        Some(Self {
            disk,
            current: if second { b } else { a },
            second,
        })
    }

    pub fn command(&mut self, line: &[u8]) {
        if line == b"ls" {
            for file in &self.current.files {
                let name = unpack(&file.name);
                if !name.is_empty() {
                    print(name);
                    print(b"\r\n");
                }
            }
            return;
        }
        let mut parts = line.splitn(3, |&v| v == b' ');
        let op = parts.next().unwrap_or_default();
        let name = parts.next().unwrap_or_default();
        let text = parts.next();
        if !valid_name(name) {
            return print(b"error: invalid name\r\n");
        }
        let files = &mut self.current.files;
        let found = files.iter().position(|f| unpack(&f.name) == name);
        let mut buffer = [0u8; 80];
        let (target, key, value) = match (op, text) {
            (b"cat", None) => {
                if let Some(file) = found.and_then(|i| files.get(i)) {
                    print(unpack(&file.text));
                    return print(b"\r\n");
                }
                return print(b"error: absent\r\n");
            }
            (b"cp" | b"mv", Some(dest)) => {
                if !valid_name(dest) {
                    return print(b"error: invalid name\r\n");
                }
                let Some(source) = found.and_then(|i| files.get(i)) else {
                    return print(b"error: absent\r\n");
                };
                if files.iter().any(|f| unpack(&f.name) == dest) {
                    return print(b"error: exists\r\n");
                }
                buffer = source.text;
                let slot = if op == b"mv" {
                    found
                } else {
                    files.iter().position(|f| f.name[0] == 0)
                };
                (slot, dest, unpack(&buffer))
            }
            (b"append", Some(extra)) if !extra.is_empty() => {
                let Some(source) = found.and_then(|i| files.get(i)) else {
                    return print(b"error: absent\r\n");
                };
                let old = unpack(&source.text);
                if old.len().saturating_add(extra.len()) > buffer.len() {
                    return print(b"error: too long\r\n");
                }
                for (out, &byte) in buffer.iter_mut().zip(old.iter().chain(extra)) {
                    *out = byte;
                }
                (found, name, unpack(&buffer))
            }
            (b"rm", None) if found.is_none() => return print(b"error: absent\r\n"),
            (b"rm", None) => (found, &b""[..], &b""[..]),
            (b"write", Some(data)) if (1..=80).contains(&data.len()) => (
                found.or_else(|| files.iter().position(|f| f.name[0] == 0)),
                name,
                data,
            ),
            _ => return print(b"error: try help\r\n"),
        };
        let Some(file) = target.and_then(|i| files.get_mut(i)) else {
            return print(b"error: full\r\n");
        };
        store(&mut file.name, key);
        store(&mut file.text, value);
        let Some(next) = self.current.version().checked_add(1) else {
            print(b"FAIL generation exhausted\r\n");
            crate::halt();
        };
        self.current.generation = next.to_le_bytes();
        self.current.checksum = self.current.crc();
        if !self.disk.save(!self.second, self.current.bytes()) {
            print(b"FAIL write-or-flush\r\n");
            crate::halt();
        }
        self.second = !self.second;
        print(b"flushed\r\n");
    }
}

//! Offline VM plans in ordinary MS5FS002 text records. No device paths or host commands.
use super::{print, unpack, valid_name, Root};

const MAGIC: &[u8] = b"MS5VM001 ";
const LIMIT: &[u8] = b"Offline profile only. Native VM execution unavailable.\r\n";

fn number(bytes: &[u8], low: u32, high: u32) -> Option<u32> {
    if bytes.first() == Some(&b'0') {
        return None;
    }
    let mut n = 0u32;
    for &byte in bytes {
        if !byte.is_ascii_digit() {
            return None;
        }
        n = n.checked_mul(10)?.checked_add(u32::from(byte - b'0'))?;
    }
    (low..=high).contains(&n).then_some(n)
}

fn settings(data: &[u8]) -> Option<()> {
    let mut words = data.split(|&b| b == b' ');
    number(words.next()?, 1, 256)?;
    number(words.next()?, 512, 1048576)?;
    let kind = words.next()?;
    let size = number(words.next()?, 1, 262144)?;
    if words.next().is_some() {
        return None;
    }
    match kind {
        b"dynamic" | b"fixed" => Some(()),
        b"install" if size == 65536 => Some(()),
        _ => None,
    }
}

fn display(name: &[u8], data: &[u8]) {
    print(name);
    print(b" [vCPU RAM-MiB mode disk-MiB] ");
    print(data);
    print(if data.split(|&b| b == b' ').nth(2) == Some(b"install") {
        b" boot=iso,disk"
    } else {
        b" boot=disk"
    });
    print(b" UEFI AHCI network=off shares=off\r\n");
}

impl Root {
    pub(super) fn profile(&mut self, line: &[u8]) {
        print(LIMIT);
        if line == b"vm list" {
            for file in &self.current.files {
                if let Some(data) = unpack(&file.text).strip_prefix(MAGIC) {
                    if settings(data).is_some() {
                        display(unpack(&file.name), data);
                    }
                }
            }
            return;
        }
        let mut parts = line.splitn(4, |&b| b == b' ').skip(1);
        let op = parts.next();
        let name = parts.next().unwrap_or_default();
        let data = parts.next();
        if !valid_name(name) {
            return print(b"vm list | vm show NAME | vm plan|create NAME CPUS RAM_MiB dynamic|fixed|install DISK_MiB\r\n");
        }
        match (op, data) {
            (Some(b"show"), None) => {
                let Some(file) = self.read(name) else {
                    return print(b"error: absent\r\n");
                };
                let Some(value) = file.strip_prefix(MAGIC).filter(|d| settings(d).is_some()) else {
                    return print(b"error: invalid VM profile\r\n");
                };
                display(name, value);
            }
            (Some(b"plan" | b"create"), Some(value)) if settings(value).is_some() => {
                if self.read(name).is_some() {
                    return print(b"error: exists\r\n");
                }
                display(name, value);
                if op == Some(b"plan") {
                    return print(b"Preview only. Use vm create to save.\r\n");
                }
                let mut record = [0u8; 240];
                for (out, byte) in record.iter_mut().zip(MAGIC.iter().chain(value)) {
                    *out = *byte;
                }
                let slot = self.current.files.iter().position(|f| f.name[0] == 0);
                self.commit(slot, name, unpack(&record));
            }
            _ => print(b"error: invalid VM settings. Type vm for usage.\r\n"),
        }
    }
}

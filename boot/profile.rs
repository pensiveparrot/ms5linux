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

struct Plan<'a> {
    data: &'a [u8],
    capacity: u32,
    allocated: u32,
    installer: bool,
}

fn settings(data: &[u8]) -> Option<Plan<'_>> {
    let mut words = data.split(|&b| b == b' ');
    number(words.next()?, 1, 256)?;
    number(words.next()?, 512, 1048576)?;
    let kind = words.next()?;
    let size = number(words.next()?, 1, 262144)?;
    if words.next().is_some() {
        return None;
    }
    let allocated = match kind {
        b"dynamic" => 0,
        b"fixed" => size,
        b"install" if size == 65536 => 1, // Preparation marker in block zero.
        _ => return None,
    };
    Some(Plan {
        data,
        capacity: size,
        allocated,
        installer: kind == b"install",
    })
}

fn decode(record: &[u8]) -> Option<Plan<'_>> {
    settings(record.strip_prefix(MAGIC)?)
}

fn decimal(n: u32) {
    if n >= 10 {
        decimal(n / 10);
    }
    print(&[b'0' + (n % 10) as u8]);
}

fn estimate(count: u32, capacity: u32, allocated: u32) {
    // Each VDI needs a 2 MiB header and map. At most 32 plans of 262144 MiB.
    let metadata = count.saturating_mul(2);
    print(b"VDI estimate (MiB) virtual=");
    decimal(capacity);
    print(b" initial=");
    decimal(metadata.saturating_add(allocated));
    print(b" maximum=");
    decimal(metadata.saturating_add(capacity));
    print(b"\r\n");
}

fn display(name: &[u8], plan: &Plan) {
    print(name);
    print(b" [vCPU RAM-MiB mode disk-MiB] ");
    print(plan.data);
    print(if plan.installer {
        b" boot=iso,disk"
    } else {
        b" boot=disk"
    });
    print(b" UEFI AHCI network=off shares=off\r\n");
    estimate(1, plan.capacity, plan.allocated);
}

impl Root {
    pub(super) fn profile(&mut self, line: &[u8]) {
        print(LIMIT);
        if line == b"vm list" || line == b"vm space" {
            let (mut count, mut capacity, mut allocated) = (0u32, 0u32, 0u32);
            for file in &self.current.files {
                if let Some(plan) = decode(unpack(&file.text)) {
                    if line == b"vm list" {
                        display(unpack(&file.name), &plan);
                    }
                    count = count.saturating_add(1);
                    capacity = capacity.saturating_add(plan.capacity);
                    allocated = allocated.saturating_add(plan.allocated);
                }
            }
            if line == b"vm space" {
                print(b"Valid saved plans=");
                decimal(count);
                print(b" (host free space unknown)\r\n");
                estimate(count, capacity, allocated);
            }
            return;
        }
        let mut parts = line.splitn(4, |&b| b == b' ').skip(1);
        let op = parts.next();
        let name = parts.next().unwrap_or_default();
        let data = parts.next();
        if !valid_name(name) {
            return print(b"vm list | vm space | vm show NAME | vm plan|create|update NAME CPUS RAM_MiB dynamic|fixed|install DISK_MiB\r\n");
        }
        match (op, data) {
            (Some(b"show"), None) => {
                let Some(file) = self.read(name) else {
                    return print(b"error: absent\r\n");
                };
                let Some(value) = decode(file) else {
                    return print(b"error: invalid VM profile\r\n");
                };
                display(name, &value);
            }
            (Some(b"plan" | b"create" | b"update"), Some(value)) => {
                let Some(plan) = settings(value) else {
                    return print(b"error: invalid VM settings. Type vm for usage.\r\n");
                };
                let files = &self.current.files;
                let found = files.iter().position(|f| unpack(&f.name) == name);
                if let Some(file) = found.and_then(|i| files.get(i)) {
                    if op == Some(b"create") {
                        return print(b"error: exists\r\n");
                    }
                    let Some(old) = decode(unpack(&file.text)) else {
                        return print(b"error: invalid VM profile\r\n");
                    };
                    if old.data == value {
                        return print(b"VM plan unchanged.\r\n");
                    }
                    if op == Some(b"plan") {
                        print(b"Current: ");
                        display(name, &old);
                        print(b"Proposed: ");
                        display(name, &plan);
                        return print(b"Preview only. Use vm update to save.\r\n");
                    }
                } else if op == Some(b"update") {
                    return print(b"error: absent\r\n");
                }
                display(name, &plan);
                if op == Some(b"plan") {
                    return print(b"Preview only. Use vm create to save.\r\n");
                }
                let mut record = [0u8; 240];
                for (out, byte) in record.iter_mut().zip(MAGIC.iter().chain(value)) {
                    *out = *byte;
                }
                let slot = found.or_else(|| files.iter().position(|f| f.name[0] == 0));
                self.commit(slot, name, unpack(&record));
            }
            _ => print(b"error: invalid VM settings. Type vm for usage.\r\n"),
        }
    }
}

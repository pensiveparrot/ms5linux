//! Offline VM plans in ordinary MS5FS002 text records. No device paths or host commands.
use super::{decimal, print, unpack, valid_name, Root};

const MAGIC: &[u8] = b"MS5VM001 ";
const LIMIT: &[u8] = b"Offline profile only. Native VM execution unavailable.\r\n";
const BUDGET_USAGE: &[u8] = b"usage: vm budget VCPUS RAM_MiB VDI_MiB [NAME ...]\r\n";

fn number(bytes: &[u8], low: u32, high: u32) -> Option<u32> {
    if bytes.is_empty() || (bytes.len() > 1 && bytes.first() == Some(&b'0')) {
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
    cpus: u32,
    ram: u32,
    capacity: u32,
    allocated: u32,
    boot: &'static [u8],
}

fn settings(data: &[u8]) -> Option<Plan<'_>> {
    let mut words = data.split(|&b| b == b' ');
    let cpus = number(words.next()?, 1, 256)?;
    let ram = number(words.next()?, 512, 1048576)?;
    let kind = words.next()?;
    let size = number(words.next()?, 0, 262144)?;
    if words.next().is_some() {
        return None;
    }
    let allocated = match kind {
        b"live" if size == 0 => 0,
        b"dynamic" if size > 0 => 0,
        b"fixed" if size > 0 => size,
        b"install" if size == 65536 => 1, // Preparation marker in block zero.
        _ => return None,
    };
    Some(Plan {
        data,
        cpus,
        ram,
        capacity: size,
        allocated,
        boot: match kind {
            b"live" => b"iso",
            b"install" => b"iso,disk",
            _ => b"disk",
        },
    })
}

fn decode(record: &[u8]) -> Option<Plan<'_>> {
    settings(record.strip_prefix(MAGIC)?)
}

pub(super) fn is_plan(record: &[u8]) -> bool {
    decode(record).is_some()
}

#[derive(Default)]
struct Resources {
    count: u32,
    cpus: u32,
    ram: u32,
    capacity: u32,
    initial: u32,
    maximum: u32,
}

impl Resources {
    fn add(&mut self, plan: &Plan) {
        // At most 32 plans, each with 2 MiB of VDI header and map.
        self.count = self.count.saturating_add(1);
        self.cpus = self.cpus.saturating_add(plan.cpus);
        self.ram = self.ram.saturating_add(plan.ram);
        if plan.capacity == 0 {
            return; // A live ISO needs no VDI header or map.
        }
        self.capacity = self.capacity.saturating_add(plan.capacity);
        self.initial = self
            .initial
            .saturating_add(plan.allocated)
            .saturating_add(2);
        self.maximum = self.maximum.saturating_add(plan.capacity).saturating_add(2);
    }

    fn estimate(&self) {
        print(b"VDI estimate (MiB) virtual=");
        decimal(self.capacity);
        print(b" initial=");
        decimal(self.initial);
        print(b" maximum=");
        decimal(self.maximum);
        print(b"\r\n");
    }

    fn report(&self, cpus: u32, ram: u32, disk: u32) {
        print(b"Budget comparison only. Valid plans=");
        decimal(self.count);
        print(b"\r\n");
        for (label, required, available) in [
            (&b"vCPU"[..], self.cpus, cpus),
            (b"RAM MiB", self.ram, ram),
            (b"Initial VDI MiB", self.initial, disk),
            (b"Maximum VDI MiB", self.maximum, disk),
        ] {
            print(label);
            print(b" required=");
            decimal(required);
            if required > available {
                print(b" shortfall=");
                decimal(required.saturating_sub(available));
            } else {
                print(b" remaining=");
                decimal(available.saturating_sub(required));
            }
            print(b"\r\n");
        }
    }
}

fn display(name: &[u8], plan: &Plan) {
    print(name);
    print(b" [vCPU RAM-MiB mode disk-MiB] ");
    print(plan.data);
    print(b" boot=");
    print(plan.boot);
    print(b" UEFI AHCI network=off shares=off\r\n");
    let mut resources = Resources::default();
    resources.add(plan);
    resources.estimate();
}

impl Root {
    fn totals(&self, list: bool) -> Resources {
        let mut total = Resources::default();
        for file in &self.current.files {
            if let Some(plan) = decode(unpack(&file.text)) {
                if list {
                    display(unpack(&file.name), &plan);
                }
                total.add(&plan);
            }
        }
        total
    }

    fn budget(&self, args: &[u8]) {
        let mut words = args.split(|&b| b == b' ');
        let mut limits = [0; 3];
        for value in &mut limits {
            let Some(n) = words.next().and_then(|s| number(s, 0, u32::MAX)) else {
                return print(BUDGET_USAGE);
            };
            *value = n;
        }
        let mut total = Resources::default();
        let mut selected = [false; 32];
        for name in words {
            if !valid_name(name) {
                return print(BUDGET_USAGE);
            }
            let Some((used, file)) = selected
                .iter_mut()
                .zip(&self.current.files)
                .find(|(_, file)| unpack(&file.name) == name)
            else {
                return print(b"error: absent\r\n");
            };
            if *used {
                return print(b"error: duplicate VM plan\r\n");
            }
            let Some(plan) = decode(unpack(&file.text)) else {
                return print(b"error: invalid VM profile\r\n");
            };
            *used = true;
            total.add(&plan);
        }
        if total.count == 0 {
            total = self.totals(false);
        }
        let [cpus, ram, disk] = limits;
        total.report(cpus, ram, disk);
    }

    pub(super) fn profile(&mut self, line: &[u8]) {
        print(LIMIT);
        if let Some(args) = line.strip_prefix(b"vm budget ") {
            return self.budget(args);
        }
        if line == b"vm list" || line == b"vm space" {
            let total = self.totals(line == b"vm list");
            if line == b"vm space" {
                print(b"Valid saved plans=");
                decimal(total.count);
                print(b" (host free space unknown)\r\n");
                total.estimate();
            }
            return;
        }
        let mut parts = line.splitn(4, |&b| b == b' ').skip(1);
        let op = parts.next();
        let name = parts.next().unwrap_or_default();
        let data = parts.next();
        if !valid_name(name) {
            print(BUDGET_USAGE);
            return print(b"vm list | vm space | vm show NAME | vm plan|create|update NAME CPUS RAM_MiB dynamic|fixed|install DISK_MiB or live 0\r\n");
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

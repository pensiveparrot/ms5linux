//! Offline VM plans in ordinary MS5FS002 text records. No device paths or host commands.
use super::{decimal, print, unpack, valid_name, Root};

#[path = "vm_caps.rs"]
mod caps;
use super::{handles::{MediaSource, SectorMode, SerialSource}, serial};

const VIEW_USAGE: &[u8] = b"usage: vm media view [attached] ID LBA\r\nvm media diff LEFT RIGHT [extended]\r\n";
const EDIT_USAGE: &[u8] = b"vm media patch DISK LBA OFFSET FILE [confirm]\r\nvm media verify DISK LBA OFFSET FILE\r\nvm media zero DISK LBA [confirm]\r\n";
const MAGIC: &[u8] = b"MS5VM001 ";
const LIMIT: &[u8] = b"Offline profile only. Native VM execution unavailable.\r\n";
const FIT_USAGE: &[u8] = b"usage: vm fit VCPUS AVAILABLE_RAM_MiB VDI_MiB [NAME ...]\r\n";
const BUDGET_USAGE: &[u8] = b"usage: vm budget VCPUS RAM_MiB VDI_MiB [NAME ...]\r\n";

fn unsigned(bytes: &[u8]) -> Option<usize> {
    if bytes.is_empty() || (bytes.len() > 1 && bytes.first() == Some(&b'0')) {
        return None;
    }
    let mut n = 0usize;
    for &byte in bytes {
        if !byte.is_ascii_digit() {
            return None;
        }
        n = n.checked_mul(10)?.checked_add(usize::from(byte - b'0'))?;
    }
    Some(n)
}

fn number(bytes: &[u8], low: u32, high: u32) -> Option<u32> {
    let n = u32::try_from(unsigned(bytes)?).ok()?;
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

    fn host_memory(&self) -> u32 {
        // Match the offline manager's shared host and per-VM video reserves.
        let video = self.count.saturating_mul(128);
        let reserve = if self.count == 0 { 0 } else { 1024 };
        print(b"Memory MiB guest=");
        decimal(self.ram);
        print(b" video=");
        decimal(video);
        print(b" host=");
        decimal(reserve);
        print(b"\r\n");
        self.ram.saturating_add(video).saturating_add(reserve)
    }

    fn report(&self, cpus: u32, ram: u32, disk: u32, host: bool) {
        let (ram_label, required_ram): (&[u8], u32) = if host {
            (b"Total RAM MiB", self.host_memory())
        } else {
            (b"RAM MiB", self.ram)
        };
        print(b"Budget comparison only. Valid plans=");
        decimal(self.count);
        print(b"\r\n");
        for (label, required, available) in [
            (&b"vCPU"[..], self.cpus, cpus),
            (ram_label, required_ram, ram),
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

fn report_open(result: Result<u32, &'static [u8]>) {
    match result {
        Ok(id) => {
            print(b"Stopped VM handle ");
            decimal(id);
            print(b" (8 KiB backed)\r\n");
        }
        Err(message) => print(message),
    }
}

impl Root {
    fn audit_plans(&self) {
        // Only decoded plans participate in host import name conflicts.
        let mut names = [None; 32];
        let mut valid = 0u32;
        let mut rejected = 0u32;
        for (slot, file) in names.iter_mut().zip(&self.current.files) {
            let text = unpack(&file.text);
            if !text.starts_with(MAGIC) {
                continue;
            }
            let name = unpack(&file.name);
            if is_plan(text) {
                *slot = Some(name);
                valid = valid.saturating_add(1);
            } else {
                print(b"Invalid VM plan: ");
                print(name);
                print(b"\r\n");
                rejected = rejected.saturating_add(1);
            }
        }
        let mut groups = 0u32;
        while let Some(first) = names.iter_mut().find_map(Option::take) {
            let mut conflict = false;
            for slot in &mut names {
                if let Some(name) = *slot {
                    if name.eq_ignore_ascii_case(first) {
                        if !conflict {
                            groups = groups.saturating_add(1);
                            print(b"Host name conflict: ");
                            print(first);
                            conflict = true;
                        }
                        print(b" ");
                        print(name);
                        *slot = None;
                    }
                }
            }
            if conflict {
                print(b"\r\n");
            }
        }
        print(b"VM audit valid=");
        decimal(valid);
        print(b" invalid=");
        decimal(rejected);
        print(b" name-conflict groups=");
        decimal(groups);
        print(b"\r\n");
    }

    fn preview_plan(&self, name: &[u8], proposed: &Plan, replacing: bool) {
        let mut total = Resources::default();
        total.add(proposed);
        let mut free = false;
        for file in &self.current.files {
            let other = unpack(&file.name);
            if other.is_empty() {
                free = true;
            } else if other != name {
                if let Some(plan) = decode(unpack(&file.text)) {
                    total.add(&plan);
                    if other.eq_ignore_ascii_case(name) {
                        print(b"Host name conflict: ");
                        print(other);
                        print(b"\r\n");
                    }
                }
            }
        }
        print(b"Projected valid plans=");
        decimal(total.count);
        print(b" vCPU=");
        decimal(total.cpus);
        print(b"\r\n");
        let ram = total.host_memory();
        print(b"Total RAM MiB=");
        decimal(ram);
        print(b"\r\n");
        total.estimate();
        print(if replacing {
            b"Preview only. Use vm update to save.\r\n"
        } else if free {
            b"Preview only. Use vm create to save.\r\n"
        } else {
            b"Preview only. File table full. Free a slot before creating a plan.\r\n"
        });
    }

    // Resolve the selection from current files on every preview, show or open.
    pub(crate) fn registry(&mut self, index: usize, action: usize) -> usize {
        self.review = None;
        if index >= 32 || !matches!(action, 0..=2 | 32..=95 | 160..=223) {
            return usize::MAX;
        }
        let mut rows = [0usize; 32];
        let mut count = 0usize;
        for (slot, file) in self.current.files.iter().enumerate() {
            if is_plan(unpack(&file.text)) {
                if let Some(row) = rows.get_mut(count) {
                    *row = slot;
                    count = count.saturating_add(1);
                }
            }
        }
        if index >= count {
            print(b"No saved VM plans. Try vm wizard Lab\r\n");
            return 0;
        };
        let Some(file) = self.current.files.get(rows[index]) else {
            return usize::MAX;
        };
        let name = unpack(&file.name);
        let Some(plan) = decode(unpack(&file.text)) else {
            return usize::MAX;
        };
        // Bit 7 selects the previous snapshot for both preview and open.
        let previous = action & 128 != 0;
        let action = action & 127;
        if action >= 32 {
            let label = file.name;
            let name = unpack(&label);
            let (cpus, ram, capacity) = (plan.cpus, plan.ram, plan.capacity);
            let row = action & 31;
            let (key, used, count) = match self.matching_archive(capacity, row, previous) {
                Ok(found) => found,
                Err(message) => {
                    print(message);
                    return 0;
                }
            };
            let archive = unpack(&key);
            if action >= 64 {
                print(LIMIT);
                report_open(self.open_archive(name, cpus, ram, capacity, archive, previous));
                return 0;
            }
            crate::serial::clear();
            print(b"  SAVED DISKS     ");
            decimal((row as u32).wrapping_add(1));
            print(b" / ");
            decimal(count as u32);
            if previous {
                print(b"\r\n  Previous generation ");
                decimal(self.previous.version());
            } else {
                print(b"\r\n  Current generation ");
                decimal(self.current.version());
            }
            print(b"\r\n  VM          ");
            print(name);
            print(b"\r\n  Archive     ");
            print(archive);
            print(b"\r\n  Capacity    ");
            decimal(capacity);
            print(b" MiB\r\n  Nonzero     ");
            decimal(used);
            print(b" sectors\r\n");
            if previous {
                self.preview_archive_changes(archive);
            }
            print(b"\r\n  Opens a private copy in RAM.\r\n  The saved disk stays unchanged.\r\n\r\n  Up/Down select    Esc cancel\r\n  Enter open stopped VM\r\n");
            return count;
        }
        if action != 0 {
            print(LIMIT);
            if action == 1 {
                display(name, &plan);
            } else {
                report_open(self.handles.open(name, plan.cpus, plan.ram, plan.capacity));
            }
            return 0;
        }
        crate::serial::clear();
        print(b"  VM REGISTRY     ");
        decimal((index as u32).wrapping_add(1));
        print(b" / ");
        decimal(count as u32);
        print(b"    Offline\r\n\r\n");
        for (i, &slot) in rows.iter().enumerate() {
            if i < count && i / 5 == index / 5 {
                let Some(row) = self.current.files.get(slot) else {
                    return usize::MAX;
                };
                print(if i == index { b"> " } else { b"  " });
                print(unpack(&row.name));
                print(b"\r\n");
            }
        }
        print(b"\r\n  vCPU RAM-MiB mode disk-MiB\r\n  ");
        print(plan.data);
        print(b"\r\n  Boot: ");
        print(plan.boot);
        print(b"    UEFI   AHCI\r\n\r\n  Up/Down select   Left/Right page\r\n  Enter details    O open stopped\r\n  A current disks  P previous\r\n  Esc exit\r\n");
        count
    }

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

    fn budget(&self, args: &[u8], host: bool) {
        let usage = if host { FIT_USAGE } else { BUDGET_USAGE };
        let mut words = args.split(|&b| b == b' ');
        let mut limits = [0; 3];
        for value in &mut limits {
            let Some(n) = words.next().and_then(|s| number(s, 0, u32::MAX)) else {
                return print(usage);
            };
            *value = n;
        }
        let mut total = Resources::default();
        let mut selected = [false; 32];
        for name in words {
            if !valid_name(name) {
                return print(usage);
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
        total.report(cpus, ram, disk, host);
    }

    fn save_plan(&mut self, slot: Option<usize>, name: &[u8], plan: &Plan) {
        let mut record = [0u8; 240];
        for (out, byte) in record.iter_mut().zip(MAGIC.iter().chain(plan.data)) {
            *out = *byte;
        }
        self.commit(slot, name, unpack(&record));
    }

    // The low two bits select a row. Bit 2 requests a create-only commit.
    pub(crate) fn wizard(&mut self, record: &[u8; 256], action: usize) -> usize {
        // CPU, RAM and disk offsets are relative to each mode's defaults.
        const CPU: [&[u8]; 5] = [b"1", b"2", b"4", b"8", b"16"];
        const RAM: [&[u8]; 7] = [b"512", b"1024", b"2048", b"4096", b"8192", b"16384", b"32768"];
        const DISK: [&[u8]; 6] = [b"8192", b"16384", b"32768", b"65536", b"131072", b"262144"];
        const MODES: [&[u8]; 4] = [b"live", b"dynamic", b"fixed", b"install"];
        self.review = None;
        let name = unpack(&record[..16]);
        if !valid_name(name) || action > 7 {
            print(b"usage: vm wizard NAME\r\n");
            return usize::MAX;
        }
        let files = &self.current.files;
        if files.iter().any(|f| {
            let key = unpack(&f.name);
            key == name || (key.eq_ignore_ascii_case(name) && is_plan(unpack(&f.text)))
        }) {
            print(b"error: exists\r\n");
            return usize::MAX;
        }
        let Some(slot) = files.iter().position(|f| f.name[0] == 0) else {
            print(b"error: full\r\n");
            return usize::MAX;
        };
        let index = action & 3;
        let (cpu, ram) = match index {
            0 => (1usize, 2usize),
            2 => (2, 4),
            _ => (1, 3),
        };
        let cpus = CPU[cpu.wrapping_add(record[16] as usize) % CPU.len()];
        let memory = RAM[ram.wrapping_add(record[17] as usize) % RAM.len()];
        let disk: &[u8] = match index {
            0 => b"0",
            3 => b"65536",
            _ => DISK[3usize.wrapping_add(record[18] as usize) % DISK.len()],
        };
        let mut data = [0u8; 40];
        let fields = [cpus, b" ", memory, b" ", MODES[index], b" ", disk];
        for (out, byte) in data.iter_mut().zip(fields.iter().flat_map(|field| field.iter())) {
            *out = *byte;
        }
        let Some(plan) = settings(unpack(&data)) else {
            return usize::MAX;
        };
        if action & 4 != 0 {
            display(name, &plan);
            self.save_plan(Some(slot), name, &plan);
            return 0;
        }
        crate::serial::clear();
        print(b"  NEW VM PLAN    ");
        print(name);
        print(b"\r\n  Offline only. No guest will run.\r\n\r\n");
        for (i, mode) in MODES.iter().enumerate() {
            print(if i == index { b">" } else { b" " });
            decimal((i as u32).wrapping_add(1));
            print(b" ");
            print(mode);
            print(b" ");
        }
        print(b"\r\n\r\n  [C] CPUs       ");
        decimal(plan.cpus);
        print(b"\r\n  [M] RAM        ");
        decimal(plan.ram);
        print(b" MiB\r\n");
        print(match index {
            0 => b"      Disk       None",
            3 => b"      Disk       65536 MiB required",
            _ => {
                print(b"  [D] Disk       ");
                decimal(plan.capacity);
                b" MiB"
            }
        });
        let mut size = Resources::default();
        size.add(&plan);
        print(b"\r\n  VDI MiB        ");
        decimal(size.initial);
        print(b" to ");
        decimal(size.maximum);
        print(b"\r\n  UEFI   AHCI    Boot: ");
        print(plan.boot);
        print(b"\r\n  Network off    Shares off\r\n\r\n  Up/Down or 1-4 resets preset\r\n  Enter to save   Esc to cancel\r\n");
        0
    }

    pub(crate) fn view_sector(&mut self, record: &mut [u8; 256], key: usize) -> usize {
        self.review = None;
        let line = unpack(&record[..112]);
        if let Some(args) = line.strip_prefix(b"vm media diff ") {
            let mut words = args.split(|&b| b == b' ');
            let mut id = || words.next().and_then(|s| number(s, 1, u32::MAX));
            if let (Some(left), Some(right)) = (id(), id()) {
                let mode = words.next();
                if matches!(mode, None | Some(b"extended")) && words.next().is_none() {
                    match self.handles.view_diff(left, right, mode.is_some(), key, record[112], record[113]) {
                        Ok(Some((sector, page))) => {
                            record[112] = sector;
                            record[113] = page;
                            return 0;
                        }
                        Ok(None) => {}
                        Err(message) => print(message),
                    }
                    return usize::MAX;
                }
            }
            print(VIEW_USAGE);
            return usize::MAX;
        }
        let mut words = line.split(|&b| b == b' ');
        let parsed = (|| {
            if words.next()? != b"vm" || words.next()? != b"media" || words.next()? != b"view" {
                return None;
            }
            let first = words.next()?;
            let source = if first == b"attached" {
                MediaSource::Attached(number(words.next()?, 1, u32::MAX)?)
            } else {
                MediaSource::Detached(number(first, 1, u32::MAX)?)
            };
            let start = number(words.next()?, 0, u32::MAX)?;
            words.next().is_none().then_some((source, start))
        })();
        let Some((source, start)) = parsed else {
            print(VIEW_USAGE);
            return usize::MAX;
        };
        // The shell owns the cursor. Recheck the device and bounds on each read.
        let mut lba = u32::from_le_bytes([record[112], record[113], record[114], record[115]]);
        let mut page = record[116];
        match key {
            0 => { lba = start; page = 0; }
            1 => page = 0,
            5 => page = 7,
            16 => page = page.saturating_sub(1),
            14 => page = page.saturating_add(1).min(7),
            2 => lba = lba.saturating_sub(1),
            6 => lba = lba.saturating_add(1),
            110 | 112 => {}
            _ => return usize::MAX,
        }
        match self.handles.view_sector(source, lba, page, key) {
            Ok((actual, shown)) => {
                record[112..116].copy_from_slice(&actual.to_le_bytes());
                record[116] = shown;
                0
            }
            Err(message) => {
                print(message);
                usize::MAX
            }
        }
    }

    pub(super) fn profile(&mut self, line: &[u8], reviewed: Option<super::Review>) {
        print(LIMIT);
        let mut words = line.split(|&b| b == b' ').skip(1);
        let command = words.next();
        if command == Some(b"audit") {
            if words.next().is_some() {
                return print(b"usage: vm audit\r\n");
            }
            return self.audit_plans();
        }
        if command == Some(b"media") {
            const USAGE: &[u8] = b"usage: vm media view [attached] ID LBA\r\nvm media diff LEFT RIGHT [extended]\r\nvm media archives [previous] | remove NAME [confirm]\r\nvm media compact NAME [confirm] | preview DISK NAME [compact]\r\nvm media save DISK NAME [compact] | restore NAME [previous]\r\nvm media update DISK NAME [confirm]\r\nFor preview, save or update, use attached ID in place of DISK.\r\nvm media [create MiB | clone DISK [MiB] | inspect DISK | compare LEFT RIGHT [extended]]\r\nvm media detach ID | attach ID DISK | discard DISK confirm\r\n";
            let Some(op) = words.next() else {
                return self.handles.media();
            };
            let announce = |result: Result<u32, &'static [u8]>| match result {
                Ok(disk) => {
                    print(b"Detached RAM disk ");
                    decimal(disk);
                    print(b"\r\n");
                }
                Err(message) => print(message),
            };
            if op == b"archives" {
                let previous = match (words.next(), words.next()) {
                    (None, None) => false,
                    (Some(b"previous"), None) => true,
                    _ => return print(USAGE),
                };
                if let Err(message) = self.list_archives(previous) {
                    print(message);
                }
                return;
            }
            if matches!(op, b"remove" | b"compact") {
                let (Some(name), confirm @ (None | Some(b"confirm")), None) =
                    (words.next(), words.next(), words.next()) else {
                    return print(USAGE);
                };
                let result = if op == b"compact" {
                    self.compact_archive(name, confirm.is_some(), reviewed)
                } else {
                    self.remove_archive(name, confirm.is_some(), reviewed)
                };
                if let Err(message) = result {
                    print(message);
                }
                return;
            }
            if op == b"restore" {
                return match (words.next(), words.next(), words.next()) {
                    (Some(name), None, None) => announce(self.restore_media(name, false)),
                    (Some(name), Some(b"previous"), None) => announce(self.restore_media(name, true)),
                    _ => print(USAGE),
                };
            }
            let first = words.next();
            let attached = first == Some(&b"attached"[..]) && matches!(op, b"preview" | b"save" | b"update");
            let token = if attached { words.next() } else { first };
            let Some(id) = token.and_then(|s| number(s, 1, u32::MAX)) else {
                return print(USAGE);
            };
            let source = if attached { MediaSource::Attached(id) } else { MediaSource::Detached(id) };
            if matches!(op, b"patch" | b"verify" | b"zero") {
                let Some(lba) = words.next().and_then(|s| number(s, 0, u32::MAX)) else {
                    return print(EDIT_USAGE);
                };
                // An empty filename is reserved for zeroing the entire sector.
                let (offset, name) = if op == b"zero" {
                    (0, &b""[..])
                } else {
                    let (Some(offset), Some(name)) = (words.next().and_then(unsigned), words.next()) else {
                        return print(EDIT_USAGE);
                    };
                    if !valid_name(name) {
                        return print(EDIT_USAGE);
                    }
                    (offset, name)
                };
                let confirm = match (words.next(), words.next()) {
                    (None, None) => false,
                    (Some(b"confirm"), None) if op != b"verify" => true,
                    _ => return print(EDIT_USAGE),
                };
                let mut key = [0; 16];
                super::store(&mut key, name);
                let request = super::Review::SectorEdit(id, lba, offset, key);
                if confirm && reviewed.as_ref() != Some(&request) {
                    return print(b"error: preview this sector edit first\r\n");
                }
                let data = if name.is_empty() {
                    None
                } else {
                    let Some(bytes) = Self::file_bytes(self.current, name) else {
                        return print(b"error: absent\r\n");
                    };
                    Some(bytes)
                };
                let mode = match (op, confirm) {
                    (b"verify", _) => SectorMode::Verify,
                    (_, true) => SectorMode::Apply,
                    _ => SectorMode::Preview,
                };
                let changed = match self.handles.edit_sector(id, lba, offset, data, mode) {
                    Ok(count) => count,
                    Err(message) => return print(message),
                };
                if op == b"verify" {
                    print(b"Different bytes=");
                    decimal(changed);
                    return print(b"\r\n");
                }
                if changed == 0 {
                    return print(b"Sector unchanged\r\n");
                }
                if confirm {
                    return print(b"RAM sector updated (volatile)\r\n");
                }
                print(b"Changed bytes=");
                decimal(changed);
                print(b"\r\nTo apply, type ");
                print(line);
                print(b" confirm\r\n");
                self.review = Some(request);
                return;
            }
            if op == b"update" {
                let (Some(name), confirm @ (None | Some(b"confirm")), None) =
                    (words.next(), words.next(), words.next()) else {
                    return print(USAGE);
                };
                if let Err(message) = self.update_media(source, name, confirm.is_some(), reviewed) {
                    print(message);
                }
                return;
            }
            return match (op, words.next(), words.next()) {
                (b"save" | b"preview", Some(name), mode @ (None | Some(b"compact")))
                    if words.next().is_none() => {
                    if let Err(message) = self.save_media(source, name, mode.is_some(), op == b"preview") {
                        print(message);
                    }
                }
                (b"inspect", None, None) => {
                    if let Err(message) = self.handles.inspect_disk(id) {
                        print(message);
                    }
                }
                (b"compare", Some(value), mode @ (None | Some(b"extended")))
                    if words.next().is_none() => {
                    let Some(right) = number(value, 1, u32::MAX) else {
                        return print(USAGE);
                    };
                    if let Err(message) = self.handles.compare_disks(id, right, mode.is_some()) {
                        print(message);
                    }
                }
                (b"create", None, None) => announce(self.handles.create_disk(id)),
                (b"clone", size, None) => {
                    let mib = match size {
                        Some(value) => match number(value, 1, u32::MAX) {
                            Some(n) => Some(n),
                            None => return print(USAGE),
                        },
                        None => None,
                    };
                    announce(self.handles.clone_disk(id, mib));
                }
                (b"detach", None, None) => announce(self.handles.detach(id)),
                (b"attach", Some(value), None) => {
                    let Some(disk) = number(value, 1, u32::MAX) else {
                        return print(USAGE);
                    };
                    match self.handles.attach(id, disk) {
                        Ok(()) => print(b"RAM disk attached\r\n"),
                        Err(message) => print(message),
                    }
                }
                (b"discard", Some(b"confirm"), None) => match self.handles.discard(id) {
                    Ok(()) => print(b"Detached RAM disk discarded\r\n"),
                    Err(message) => print(message),
                },
                _ => print(USAGE),
            };
        }
        if command == Some(b"sector") {
            const USAGE: &[u8] = b"usage: vm sector ID [read|write LBA BYTE_OFFSET]\r\n";
            let Some(id) = words.next().and_then(|s| number(s, 1, u32::MAX)) else {
                return print(USAGE);
            };
            let request = match words.next() {
                None => None,
                Some(op @ (b"read" | b"write")) => {
                    let lba = words.next().and_then(|s| number(s, 0, u32::MAX));
                    let offset = words.next().and_then(unsigned);
                    let (Some(lba), Some(offset), None) = (lba, offset, words.next()) else {
                        return print(USAGE);
                    };
                    Some((op == b"write", lba, offset))
                }
                _ => return print(USAGE),
            };
            return match self.handles.sector(id, request) {
                Ok(()) if request.is_some() => print(b"Transferred 512 bytes (RAM only)\r\n"),
                Ok(()) => (),
                Err(message) => print(message),
            };
        }
        if command == Some(b"protect") {
            const USAGE: &[u8] = b"usage: vm protect ID FIRST_PAGE COUNT ro|rw\r\n";
            let id = words.next().and_then(|s| number(s, 1, u32::MAX));
            let first = words.next().and_then(|s| number(s, 0, u32::MAX));
            let count = words.next().and_then(|s| number(s, 1, u32::MAX));
            let (Some(id), Some(first), Some(count), Some(mode @ (b"ro" | b"rw")), None) =
                (id, first, count, words.next(), words.next()) else {
                return print(USAGE);
            };
            return match self.handles.protect(id, first, count, mode == b"ro") {
                Ok(()) => print(b"VM page permissions updated\r\n"),
                Err(message) => print(message),
            };
        }
        if command == Some(b"exits") {
            let id = match words.next() {
                None => None,
                Some(value) => match number(value, 1, u32::MAX) {
                    Some(id) if words.next().is_none() => Some(id),
                    _ => return print(b"usage: vm exits [ID]\r\n"),
                },
            };
            return self.handles.exits(id);
        }
        if command == Some(b"input") {
            const USAGE: &[u8] = b"usage: vm input ID TEXT\r\n";
            let mut args = line.splitn(4, |&b| b == b' ').skip(2);
            let id = args.next().and_then(|s| number(s, 1, u32::MAX));
            let (Some(id), Some(text)) = (id, args.next()) else {
                return print(USAGE);
            };
            return match self.handles.input(id, text) {
                Ok(count) => {
                    print(b"Virtual COM1 queued=");
                    decimal(count as u32);
                    print(b"\r\n");
                }
                Err(message) => print(message),
            };
        }
        if command == Some(b"stop") {
            let Some(id) = words.next().and_then(|s| number(s, 1, u32::MAX)) else {
                return print(b"usage: vm stop ID\r\n");
            };
            if words.next().is_some() {
                return print(b"usage: vm stop ID\r\n");
            }
            return match self.handles.stop(id) {
                Ok(()) => print(b"Software serial diagnostic stopped\r\n"),
                Err(message) => print(message),
            };
        }
        if let Some(op @ (b"serial" | b"resume")) = command {
            const USAGE: &[u8] = b"usage: vm serial ID [disk LBA] BYTE_OFFSET BYTE_COUNT [STEPS] | vm resume ID [STEPS]\r\n";
            let Some(id) = words.next().and_then(|s| number(s, 1, u32::MAX)) else {
                return print(USAGE);
            };
            let start = if op == b"serial" {
                let first = words.next();
                let (disk, offset) = if first == Some(&b"disk"[..]) {
                    let Some(lba) = words.next().and_then(|s| number(s, 0, u32::MAX)) else {
                        return print(USAGE);
                    };
                    (Some(lba), words.next().and_then(unsigned))
                } else {
                    (None, first.and_then(unsigned))
                };
                let len = words.next().and_then(|s| number(s, 1, 120));
                let (Some(offset), Some(len)) = (offset, len) else {
                    return print(USAGE);
                };
                Some(match disk {
                    Some(lba) => SerialSource::Disk(lba, offset, len as usize),
                    None => SerialSource::Memory(offset, len as usize),
                })
            } else {
                None
            };
            let steps = match words.next() {
                None => 256,
                Some(value) => {
                    let Some(n) = number(value, 1, 256) else {
                        return print(USAGE);
                    };
                    n
                }
            };
            if words.next().is_some() {
                return print(USAGE);
            }
            if let Err(message) = self.handles.serial(id, start, steps) {
                print(message);
            }
            return;
        }
        if let Some(op @ (b"load" | b"verify" | b"hex")) = command {
            const USAGE: &[u8] = b"usage: vm load|verify|hex ID BYTE_OFFSET FILE\r\n";
            let id = words.next().and_then(|s| number(s, 1, u32::MAX));
            let offset = words.next().and_then(unsigned);
            let (Some(id), Some(offset), Some(name), None) = (id, offset, words.next(), words.next()) else {
                return print(USAGE);
            };
            let Some(data) = Self::file_bytes(self.current, name) else {
                return print(b"error: absent\r\n");
            };
            let mut decoded = [0; 120];
            let data = if op == b"hex" {
                match serial::decode(data, &mut decoded) {
                    Ok(bytes) => bytes,
                    Err(message) => return print(message),
                }
            } else {
                data
            };
            let load = op != b"verify";
            if let Err(message) = self.handles.transfer(id, offset, data, load) {
                return print(message);
            }
            print(if load { b"Loaded bytes=" } else { b"Verified bytes=" });
            decimal(data.len() as u32);
            print(b"\r\n");
            return;
        }
        if let Some(op @ (b"map" | b"unmap" | b"pages")) = command {
            const USAGE: &[u8] = b"usage: vm pages ID | vm map|unmap ID FIRST_PAGE COUNT\r\n";
            let mut next = || number(words.next()?, 1, u32::MAX);
            let Some(id) = next() else {
                return print(USAGE);
            };
            let result = if op == b"pages" {
                if words.next().is_some() {
                    return print(USAGE);
                }
                self.handles.pages(id)
            } else {
                let (Some(first), Some(count)) = (next(), next()) else {
                    return print(USAGE);
                };
                if words.next().is_some() {
                    return print(USAGE);
                }
                self.handles.change(id, first, count, op == b"map")
            };
            if let Err(message) = result {
                print(message);
            } else if op != b"pages" {
                print(b"VM page range updated\r\n");
            }
            return;
        }
        if line == b"vm handles" {
            return self.handles.list();
        }
        if command == Some(b"diff") {
            let left = words.next().and_then(|v| number(v, 1, u32::MAX));
            let right = words.next().and_then(|v| number(v, 1, u32::MAX));
            let (Some(a), Some(b), None) = (left, right, words.next()) else {
                return print(b"usage: vm diff LEFT_ID RIGHT_ID\r\n");
            };
            if let Err(error) = self.handles.diff(a, b) {
                print(error);
            }
            return;
        }
        if command == Some(b"copy") {
            let Some(id) = words.next().and_then(|v| number(v, 1, u32::MAX)).filter(|_| words.next().is_none()) else {
                return print(b"usage: vm copy ID\r\n");
            };
            match self.handles.copy(id) {
                Ok(new_id) => {
                    print(b"Copied stopped VM handle ");
                    decimal(new_id);
                    print(b"\r\n");
                }
                Err(error) => print(error),
            }
            return;
        }
        if let Some(arg) = line.strip_prefix(b"vm close ") {
            let Some(id) = number(arg, 1, u32::MAX) else {
                return print(b"usage: vm close ID\r\n");
            };
            return print(if self.handles.close(id) {
                b"VM handle closed\r\n"
            } else {
                b"error: unknown VM handle\r\n"
            });
        }
        if line == b"vm caps" {
            return caps::report(print);
        }
        if line.starts_with(b"vm caps ") {
            return print(b"usage: vm caps\r\n");
        }
        if let Some(args) = line.strip_prefix(b"vm budget ") {
            return self.budget(args, false);
        }
        if let Some(args) = line.strip_prefix(b"vm fit ") {
            return self.budget(args, true);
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
            print(FIT_USAGE);
            print(VIEW_USAGE);
            print(EDIT_USAGE);
            print(b"vm media archives [previous] | vm media remove NAME [confirm]\r\n");
            print(b"vm media compact NAME [confirm] | vm media preview DISK NAME [compact]\r\n");
            print(b"vm media save DISK NAME [compact] | vm media restore NAME [previous]\r\nvm media update DISK NAME [confirm]\r\nFor preview, save or update, use attached ID in place of DISK.\r\n");
            print(b"vm media [create MiB | clone DISK [MiB] | inspect DISK | compare LEFT RIGHT [extended]]\r\n");
            print(b"vm media [detach ID | attach ID DISK | discard DISK confirm]\r\n");
            print(b"vm sector ID [read|write LBA BYTE_OFFSET]\r\n");
            print(b"vm protect ID FIRST_PAGE COUNT ro|rw\r\n");
            print(b"vm input ID TEXT | vm exits [ID]\r\n");
            print(b"vm serial ID [disk LBA] BYTE_OFFSET BYTE_COUNT [STEPS] | vm resume ID [STEPS] | vm stop ID\r\n");
            print(b"vm load|verify|hex ID BYTE_OFFSET FILE\r\n");
            print(b"vm pages ID | vm map|unmap ID FIRST_PAGE COUNT\r\n");
            print(b"vm open NAME [ARCHIVE [previous]] | vm handles | vm copy ID | vm diff LEFT_ID RIGHT_ID | vm close ID\r\n");
            print(b"vm wizard NAME | vm registry\r\n");
            return print(b"vm caps | vm list | vm audit | vm space | vm show NAME | vm plan|create|update NAME CPUS RAM_MiB dynamic|fixed|install DISK_MiB or live 0\r\n");
        }
        match (op, data) {
            (Some(b"show"), None) | (Some(b"open"), _) => {
                let Some(file) = self.read(name) else {
                    return print(b"error: absent\r\n");
                };
                let Some(value) = decode(file) else {
                    return print(b"error: invalid VM profile\r\n");
                };
                if op == Some(b"open") {
                    let (cpus, ram, capacity) = (value.cpus, value.ram, value.capacity);
                    let result = if let Some(args) = data {
                        let mut words = args.split(|&b| b == b' ');
                        let (Some(archive), version @ (None | Some(b"previous")), None) =
                            (words.next(), words.next(), words.next()) else {
                            return print(b"usage: vm open NAME [ARCHIVE [previous]]\r\n");
                        };
                        self.open_archive(name, cpus, ram, capacity, archive, version.is_some())
                    } else {
                        self.handles.open(name, cpus, ram, capacity)
                    };
                    report_open(result);
                } else {
                    display(name, &value);
                }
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
                    }
                } else if op == Some(b"update") {
                    return print(b"error: absent\r\n");
                }
                display(name, &plan);
                if op == Some(b"plan") {
                    return self.preview_plan(name, &plan, found.is_some());
                }
                let slot = found.or_else(|| files.iter().position(|f| f.name[0] == 0));
                self.save_plan(slot, name, &plan);
            }
            _ => print(b"error: invalid VM settings. Type vm for usage.\r\n"),
        }
    }
}

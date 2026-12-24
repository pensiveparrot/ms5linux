//! Flat text filesystem. Two independent 17-sector snapshots.
//! Publish only after the inactive snapshot has been written and flushed.
use crate::{abi, disk::Disk, keyboard::Layout, path::Path, serial::print};

#[path = "lines.rs"]
pub(crate) mod lines;
#[path = "profile.rs"]
mod profile;
#[path = "vm_serial.rs"]
mod serial;
#[path = "vm_handles.rs"]
pub(crate) mod handles;

pub use crate::crc::update as crc_update;

const MAGIC: &[u8; 8] = b"MS5FS002";
const TEXT_BYTES: usize = 240;

fn decimal(n: u32) {
    if n >= 10 {
        decimal(n / 10);
    }
    print(&[b'0' + (n % 10) as u8]);
}

#[repr(C)]
#[derive(Clone, Copy)]
struct File {
    name: [u8; 16],
    text: [u8; TEXT_BYTES],
}

impl File {
    fn matches(&self, query: &[u8]) -> bool {
        query.is_empty() || [unpack(&self.name), unpack(&self.text)]
            .iter()
            .any(|field| field.windows(query.len()).any(|w| w == query))
    }
}

// Limit output without splitting a UTF-8 scalar.
fn excerpt(text: &[u8], limit: usize) {
    let mut end = text.len().min(limit);
    while text.get(end).is_some_and(|b| b & 0xc0 == 0x80) {
        end = end.saturating_sub(1);
    }
    print(text.get(..end).unwrap_or_default());
    if end < text.len() {
        print(b"...");
    }
}

fn unpack(field: &[u8]) -> &[u8] {
    field.split(|&b| b == 0).next().unwrap_or_default()
}

// Input and file contents are validated UTF-8. ASCII delimiters cannot split a scalar.
struct Substitution<'a> {
    old: &'a [u8],
    new: &'a [u8],
    global: bool,
}

impl<'a> Substitution<'a> {
    fn parse(expression: &'a [u8], global: bool) -> Option<Self> {
        let (&delimiter, body) = expression.split_first()?;
        if !matches!(delimiter, b'/' | b'|' | b'#') {
            return None;
        }
        let mut parts = body.split(|&b| b == delimiter);
        let old = parts.next().filter(|s| !s.is_empty())?;
        let new = parts.next()?;
        if parts.next()? != b"" || parts.next().is_some() {
            return None;
        }
        Some(Self { old, new, global })
    }

    fn apply(&self, mut input: &[u8], output: &mut [u8]) -> Result<Option<usize>, &'static [u8]> {
        let capacity = output.len();
        let mut dest = output.iter_mut();
        let mut matched = false;
        while let Some((byte, rest)) = input.split_first() {
            let piece = if (!matched || self.global) && input.starts_with(self.old) {
                matched = true;
                input = input.get(self.old.len()..).unwrap_or_default();
                self.new
            } else {
                input = rest;
                core::slice::from_ref(byte)
            };
            for &b in piece {
                let Some(slot) = dest.next() else {
                    return Err(b"error: too long\r\n");
                };
                *slot = b;
            }
        }
        Ok(matched.then_some(capacity.saturating_sub(dest.len())))
    }
}

const CUT_USAGE: &[u8] = b"usage: cut NAME -c RANGE | cut NAME -f RANGE [-d CHAR]\r\n";

fn number(digits: &[u8]) -> Option<usize> {
    let mut n = 0usize;
    for &digit in digits {
        if !digit.is_ascii_digit() {
            return None;
        }
        n = n.checked_mul(10)?.checked_add(usize::from(digit - b'0'))?;
    }
    (!digits.is_empty()).then_some(n)
}

fn position(digits: &[u8]) -> Option<usize> {
    number(digits).filter(|&n| n > 0)
}

struct Cut {
    start: usize,
    end: usize,
    delimiter: Option<u8>,
}

impl Cut {
    fn parse(args: &[u8]) -> Option<Self> {
        let (mode, rest) = args.split_first_chunk::<3>()?;
        let mut parts = rest.splitn(2, |&b| b == b' ');
        let mut range = parts.next()?.splitn(2, |&b| b == b'-');
        let first = range.next()?;
        let last = range.next();
        let start = match (first, last) {
            (b"", Some(end)) if !end.is_empty() => 1,
            _ => position(first)?,
        };
        let end = match last {
            None => start,
            Some(b"") => usize::MAX,
            Some(digits) => position(digits)?,
        };
        if end < start {
            return None;
        }
        let delimiter = match (mode, parts.next()) {
            (b"-c ", None) => None,
            (b"-f ", None) => Some(b' '),
            (b"-f ", Some([b'-', b'd', b' ', d])) if d.is_ascii_graphic() => Some(*d),
            _ => return None,
        };
        Some(Self {
            start,
            end,
            delimiter,
        })
    }

    // Both the input and the returned slice end on UTF-8 scalar boundaries.
    fn select<'a>(&self, input: &'a [u8]) -> Option<&'a [u8]> {
        let Self {
            start,
            end,
            delimiter,
        } = *self;
        let mut index = 1usize;
        let mut from = if start == 1 { 0 } else { input.len() };
        for i in 0..input.len() {
            let byte = *input.get(i)?;
            let boundary = match delimiter {
                Some(d) => byte == d,
                None => i != 0 && byte & 0xc0 != 0x80,
            };
            if !boundary {
                continue;
            }
            if index == end {
                return input.get(from..i);
            }
            index = index.checked_add(1)?;
            if index == start {
                // Skip a field separator, but retain the next scalar's first byte.
                from = i.checked_add(usize::from(delimiter.is_some()))?;
            }
        }
        input.get(from..)
    }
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
pub(crate) struct Snapshot {
    magic: [u8; 8],
    generation: [u8; 4],
    reserved: [u8; 496],
    checksum: [u8; 4],
    files: [File; 32],
}

type Image = [[u8; 512]; 17];
const _: () = assert!(core::mem::size_of::<Snapshot>() == core::mem::size_of::<Image>());

// Static mount buffers keep both images off the kernel stack.
static mut HANDLES: handles::Table = handles::Table::new();
static mut FIRST: Image = [[0; 512]; 17];
static mut SECOND: Image = [[0; 512]; 17];
// The single mounted root owns this workspace alongside the two snapshots.
// It is never included in an on-disk image. The last 20 bytes hold one count.
static mut PIPELINE: [u8; 32 * TEXT_BYTES + 20] = [0; 32 * TEXT_BYTES + 20];

impl Snapshot {
    fn bytes(&self) -> &Image {
        // repr(C) with byte arrays only. No implicit padding.
        unsafe { &*(self as *const Self as *const Image) }
    }

    fn crc(&self) -> [u8; 4] {
        let sectors = self.bytes();
        let mut crc = crc_update(u32::MAX, &sectors[0][..508]);
        for block in &sectors[1..] {
            crc = crc_update(crc, block);
        }
        (!crc).to_le_bytes()
    }

    #[cfg(any(not(live), recovery))]
    fn valid(&self) -> bool {
        if &self.magic != MAGIC
            || self.checksum != self.crc()
            || self.reserved.iter().any(|&b| b != 0)
        {
            return false;
        }
        for (i, file) in self.files.iter().enumerate() {
            let name = unpack(&file.name);
            let value = unpack(&file.text);
            if file.name.iter().skip(name.len()).any(|&c| c != 0)
                || file.text.iter().skip(value.len()).any(|&c| c != 0)
                || !crate::text::valid(value)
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

    #[cfg(recovery)]
    pub(crate) fn inventory(&self) -> impl Iterator<Item = (&[u8], u32)> {
        self.files
            .iter()
            .filter(|file| file.name[0] != 0)
            .map(|file| (unpack(&file.name), unpack(&file.text).len() as u32))
    }

    pub(crate) fn version(&self) -> u32 {
        u32::from_le_bytes(self.generation)
    }
}

// Load both copies before leaving firmware. Only the selected RAM copy
// survives as the live root. No disk handle crosses the handoff.
#[cfg(recovery)]
pub unsafe fn recover(
    mut read: impl FnMut(u64) -> Option<[u8; 512]>,
    choose: impl FnOnce(&Snapshot, Option<&Snapshot>) -> Option<bool>,
) -> Option<()> {
    let first = core::ptr::addr_of_mut!(FIRST);
    let second = core::ptr::addr_of_mut!(SECOND);
    for (i, sector) in (*first).iter_mut().chain((*second).iter_mut()).enumerate() {
        *sector = read(i as u64)?;
    }
    let a = &*first.cast::<Snapshot>();
    let b = &*second.cast::<Snapshot>();
    let (newest, older) = match (a.valid(), b.valid()) {
        (false, false) => return None,
        (true, false) => (a, None),
        (false, true) => (b, None),
        (true, true) if a.version() == b.version() => {
            if a.bytes() != b.bytes() {
                return None;
            }
            (a, None)
        }
        (true, true) if a.version() > b.version() => (a, Some(b)),
        (true, true) => (b, Some(a)),
    };
    let selected = if choose(newest, older)? {
        older?
    } else {
        newest
    };
    if core::ptr::eq(selected, b) {
        first.copy_from_nonoverlapping(second, 1);
    }
    // RAM edits have their own counter even if the source exhausted its range.
    (*first.cast::<Snapshot>()).generation = [0; 4];
    Some(())
}

#[derive(PartialEq)]
enum Review {
    File(usize),
    Archive(handles::MediaSource, [u8; 16]),
    RemoveArchive([u8; 16]),
    CompactArchive([u8; 16]),
    SectorEdit(u32, u32, usize, [u8; 16]),
    Rollback,
    Recover,
    #[cfg(not(live))]
    Repair,
}

pub struct Root {
    pub(crate) disk: Disk,
    /// Folder where the shell looks up names.
    pub(crate) folder: Path,
    current: &'static mut Snapshot,
    previous: &'static mut Snapshot,
    pipeline: &'static mut [u8],
    has_previous: bool,
    review: Option<Review>,
    /// Suppresses success messages for structured desktop calls.
    quiet: bool,
    handles: &'static mut handles::Table,
    #[cfg(not(live))]
    degraded: bool,
    #[cfg(not(live))]
    second: bool,
}

// Return only the next byte shared by all matches. An exact match stops
// completion even when another name extends it.
fn shared_next<'a>(prefix: &[u8], names: impl Iterator<Item = &'a [u8]>) -> Option<u8> {
    if prefix.is_empty() {
        return None;
    }
    let mut next = None;
    for name in names {
        if let Some(rest) = name.strip_prefix(prefix) {
            let byte = *rest.first()?;
            if next.is_some() && next != Some(byte) {
                return None;
            }
            next = Some(byte);
        }
    }
    next
}

impl Root {
    pub fn complete(&self, line: &[u8]) -> Option<u8> {
        if line.len() >= TEXT_BYTES {
            return None;
        }
        let mut words = line.splitn(3, |&c| c == b' ');
        let command = words.next()?;
        let Some(first) = words.next() else {
            let commands = b"help desktop console menu files deleted recover clear pwd cd ls mkdir rmdir touch tree trash open check head tail df du stat write edit new cat cut sort rm cp mv append find preview replace changes previous restore revert rollback repair vm apps run pair calc wc grep display layout irqs mem ticks trace jobs fg bg probe probe-desktop probe-restart halt shutdown";
            return shared_next(command, commands.split(|&c| c == b' '));
        };
        let second = words.next();
        let current = self.current.files.iter().map(|f| unpack(&f.name));
        if matches!(command, b"ls" | b"cat" | b"sort" | b"previous") {
            let prefix = line.rsplit(|&b| b == b' ').next()?;
            if let Some(dest) = line
                .rsplit(|&b| b == b'>')
                .next()
                .filter(|s| s.len() < line.len())
            {
                return shared_next(dest.trim_ascii_start(), current);
            }
            if line.iter().any(|&b| b == b'|') {
                let stage = line.rsplit(|&b| b == b'|').next()?.trim_ascii_start();
                if let Some(prefix) = stage.strip_prefix(b"xargs ") {
                    return shared_next(prefix, b"cat sort du".split(|&c| c == b' '));
                }
                return shared_next(
                    stage,
                    b"sort head tail paste grep cut wc sed xargs awk uniq".split(|&c| c == b' '),
                );
            }
            if command == b"cat" || command == b"sort" {
                return shared_next(prefix, current);
            }
        }
        match (command, first, second) {
            (b"run" | b"pair", prefix, None) => shared_next(prefix, self.disk.apps()),
            (b"display", prefix, None) => shared_next(
                prefix, b"normal large contrast color save load".split(|&c| c == b' '),
            ),
            (b"layout", prefix, None) => shared_next(
                prefix, b"us uk dvorak greek korean save load".split(|&c| c == b' '),
            ),
            (b"layout", b"save", Some(prefix)) => shared_next(
                prefix, b"us uk dvorak greek korean".split(|&c| c == b' '),
            ),
            (b"vm", prefix, None) => shared_next(
                prefix,
                b"list audit space show plan create update wizard registry budget fit caps open handles copy diff close map unmap pages load verify protect hex sector media serial resume stop input exits".split(|&c| c == b' '),
            ),
            (b"vm", b"load" | b"verify" | b"hex", Some(args)) => {
                shared_next(args.splitn(3, |&b| b == b' ').nth(2)?, current)
            }
            (b"vm", b"show" | b"open" | b"update" | b"plan" | b"budget" | b"fit", Some(args)) => {
                let prefix = if first == b"budget" || first == b"fit" {
                    let names = args.splitn(4, |&b| b == b' ').nth(3)?;
                    names.rsplit(|&b| b == b' ').next()?
                } else {
                    args
                };
                shared_next(
                    prefix,
                    self.current
                        .files
                        .iter()
                        .filter(|f| profile::is_plan(unpack(&f.text)))
                        .map(|f| unpack(&f.name)),
                )
            }
            (b"previous" | b"restore", prefix, None) if self.has_previous => {
                shared_next(prefix, self.previous.files.iter().map(|f| unpack(&f.name)))
            }
            (b"run" | b"pair", app, Some(prefix))
                if self.disk.lookup(app).is_some_and(crate::disk::reads_file) =>
            {
                shared_next(prefix, current)
            }
            (
                b"edit" | b"cut" | b"du" | b"stat" | b"rm" | b"cp" | b"mv" | b"append" | b"preview"
                | b"replace" | b"revert" | b"wc" | b"grep",
                prefix,
                None,
            ) => shared_next(prefix, current),
            _ => None,
        }
    }

    pub fn sync(&mut self) -> bool {
        #[cfg(not(live))]
        {
            self.disk.flush()
        }
        #[cfg(live)]
        {
            true
        }
    }
    pub fn read(&self, name: &[u8]) -> Option<&[u8]> {
        Self::file_bytes(self.current, name)
    }

    fn file_bytes<'a>(snapshot: &'a Snapshot, name: &[u8]) -> Option<&'a [u8]> {
        if !valid_name(name) {
            return None;
        }
        snapshot
            .files
            .iter()
            .find(|f| unpack(&f.name) == name)
            .map(|f| unpack(&f.text))
    }

    // Safety: called once by the boot CPU before any task can access the buffers.
    #[cfg(live)]
    pub unsafe fn mount(disk: Disk) -> Option<Self> {
        // FIRST starts zeroed or contains a verified recovery copy.
        let current = &mut *core::ptr::addr_of_mut!(FIRST).cast::<Snapshot>();
        current.magic = *MAGIC;
        current.checksum = current.crc();
        // A recovery boot must never expose the unselected disk snapshot.
        let previous = &mut *core::ptr::addr_of_mut!(SECOND).cast::<Snapshot>();
        Some(Self {
            disk,
            folder: Path::TOP,
            current,
            previous,
            handles: &mut *core::ptr::addr_of_mut!(HANDLES),
            has_previous: false,
            review: None,
            quiet: false,
            pipeline: &mut *core::ptr::addr_of_mut!(PIPELINE),
        })
    }

    #[cfg(not(live))]
    pub unsafe fn mount(mut disk: Disk) -> Option<Self> {
        let left = core::ptr::addr_of_mut!(FIRST);
        let right = core::ptr::addr_of_mut!(SECOND);
        if !disk.load(false, &mut *left) || !disk.load(true, &mut *right) {
            return None;
        }
        let a = &mut *left.cast::<Snapshot>();
        let b = &mut *right.cast::<Snapshot>();
        let valid = (a.valid(), b.valid());
        let second = match valid {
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
        let (current, previous) = if second { (b, a) } else { (a, b) };
        Some(Self {
            disk,
            folder: Path::TOP,
            handles: &mut *core::ptr::addr_of_mut!(HANDLES),
            degraded: valid != (true, true),
            has_previous: valid == (true, true) && current.version() != previous.version(),
            review: None,
            quiet: false,
            pipeline: &mut *core::ptr::addr_of_mut!(PIPELINE),
            current,
            previous,
            second,
        })
    }

    // Count payload bytes separately from file slots. Spare bytes in a used
    // slot cannot accommodate a different file.
    fn usage(&self, list: bool) {
        let mut used = 0u32;
        let mut bytes = 0u32;
        for file in &self.current.files {
            if file.name[0] == 0 {
                continue;
            }
            let size = unpack(&file.text).len() as u32;
            used = used.saturating_add(1);
            bytes = bytes.saturating_add(size);
            if list {
                decimal(size);
                print(b" ");
                print(unpack(&file.name));
                print(b"\r\n");
            }
        }
        if list {
            decimal(bytes);
            return print(b" bytes total\r\n");
        }
        let free = (self.current.files.len() as u32).saturating_sub(used);
        print(if cfg!(live) {
            b"MS5FS002 ram"
        } else {
            b"MS5FS002 disk"
        });
        print(b" generation=");
        decimal(self.current.version());
        print(b" slots used=");
        decimal(used);
        print(b" free=");
        decimal(free);
        print(b"\r\nText bytes used=");
        decimal(bytes);
        print(b" appendable=");
        decimal(used.saturating_mul(TEXT_BYTES as u32).saturating_sub(bytes));
        print(b" new-file capacity=");
        decimal(free.saturating_mul(TEXT_BYTES as u32));
        print(b"\r\n");
    }

    fn find(&self, query: &[u8]) {
        if query.is_empty() {
            return print(b"usage: find TEXT\r\n");
        }
        let mut any = false;
        for file in &self.current.files {
            if file.matches(query) {
                print(unpack(&file.name));
                print(b"\r\n");
                any = true;
            }
        }
        if !any {
            print(b"no match\r\n");
        }
    }

    fn changes(previous: &Snapshot, current: &Snapshot) -> bool {
        let mut any = false;
        for file in &current.files {
            if file.name[0] == 0 {
                continue;
            }
            match previous.files.iter().find(|old| old.name == file.name) {
                Some(old) if old.text == file.text => continue,
                Some(_) => print(b"modified "),
                None => print(b"added "),
            }
            print(unpack(&file.name));
            print(b"\r\n");
            any = true;
        }
        for old in &previous.files {
            if old.name[0] != 0 && !current.files.iter().any(|file| file.name == old.name) {
                print(b"deleted ");
                print(unpack(&old.name));
                print(b"\r\n");
                any = true;
            }
        }
        if !any {
            print(b"no file changes\r\n");
        }
        any
    }

    pub fn reset_shell(&mut self) {
        self.handles.clear();
        self.review = None;
    }

    #[cfg(not(live))]
    fn save_inactive(&mut self) {
        if let Err(message) = self.disk.save(!self.second, self.current.bytes()) {
            print(message);
            crate::halt();
        }
        self.degraded = false;
    }

    #[cfg(not(live))]
    fn repair(&mut self, line: &[u8], reviewed: Option<Review>) {
        match line {
            b"repair" | b"repair confirm" if !self.degraded => {
                print(b"both snapshots valid\r\n");
            }
            b"repair" => {
                print(b"Replace damaged snapshot with generation ");
                decimal(self.current.version());
                print(b". To proceed, type repair confirm\r\n");
                self.review = Some(Review::Repair);
            }
            b"repair confirm" if reviewed == Some(Review::Repair) => {
                // Until the first successful save both buffers still hold the
                // exact bytes mounted from disk, including the damaged copy.
                if !self.disk.unchanged(self.second, self.current.bytes())
                    || !self.disk.unchanged(!self.second, self.previous.bytes())
                {
                    print(b"FAIL snapshot changed or unreadable\r\n");
                    crate::halt();
                }
                self.save_inactive();
                print(b"snapshot repaired and verified\r\n");
            }
            b"repair confirm" => print(b"error: preview with repair first\r\n"),
            _ => print(b"usage: repair [confirm]\r\n"),
        }
    }

    // Merge missing names into the current table in one snapshot commit.
    fn recover(&mut self, line: &[u8], reviewed: Option<Review>) {
        if !self.has_previous {
            return print(b"error: no previous snapshot\r\n");
        }
        let confirm = match line {
            b"recover" => false,
            b"recover confirm" if reviewed == Some(Review::Recover) => true,
            b"recover confirm" => return print(b"error: preview with recover first\r\n"),
            _ => return print(b"usage: recover [confirm]\r\n"),
        };
        let mut missing = 0usize;
        for file in &self.previous.files {
            let name = unpack(&file.name);
            if !name.is_empty() && self.read(name).is_none() {
                missing = missing.saturating_add(1);
                if !confirm {
                    print(b"Restore ");
                    print(name);
                    print(b"\r\n");
                }
            }
        }
        if missing == 0 {
            return print(b"No missing files in the previous snapshot.\r\n");
        }
        // Plan the overlay before touching either snapshot. Reserve a distinct
        // empty slot for every current-only name, even after a rename.
        let mut overlay = [None; 32];
        for file in self.current.files.iter().filter(|f| f.name[0] != 0) {
            let old = &self.previous.files;
            let slot = old.iter().position(|f| f.name == file.name).or_else(|| {
                old.iter().zip(&overlay).position(|(f, entry)| f.name[0] == 0 && entry.is_none())
            });
            let Some(dest) = slot.and_then(|i| overlay.get_mut(i)) else {
                return print(b"error: not enough free slots to recover all files\r\n");
            };
            *dest = Some(file);
        }
        if !confirm {
            print(b"Missing files=");
            decimal(missing as u32);
            print(b". Keep current files and restore all missing names with recover confirm\r\n");
            self.review = Some(Review::Recover);
            return;
        }

        // Unassigned entries already contain the missing files.
        for (dest, source) in self.previous.files.iter_mut().zip(overlay.iter()) {
            if let Some(file) = source {
                dest.name.copy_from_slice(&file.name);
                dest.text.copy_from_slice(&file.text);
            }
        }
        core::mem::swap(&mut self.current, &mut self.previous);
        self.publish();
    }

    fn rollback(&mut self, line: &[u8], reviewed: Option<Review>) {
        if !self.has_previous {
            return print(b"error: no previous snapshot\r\n");
        }
        match line {
            b"rollback" => {
                print(b"Restore all files from generation ");
                decimal(self.previous.version());
                print(b". Changes to current files:\r\n");
                if Self::changes(self.current, self.previous) {
                    print(b"To replace the file table, type rollback confirm\r\n");
                    self.review = Some(Review::Rollback);
                }
            }
            b"rollback confirm" if reviewed == Some(Review::Rollback) => {
                // Swap the two static buffers, keeping the current disk slot intact.
                // Publish over the older slot with a new, monotonically increasing ID.
                core::mem::swap(&mut self.current, &mut self.previous);
                self.publish();
            }
            b"rollback confirm" => print(b"error: preview with rollback first\r\n"),
            _ => print(b"usage: rollback [confirm]\r\n"),
        }
    }

    pub fn load_display(&self, boot: bool) {
        match self.read(b"display.cfg") {
            Some(record) => crate::console::restore(record),
            None if !boot => print(b"error: absent\r\n"),
            None => {}
        }
    }

    /// An installed system starts in windows once its settings ask for that.
    #[cfg(not(any(installer, recovery)))]
    pub fn starts_desktop(&self) -> bool {
        let record = self.read(b"desktop.cfg").and_then(|r| r.strip_prefix(b"MS5DESKTOP1 "));
        record.is_some_and(|r| r.split(|&b| b == b' ').any(|word| word == b"start=1"))
    }

    pub fn load_layout(&self, boot: bool) {
        match self.read(b"layout.cfg") {
            Some(record) => match Layout::decode(record) {
                Some(layout) => layout.select(),
                None => print(b"error: invalid layout.cfg\r\n"),
            },
            None if !boot => print(b"error: absent\r\n"),
            None => {}
        }
    }

    fn layout(&mut self, line: &[u8]) {
        const USAGE: &[u8] = b"usage: layout us|uk|dvorak|greek|korean|save [NAME]|load\r\n";
        let saved = match line {
            b"layout" => return Layout::current().report(),
            b"layout load" => return self.load_layout(false),
            b"layout save" => Layout::current(),
            _ => {
                if let Some(name) = line.strip_prefix(b"layout save ") {
                    let Some(layout) = Layout::parse(name) else { return print(USAGE) };
                    layout
                } else if let Some(layout) = line.strip_prefix(b"layout ").and_then(Layout::parse) {
                    return layout.select();
                } else {
                    return print(USAGE);
                }
            }
        };
        self.save_setting(b"layout", b"layout.cfg", saved.record(), |old| Layout::decode(old).is_some());
    }

    fn save_setting(&mut self, label: &[u8], name: &[u8], record: &[u8], valid: fn(&[u8]) -> bool) {
        let files = &self.current.files;
        let slot = files.iter().position(|file| unpack(&file.name) == name);
        if let Some(old) = self.read(name) {
            if old == record {
                print(label);
                return print(b" settings unchanged\r\n");
            }
            if !valid(old) {
                print(b"error: move ");
                print(name);
                return print(b" before saving\r\n");
            }
        }
        let target = slot.or_else(|| files.iter().position(|file| file.name[0] == 0));
        self.commit(target, name, record);
    }

    // Sort references only. Browsing must never reorder the snapshot on disk.
    pub fn browse(&mut self, record: &mut [u8; 256], selected: usize, view: usize) -> usize {
        self.review = None;
        let (key, body) = record.split_at_mut(16);
        let deleted = view == 31;
        if deleted && !self.has_previous {
            print(b"No previous snapshot.\r\n");
            return 0;
        }
        let query = if deleted { &b""[..] } else { unpack(body) };
        if query.len() > 106 || !crate::text::valid(query) {
            return usize::MAX;
        }
        let mut entries = [None; 32];
        let mut count = 0usize;
        let source = if deleted { &*self.previous } else { &*self.current };
        for file in source.files.iter().filter(|f| f.name[0] != 0 && f.matches(query)) {
            if deleted && self.read(unpack(&file.name)).is_some() {
                continue;
            }
            let mut next = file;
            for slot in &mut entries {
                match slot {
                    None => {
                        *slot = Some(next);
                        count = count.saturating_add(1);
                        break;
                    }
                    Some(old) if next.name < old.name => core::mem::swap(old, &mut next),
                    _ => {}
                }
            }
        }
        if count == 0 {
            print(if deleted {
                b"No missing files in the previous snapshot.\r\n"
            } else if query.is_empty() {
                b"No settings files yet. For your files under /home use ls.\r\n"
            } else {
                b"No matching files.\r\n"
            });
            return 0;
        }
        let Some(Some(file)) = entries.get(selected) else {
            return usize::MAX;
        };
        store(key, &file.name);
        crate::serial::clear();
        if deleted {
            // The editor saves this draft through the create-only path.
            let text = unpack(&file.text);
            store(body, text);
            print(b"  DELETED     ");
            decimal(selected.saturating_add(1) as u32);
            print(b" / ");
            decimal(count as u32);
            print(b"\r\n  ");
            print(unpack(&file.name));
            print(b"    ");
            decimal(text.len() as u32);
            print(b" bytes\r\n\r\n");
            print(text);
            print(b"\r\n\r\n  Next save replaces this snapshot.\r\n  Up/Down  Move    Enter  Open draft\r\n  Esc      Close\r\n");
            return count;
        }
        if view != 28 {
            let name = unpack(&file.name);
            let previous = view == 30;
            print(if previous { b"  PREVIOUS    " } else { b"  CURRENT     " });
            print(name);
            print(b"\r\n\r\n");
            let text = if previous {
                if self.has_previous { Self::file_bytes(self.previous, name) } else { None }
            } else {
                Some(unpack(&file.text))
            };
            if let Some(bytes) = text {
                decimal(bytes.len() as u32);
                print(b" bytes\r\n\r\n");
                print(bytes);
            } else if self.has_previous {
                print(b"Not in the previous snapshot.");
            } else {
                print(b"No previous snapshot.");
            }
            print(b"\r\n\r\n  Space  List     Up/Down  Move\r\n");
            print(if previous {
                b"  Tab    Current  Esc      Close\r\n  C      Copy previous as\r\n"
            } else {
                b"  Tab    Previous Enter    Edit\r\n  C  Copy    R  Rename    D  Delete\r\n"
            });
            return count;
        }
        print(b"  SETTINGS FILES  ");
        decimal(selected.saturating_add(1) as u32);
        print(b" / ");
        decimal(count as u32);
        print(b"\r\n");
        if !query.is_empty() {
            print(b"  Search: ");
            excerpt(query, 26);
        }
        print(b"\r\n");
        let first = selected / 5 * 5;
        for item in entries.iter().skip(first).take(5) {
            let Some(row) = item else { break };
            print(if core::ptr::eq(*row, *file) { b"> " } else { b"  " });
            let name = unpack(&row.name);
            print(name);
            for _ in name.len()..19 {
                print(b" ");
            }
            decimal(unpack(&row.text).len() as u32);
            print(b" bytes\r\n");
        }
        print(b"\r\n  Preview\r\n  ");
        let text = unpack(&file.text);
        let mut start = 0;
        if !query.is_empty() {
            if let Some(hit) = text.windows(query.len()).find(|w| *w == query) {
                let offset = (hit.as_ptr() as usize).saturating_sub(text.as_ptr() as usize);
                if offset.saturating_add(query.len()) > 68 {
                    start = offset;
                }
            }
        }
        if start > 0 {
            print(b"...");
        }
        excerpt(text.get(start..).unwrap_or_default(), 68);
        print(b"\r\n\r\n  Up/Down  Move   Left/Right  Page\r\n  Space  Read   Enter  Edit   Esc  Exit\r\n  C  Copy    R  Rename    D  Delete\r\n");
        count
    }

    // A padded 16-byte filename followed by one shell line of literal text.
    pub fn edit_record(
        &mut self,
        record: &mut [u8; 256],
        create: bool,
        save: Option<usize>,
    ) -> usize {
        self.review = None;
        let (key, body) = record.split_at_mut(16);
        let name = unpack(key);
        if !valid_name(name) {
            print(b"error: invalid name\r\n");
            return usize::MAX;
        }
        let files = &self.current.files;
        let found = files.iter().position(|f| f.name == key);
        let (target, old) = match (create, found.and_then(|i| files.get(i))) {
            (false, Some(file)) => (found, unpack(&file.text)),
            (true, None) => {
                let free = files.iter().position(|f| f.name[0] == 0);
                if free.is_none() {
                    print(b"error: full\r\n");
                    return usize::MAX;
                }
                (free, &b""[..])
            }
            (true, Some(_)) => {
                print(b"error: exists (use edit NAME)\r\n");
                return usize::MAX;
            }
            (false, None) => {
                print(b"error: absent (use new NAME)\r\n");
                return usize::MAX;
            }
        };
        if let Some(size) = save {
            let Some(text) = body.get(..size).filter(|s| !s.is_empty() && crate::text::valid(s))
            else {
                print(b"error: expected nonempty text\r\n");
                return usize::MAX;
            };
            if text == old {
                print(b"unchanged\r\n");
            } else {
                self.commit(target, name, text);
            }
            return size;
        }
        store(body, old);
        old.len()
    }

    pub fn command(&mut self, line: &[u8]) {
        // Only the next filesystem command can consume a preview.
        let reviewed = self.review.take();
        if line == b"repair" || line.starts_with(b"repair ") {
            #[cfg(live)]
            return print(b"error: repair requires a persistent disk\r\n");
            #[cfg(not(live))]
            return self.repair(line, reviewed);
        }
        if line == b"recover" || line.starts_with(b"recover ") {
            return self.recover(line, reviewed);
        }
        if line == b"rollback" || line.starts_with(b"rollback ") {
            return self.rollback(line, reviewed);
        }
        if line == b"layout" || line.starts_with(b"layout ") {
            return self.layout(line);
        }
        if line == b"display save" {
            let Some(record) = crate::console::current_record() else {
                return print(b"error: serial only\r\n");
            };
            return self.save_setting(b"display", b"display.cfg", record, |old| crate::console::preset(old).is_some());
        }
        if line == b"display load" {
            return self.load_display(false);
        }
        if line == b"display" || line.starts_with(b"display ") {
            return crate::console::configure(line);
        }
        if line == b"df" || line == b"du" {
            return self.usage(line == b"du");
        }
        if line == b"find" {
            return self.find(b"");
        }
        if let Some(query) = line.strip_prefix(b"find ") {
            return self.find(query);
        }
        if line == b"vm" || line.starts_with(b"vm ") {
            return self.profile(line, reviewed);
        }
        let command = line
            .split(|&b| matches!(b, b' ' | b'|' | b'>'))
            .next()
            .unwrap_or_default();
        let history = command == b"previous"
            || line == b"changes"
            || line.starts_with(b"restore ")
            || line.starts_with(b"revert ");
        if history && !self.has_previous {
            return print(b"error: no previous snapshot\r\n");
        }
        if line == b"changes" {
            Self::changes(self.previous, self.current);
            return;
        }
        if matches!(command, b"ls" | b"previous" | b"cat" | b"sort") {
            return lines::run(self, history, line);
        }
        let source = if history {
            &*self.previous
        } else {
            &*self.current
        };
        let mut parts = line.splitn(3, |&v| v == b' ');
        let op = parts.next().unwrap_or_default();
        let name = parts.next().unwrap_or_default();
        let text = parts.next();
        if op == b"cut" && text.is_none() {
            return print(CUT_USAGE);
        }
        if !valid_name(name) {
            return print(b"error: invalid name\r\n");
        }
        let files = &self.current.files;
        let found = source.files.iter().position(|f| unpack(&f.name) == name);
        let mut buffer = [0u8; TEXT_BYTES];
        let (target, key, value) = match (op, text) {
            (b"cut", Some(args)) => {
                let Some(file) = found.and_then(|i| files.get(i)) else {
                    return print(b"error: absent\r\n");
                };
                let Some(selected) =
                    Cut::parse(args).and_then(|cut| cut.select(unpack(&file.text)))
                else {
                    return print(CUT_USAGE);
                };
                print(selected);
                return print(b"\r\n");
            }
            (b"stat" | b"du", None) => {
                let Some(file) = found.and_then(|i| files.get(i)) else {
                    return print(b"error: absent\r\n");
                };
                let size = unpack(&file.text).len();
                if op == b"du" {
                    decimal(size as u32);
                    print(b" ");
                    print(name);
                    return print(b"\r\n");
                }
                print(name);
                print(b" bytes=");
                decimal(size as u32);
                print(b" appendable=");
                decimal(TEXT_BYTES.saturating_sub(size) as u32);
                print(b" previous-bytes=");
                if !self.has_previous {
                    print(b"unavailable");
                } else if let Some(old) =
                    self.previous.files.iter().find(|old| old.name == file.name)
                {
                    decimal(unpack(&old.text).len() as u32);
                } else {
                    print(b"absent");
                }
                return print(b"\r\n");
            }
            (b"preview" | b"replace", Some(expression)) => {
                let Some(file) = found.and_then(|i| files.get(i)) else {
                    return print(b"error: absent\r\n");
                };
                let original = unpack(&file.text);
                let Some(edit) = Substitution::parse(expression, true) else {
                    return print(b"usage: preview|replace NAME /old/new/\r\n");
                };
                let result = match edit.apply(original, &mut buffer) {
                    Err(message) => return print(message),
                    Ok(None) => return print(b"no match\r\n"),
                    Ok(Some(0)) => return print(b"error: empty file\r\n"),
                    Ok(Some(n)) => buffer.get(..n).unwrap_or_default(),
                };
                if op == b"preview" {
                    print(result);
                    return print(b"\r\n");
                }
                if result == original {
                    return print(b"file unchanged\r\n");
                }
                (found, name, result)
            }
            (b"revert", None | Some(b"confirm")) => {
                let Some(old) = found.and_then(|i| source.files.get(i)) else {
                    return print(b"error: absent from previous snapshot\r\n");
                };
                let Some(index) = files.iter().position(|file| file.name == old.name) else {
                    return print(b"error: deleted file, use restore NAME DEST\r\n");
                };
                let Some(current) = files.get(index) else {
                    return;
                };
                if current.text == old.text {
                    return print(b"file unchanged\r\n");
                }
                if text.is_none() {
                    print(b"Current: ");
                    print(unpack(&current.text));
                    print(b"\r\nPrevious: ");
                    print(unpack(&old.text));
                    print(b"\r\nTo replace this file, type revert ");
                    print(name);
                    print(b" confirm\r\n");
                    self.review = Some(Review::File(index));
                    return;
                }
                if reviewed != Some(Review::File(index)) {
                    return print(b"error: preview with revert NAME first\r\n");
                }
                // commit replaces the entire previous table before writing.
                buffer.copy_from_slice(&old.text);
                (Some(index), name, unpack(&buffer))
            }
            (b"cp" | b"mv" | b"restore", Some(dest)) => {
                if !valid_name(dest) {
                    return print(b"error: invalid name\r\n");
                }
                let Some(source) = found.and_then(|i| source.files.get(i)) else {
                    return print(b"error: absent\r\n");
                };
                if files.iter().any(|f| unpack(&f.name) == dest) {
                    return print(b"error: exists\r\n");
                }
                buffer.copy_from_slice(&source.text);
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
            (b"write", Some(data)) if (1..=TEXT_BYTES).contains(&data.len()) => (
                found.or_else(|| files.iter().position(|f| f.name[0] == 0)),
                name,
                data,
            ),
            _ => return print(b"error: try help\r\n"),
        };
        self.commit(target, key, value);
    }

    /// Text of the settings file that a program names, or of a short file in
    /// the current folder.
    pub fn argument(&mut self, name: &[u8], out: &mut [u8; TEXT_BYTES]) -> usize {
        if self.folder.is_top() && !name.iter().any(|&b| b == b'/') {
            let text = self.read(name).unwrap_or_default();
            store(out, text);
            return text.len();
        }
        let Some(path) = Path::resolve(&self.folder, name) else { return 0 };
        let mut tree = self.tree();
        let fits = tree.stat(&path).is_ok_and(|item| item.size <= TEXT_BYTES as u64);
        if fits { tree.read(&path, 0, out).unwrap_or(0) } else { 0 }
    }

    /// Copy both file tables for the desktop. Names and text are zero padded.
    pub fn tables(&self, exchange: &mut abi::Exchange) {
        exchange.generation = self.current.version();
        exchange.has_previous = self.has_previous as u32;
        let tables = [
            (&mut exchange.files, &self.current.files, true),
            (&mut exchange.previous, &self.previous.files, self.has_previous),
        ];
        for (out, files, visible) in tables {
            for (dest, file) in out.iter_mut().zip(files) {
                *dest = if visible {
                    abi::File { name: file.name, text: file.text }
                } else {
                    abi::File { name: [0; 16], text: [0; TEXT_BYTES] }
                };
            }
        }
    }

    /// Structured save, delete and rename. The rules and the snapshot commit
    /// match the shell commands. Returns an abi result instead of printing.
    pub fn update(&mut self, op: usize, arg: usize, record: &[u8; 256]) -> usize {
        self.review = None;
        let (key, body) = record.split_at(16);
        let name = unpack(key);
        if !valid_name(name) || key.iter().skip(name.len()).any(|&b| b != 0) {
            return abi::BAD_NAME;
        }
        let slot = |name: &[u8]| self.current.files.iter().position(|f| unpack(&f.name) == name);
        let found = slot(name);
        let (target, value) = match op {
            abi::SAVE => {
                let length = arg & (abi::CREATE - 1);
                let Some(text) = body.get(..length).filter(|t| !t.is_empty() && crate::text::valid(t)) else {
                    return abi::BAD_TEXT;
                };
                if arg & abi::CREATE != 0 && found.is_some() {
                    return abi::EXISTS;
                }
                if found.and_then(|i| self.current.files.get(i)).is_some_and(|f| unpack(&f.text) == text) {
                    return abi::OK;
                }
                (found.or_else(|| slot(b"")), text)
            }
            abi::DELETE | abi::RENAME if found.is_none() => return abi::ABSENT,
            abi::DELETE => (found, &b""[..]),
            _ => {
                let next = unpack(body.get(..16).unwrap_or_default());
                if !valid_name(next) {
                    return abi::BAD_NAME;
                }
                if slot(next).is_some() {
                    return abi::EXISTS;
                }
                let mut text = [0; TEXT_BYTES];
                if let Some(file) = found.and_then(|i| self.current.files.get(i)) {
                    text = file.text;
                }
                self.quietly(found, next, unpack(&text));
                return abi::OK;
            }
        };
        if target.is_none() {
            return abi::FULL;
        }
        self.quietly(target, if op == abi::DELETE { b"" } else { name }, value);
        abi::OK
    }

    /// Settings and the home volume as one file tree.
    pub fn tree(&mut self) -> crate::vfs::Tree<'_, crate::home::Store> {
        crate::vfs::Tree { system: self, home: unsafe { crate::home::volume() } }
    }

    fn quietly(&mut self, target: Option<usize>, key: &[u8], value: &[u8]) {
        self.quiet = true;
        self.commit(target, key, value);
        self.quiet = false;
    }

    fn commit(&mut self, target: Option<usize>, key: &[u8], value: &[u8]) {
        let Some(index) = target else {
            return print(b"error: full\r\n");
        };
        self.preserve();
        let Some(file) = self.current.files.get_mut(index) else {
            return;
        };
        store(&mut file.name, key);
        store(&mut file.text, value);
        self.publish();
    }

    fn preserve(&mut self) {
        // Preserve the last committed state only after all edit checks passed.
        // The inactive buffer can contain a damaged header after recovery.
        // Preserve a complete valid snapshot for a later rollback.
        self.previous.magic = self.current.magic;
        self.previous.generation = self.current.generation;
        self.previous.reserved.copy_from_slice(&self.current.reserved);
        self.previous.checksum = self.current.checksum;
        self.previous.files.copy_from_slice(&self.current.files);
        self.has_previous = true;
    }

    fn publish(&mut self) {
        let Some(next) = self.previous.version().checked_add(1) else {
            print(b"FAIL generation exhausted\r\n");
            crate::halt();
        };
        self.current.generation = next.to_le_bytes();
        self.current.checksum = self.current.crc();
        #[cfg(live)]
        if !self.quiet {
            print(b"saved in RAM only\r\n");
        }
        #[cfg(not(live))]
        {
            self.save_inactive();
            self.second = !self.second;
            if !self.quiet {
                print(b"flushed\r\n");
            }
        }
    }
}

impl crate::vfs::System for Root {
    fn each(&self, older: bool, visit: &mut dyn FnMut(&[u8], &[u8])) {
        if older && !self.has_previous {
            return;
        }
        let source = if older { &*self.previous } else { &*self.current };
        for file in source.files.iter().filter(|f| f.name[0] != 0) {
            visit(unpack(&file.name), unpack(&file.text));
        }
    }

    fn change(&mut self, op: usize, arg: usize, record: &[u8; 256]) -> usize {
        self.update(op, arg, record)
    }
}

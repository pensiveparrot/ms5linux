//! Shell-only stopped VM prototypes. The boot CPU serializes access through
//! the shell call gate. No worker, hardware page tables or vCPU exists yet.
#[path = "vm_archive.rs"]
mod archive;

use super::{
    decimal, print,
    serial::{History, Reason, Session},
    store, unpack,
};
use crate::frames::{self, Frame};

const PAGE: usize = 4096;
const EXTRA: usize = 16;
const OOM: &[u8] = b"error: insufficient VM frames\r\n";
const UNKNOWN: &[u8] = b"error: unknown VM handle\r\n";
type Status = Result<(), &'static [u8]>;

const PAUSED: &[u8] = b"error: resume or stop the paused diagnostic first\r\n";
const IDLE: &[u8] = b"error: no paused diagnostic\r\n";
const READ_ONLY: &[u8] = b"error: VM page is read-only\r\n";
const UNBACKED: &[u8] = b"error: range contains unbacked pages\r\n";

struct Page {
    frame: Frame,
    read_only: bool,
}

impl Page {
    fn new(frame: Frame) -> Self {
        Self {
            frame,
            read_only: false,
        }
    }

    fn duplicate(&self, frame: Frame) -> Self {
        // Both live frame owners map distinct full pages in the supervisor identity map.
        unsafe {
            core::ptr::copy_nonoverlapping(
                self.frame.address() as *const u8,
                frame.address() as *mut u8,
                PAGE,
            );
        }
        Self { frame, read_only: self.read_only }
    }

    fn read(&self, offset: usize) -> Option<u8> {
        // Each frame owns an aligned page in the supervisor identity map.
        if offset >= PAGE {
            return None;
        }
        unsafe { Some(*(self.frame.address() as *const u8).add(offset)) }
    }

    fn writable(&mut self, offset: usize) -> Option<&mut u8> {
        if self.read_only || offset >= PAGE {
            return None;
        }
        unsafe { Some(&mut *(self.frame.address() as *mut u8).add(offset)) }
    }
}

fn print_diff(number: u32, reason: &[u8]) {
    print(b"Page ");
    decimal(number);
    print(b" ");
    print(reason);
    print(b"\r\n");
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum MediaSource {
    Attached(u32),
    Detached(u32),
}

pub(super) enum SerialSource {
    Memory(usize, usize),
    Disk(u32, usize, usize),
}

pub(super) enum SectorMode {
    Verify,
    Preview,
    Apply,
}

const DISK_FULL: &[u8] = b"error: RAM disk full (64 nonzero sectors)\r\n";
const SECTOR: usize = 512;
const PER_FRAME: usize = PAGE / SECTOR;
const DISK_FRAMES: usize = 8;
const SLOTS: usize = DISK_FRAMES * PER_FRAME;
const RANGE: &[u8] = b"error: VM range not fully backed\r\n";

// Each lazy, private frame stores eight arbitrary nonzero sectors.
// Empty slots are never read, even after their sector has been discarded.
struct Scratch {
    sectors: u32,
    keys: [Option<u32>; SLOTS],
    data: [Option<Page>; DISK_FRAMES],
}

impl Scratch {
    fn occupied(&self) -> usize {
        self.keys.iter().flatten().fold(0usize, |n, _| n.saturating_add(1))
    }

    // Logical order is independent of sparse slot allocation order. Prefer
    // pages beyond the cursor, then wrap to the opposite end of the disk.
    fn seek_data(&self, cursor: (u32, u8), forward: bool)
        -> Result<Option<(u32, u8)>, &'static [u8]>
    {
        let mut best = None;
        let mut data = [0; SECTOR];
        for &lba in self.keys.iter().flatten() {
            self.read(lba, &mut data)?;
            for (page, bytes) in (0u8..8).zip(data.chunks_exact(64)) {
                if bytes.iter().all(|&byte| byte == 0) {
                    continue;
                }
                let pos = (lba, page);
                let better = match best {
                    None => true,
                    Some(old) if forward => (pos <= cursor, pos) < (old <= cursor, old),
                    Some(old) => (pos < cursor, pos) > (old < cursor, old),
                };
                if better {
                    best = Some(pos);
                }
            }
        }
        Ok(best)
    }

    fn blank(sectors: u32) -> Self {
        Self { sectors, keys: [None; SLOTS], data: [const { None }; DISK_FRAMES] }
    }

    fn duplicate(&self, mut take: impl FnMut() -> Option<Frame>) -> Result<Self, &'static [u8]> {
        let mut copy = Self::blank(self.sectors);
        for (source, target) in self.data.iter().zip(&mut copy.data) {
            if let Some(page) = source {
                *target = Some(page.duplicate(take().ok_or(OOM)?));
            }
        }
        copy.keys = self.keys;
        Ok(copy)
    }

    fn differences(&self, other: &Self) -> Result<u32, &'static [u8]> {
        if self.sectors != other.sectors {
            return Err(b"error: RAM disk capacity mismatch\r\n");
        }
        self.padded_differences(other)
    }

    // Treat addresses past the source capacity as zero. Any nonzero
    // extension sector will appear only in the destination key list.
    fn padded_differences(&self, other: &Self) -> Result<u32, &'static [u8]> {
        let mut count = 0u32;
        self.visit_differences(other, |_| count = count.saturating_add(1))?;
        Ok(count)
    }

    fn visit_differences(&self, other: &Self, mut visit: impl FnMut(u32)) -> Status {
        // Only nonzero sectors have keys. Count shared addresses once,
        // comparing their logical contents regardless of allocation order.
        for &lba in self.keys.iter().flatten() {
            let mut left = [0; SECTOR];
            let mut right = [0; SECTOR];
            self.read(lba, &mut left)?;
            other.read(lba, &mut right)?;
            if left != right {
                visit(lba);
            }
        }
        for &lba in other.keys.iter().flatten() {
            if !self.keys.contains(&Some(lba)) {
                visit(lba);
            }
        }
        Ok(())
    }

    fn read(&self, lba: u32, out: &mut [u8; SECTOR]) -> Status {
        let Some(slot) = self.keys.iter().position(|key| *key == Some(lba)) else {
            out.fill(0);
            return Ok(());
        };
        let page = self.data.get(slot / PER_FRAME).and_then(Option::as_ref).ok_or(OOM)?;
        let base = (slot % PER_FRAME) * SECTOR;
        for (i, byte) in out.iter_mut().enumerate() {
            *byte = page.read(base + i).ok_or(RANGE)?;
        }
        Ok(())
    }

    fn write(&mut self, lba: u32, bytes: &[u8; SECTOR]) -> Status {
        let found = self.keys.iter().position(|key| *key == Some(lba));
        if bytes.iter().all(|&byte| byte == 0) {
            if let Some(slot) = found {
                *self.keys.get_mut(slot).ok_or(RANGE)? = None;
                let index = slot / PER_FRAME;
                let group = self.keys.chunks_exact(PER_FRAME).nth(index).ok_or(RANGE)?;
                if group.iter().all(Option::is_none) {
                    *self.data.get_mut(index).ok_or(RANGE)? = None;
                }
            }
            return Ok(());
        }
        let slot = found.or_else(|| self.keys.iter().position(Option::is_none))
            .ok_or(DISK_FULL)?;
        let frame = self.data.get_mut(slot / PER_FRAME).ok_or(RANGE)?;
        if frame.is_none() {
            *frame = Some(Page::new(unsafe { Frame::take() }.ok_or(OOM)?));
        }
        let page = frame.as_mut().ok_or(OOM)?;
        let base = (slot % PER_FRAME) * SECTOR;
        for (i, &byte) in bytes.iter().enumerate() {
            *page.writable(base + i).ok_or(RANGE)? = byte;
        }
        *self.keys.get_mut(slot).ok_or(RANGE)? = Some(lba);
        Ok(())
    }
}

const DETACHED: &[u8] = b"error: no RAM disk attached\r\n";
const MISSING: &[u8] = b"error: unknown detached disk\r\n";
const DISKLESS: &[u8] = b"error: diskless VM plan\r\n";

struct Machine {
    planned_sectors: u32,
    disk: Option<Scratch>,
    id: u32,
    name: [u8; 16],
    cpus: u32,
    ram: u32,
    paused: Option<Session>,
    low: Page,
    high: Page,
    extra: [Option<(u32, Page)>; EXTRA],
}

impl Machine {
    fn page_count(&self) -> u32 {
        self.ram.saturating_mul(256)
    }

    fn change(
        &mut self,
        first: u32,
        count: u32,
        map: bool,
        mut take: impl FnMut() -> Option<Frame>,
    ) -> Status {
        const RANGE: &[u8] = b"error: select interior guest pages\r\n";
        let end = first.checked_add(count).ok_or(RANGE)?;
        if first == 0 || count == 0 || end >= self.page_count() {
            return Err(RANGE);
        }
        let selected = first..end;
        let mut matches = 0u32;
        let mut free = 0u32;
        for slot in &self.extra {
            match slot {
                None => free = free.saturating_add(1),
                Some((n, page)) if selected.contains(n) => {
                    if !map && page.read_only {
                        return Err(READ_ONLY);
                    }
                    matches = matches.saturating_add(1);
                }
                _ => {}
            }
        }
        if !map {
            if matches != count {
                return Err(UNBACKED);
            }
            for slot in &mut self.extra {
                if slot.as_ref().is_some_and(|(n, _)| selected.contains(n)) {
                    *slot = None;
                }
            }
            return Ok(());
        }
        if matches != 0 {
            return Err(b"error: range overlaps backed pages\r\n");
        }
        if count > free {
            return Err(b"error: limit 16 extra pages per handle\r\n");
        }
        // Stage all frames before publication. Dropping this array on failure
        // releases every acquired page without disturbing existing mappings.
        let mut pending = [const { None }; EXTRA];
        let mut n = first;
        for slot in &mut pending {
            if n == end {
                break;
            }
            *slot = Some((n, Page::new(take().ok_or(OOM)?)));
            n = n.saturating_add(1);
        }
        let mut staged = pending.iter_mut();
        for slot in &mut self.extra {
            if slot.is_none() {
                *slot = staged.next().and_then(Option::take);
            }
        }
        Ok(())
    }

    fn mapped(&self) -> impl Iterator<Item = (u32, &Page)> {
        [
            (0, &self.low),
            (self.page_count().saturating_sub(1), &self.high),
        ]
        .into_iter()
        .chain(self.extra.iter().flatten().map(|(n, p)| (*n, p)))
    }

    fn diff(&self, other: &Machine) -> Status {
        if self.ram != other.ram {
            return Err(b"error: VM memory sizes differ\r\n");
        }
        // Compare by guest page number, independent of allocation order.
        let mut changed = 0u32;
        for (number, left) in self.mapped() {
            print_diff(number, match other.mapped().find(|(n, _)| *n == number) {
                None => b"left-only",
                Some((_, right)) => {
                    let contents = (0..PAGE).any(|i| left.read(i) != right.read(i));
                    match (contents, left.read_only != right.read_only) {
                        (false, false) => continue,
                        (true, false) => b"contents",
                        (false, true) => b"permissions",
                        (true, true) => b"contents permissions",
                    }
                }
            });
            changed = changed.saturating_add(1);
        }
        for (number, _) in other.mapped() {
            if !self.mapped().any(|(n, _)| n == number) {
                print_diff(number, b"right-only");
                changed = changed.saturating_add(1);
            }
        }
        print(b"Different VM pages=");
        decimal(changed);
        print(b"\r\n");
        Ok(())
    }

    fn pages(&self) {
        print(b"Guest pages (4 KiB) fixed=0,");
        decimal(self.page_count().saturating_sub(1));
        print(b" extra:");
        for (number, _) in self.extra.iter().flatten() {
            print(b" ");
            decimal(*number);
        }
        print(b"\r\nRead-only pages:");
        let mut any = false;
        for (number, page) in self.mapped() {
            if page.read_only {
                print(b" ");
                decimal(number);
                any = true;
            }
        }
        if !any {
            print(b" none");
        }
        print(b"\r\n");
    }

    fn page(&mut self, number: u32) -> Option<&mut Page> {
        if number >= self.page_count() {
            return None;
        }
        if number == 0 {
            return Some(&mut self.low);
        }
        if number == self.page_count().checked_sub(1)? {
            return Some(&mut self.high);
        }
        Some(
            &mut self
                .extra
                .iter_mut()
                .flatten()
                .find(|(n, _)| *n == number)?
                .1,
        )
    }

    fn at(&mut self, address: usize) -> Option<&mut Page> {
        self.page(u32::try_from(address / PAGE).ok()?)
    }
}

struct Detached {
    id: u32,
    disk: Scratch,
}

type Media = [Option<Detached>; 4];

pub struct Table {
    media: Media,
    last_disk: u32,
    last: u32,
    history: History,
    slots: [Option<Machine>; 4],
}

impl Table {
    pub const fn new() -> Self {
        Self {
            media: [const { None }; 4],
            last_disk: 0,
            last: 0,
            history: History::new(),
            slots: [const { None }; 4],
        }
    }

    pub fn clear(&mut self) {
        self.media = [const { None }; 4];
        for slot in &mut self.slots {
            if let Some(machine) = slot.take() {
                if let Some(session) = machine.paused {
                    self.history.record(machine.id, &session, Reason::Reset);
                }
            }
        }
    }

    fn vacant(&self) -> Result<(usize, u32), &'static [u8]> {
        let id = self
            .last
            .checked_add(1)
            .ok_or(&b"error: VM IDs exhausted\r\n"[..])?;
        let slot = self
            .slots
            .iter()
            .position(Option::is_none)
            .ok_or(&b"error: close a VM handle first\r\n"[..])?;
        Ok((slot, id))
    }

    fn publish(&mut self, slot: usize, machine: Machine) -> Result<u32, &'static [u8]> {
        let id = machine.id;
        let entry = self.slots.get_mut(slot).filter(|s| s.is_none()).ok_or(UNKNOWN)?;
        *entry = Some(machine);
        self.last = id;
        Ok(id)
    }

    fn allocate(
        &mut self,
        name: &[u8],
        cpus: u32,
        ram: u32,
        capacity: u32,
        restored: Option<Scratch>,
        mut take: impl FnMut() -> Option<Frame>,
    ) -> Result<u32, &'static [u8]> {
        let (slot, id) = self.vacant()?;
        let planned_sectors = capacity.saturating_mul(2048);
        let disk = match restored {
            Some(disk) if disk.sectors != planned_sectors => {
                return Err(b"error: RAM disk capacity mismatch\r\n");
            }
            Some(disk) => Some(disk),
            None => (capacity != 0).then_some(Scratch::blank(planned_sectors)),
        };
        let mut label = [0; 16];
        store(&mut label, name);
        // A failed second allocation drops the first before returning.
        let low = take().ok_or(OOM)?;
        let high = take().ok_or(OOM)?;
        self.publish(slot, Machine {
            planned_sectors,
            disk,
            id,
            name: label,
            cpus,
            ram,
            paused: None,
            low: Page::new(low),
            high: Page::new(high),
            extra: [const { None }; EXTRA],
        })
    }

    fn duplicate(
        &mut self,
        source: u32,
        mut take: impl FnMut() -> Option<Frame>,
    ) -> Result<u32, &'static [u8]> {
        let (slot, id) = self.vacant()?;
        let original = self.stopped(source)?;
        let mut copy = Machine {
            planned_sectors: original.planned_sectors,
            disk: None,
            id,
            name: original.name,
            cpus: original.cpus,
            ram: original.ram,
            paused: None,
            low: original.low.duplicate(take().ok_or(OOM)?),
            high: original.high.duplicate(take().ok_or(OOM)?),
            extra: [const { None }; EXTRA],
        };
        for (entry, target) in original.extra.iter().zip(&mut copy.extra) {
            if let Some((number, page)) = entry {
                *target = Some((*number, page.duplicate(take().ok_or(OOM)?)));
            }
        }
        if let Some(disk) = &original.disk {
            copy.disk = Some(disk.duplicate(take)?);
        }
        self.publish(slot, copy)
    }

    pub fn diff(&self, left: u32, right: u32) -> Status {
        if left == right {
            return Err(b"error: choose two different VM handles\r\n");
        }
        let find = |id| self.slots.iter().flatten().find(|m| m.id == id).ok_or(UNKNOWN);
        let (a, b) = (find(left)?, find(right)?);
        if a.paused.is_some() || b.paused.is_some() {
            return Err(PAUSED);
        }
        a.diff(b)
    }

    pub fn copy(&mut self, source: u32) -> Result<u32, &'static [u8]> {
        self.duplicate(source, || unsafe { Frame::take() })
    }

    pub fn open(&mut self, name: &[u8], cpus: u32, ram: u32, capacity: u32) -> Result<u32, &'static [u8]> {
        self.allocate(name, cpus, ram, capacity, None, || unsafe { Frame::take() })
    }

    fn machine(&mut self, id: u32) -> Result<&mut Machine, &'static [u8]> {
        Self::lookup(&mut self.slots, id)
    }

    fn lookup(slots: &mut [Option<Machine>], id: u32) -> Result<&mut Machine, &'static [u8]> {
        slots.iter_mut().flatten().find(|m| m.id == id).ok_or(UNKNOWN)
    }

    fn stopped(&mut self, id: u32) -> Result<&mut Machine, &'static [u8]> {
        Self::idle(&mut self.slots, id)
    }

    fn idle(slots: &mut [Option<Machine>], id: u32) -> Result<&mut Machine, &'static [u8]> {
        let machine = Self::lookup(slots, id)?;
        if machine.paused.is_some() {
            return Err(PAUSED);
        }
        Ok(machine)
    }

    fn media_source(&mut self, source: MediaSource) -> Result<&Scratch, &'static [u8]> {
        match source {
            MediaSource::Detached(id) => self.detached(id),
            MediaSource::Attached(id) => {
                let machine = self.stopped(id)?;
                if machine.planned_sectors == 0 {
                    return Err(DISKLESS);
                }
                machine.disk.as_ref().ok_or(DETACHED)
            }
        }
    }

    fn detached(&self, id: u32) -> Result<&Scratch, &'static [u8]> {
        self.media
            .iter()
            .flatten()
            .find(|d| d.id == id)
            .map(|d| &d.disk)
            .ok_or(MISSING)
    }

    // Reserve an empty slot and check the ID before moving or copying any frame.
    fn store_disk(
        &mut self,
        build: impl FnOnce(&mut Self) -> Result<Scratch, &'static [u8]>,
    ) -> Result<u32, &'static [u8]> {
        let index = self.media.iter().position(Option::is_none)
            .ok_or(&b"error: detached disk table full\r\n"[..])?;
        let id = self.last_disk.checked_add(1).ok_or(&b"error: disk IDs exhausted\r\n"[..])?;
        let disk = build(self)?;
        *self.media.get_mut(index).ok_or(MISSING)? = Some(Detached { id, disk });
        self.last_disk = id;
        Ok(id)
    }

    fn capacity(mib: u32) -> Result<u32, &'static [u8]> {
        if !(1..=262144).contains(&mib) {
            return Err(b"error: disk capacity must be 1..262144 MiB\r\n");
        }
        Ok(mib * 2048)
    }

    pub fn create_disk(&mut self, mib: u32) -> Result<u32, &'static [u8]> {
        let sectors = Self::capacity(mib)?;
        self.store_disk(|_| Ok(Scratch::blank(sectors)))
    }

    pub fn clone_disk(&mut self, id: u32, mib: Option<u32>) -> Result<u32, &'static [u8]> {
        self.store_disk(|table| {
            let source = table.detached(id)?;
            let sectors = match mib {
                Some(size) => Self::capacity(size)?,
                None => source.sectors,
            };
            if sectors < source.sectors {
                return Err(b"error: clone cannot shrink RAM disk\r\n");
            }
            let mut copy = source.duplicate(|| unsafe { Frame::take() })?;
            copy.sectors = sectors;
            Ok(copy)
        })
    }

    pub(super) fn view_sector(&mut self, source: MediaSource, lba: u32, page: u8, key: usize)
        -> Result<(u32, u8), &'static [u8]>
    {
        const HEX: &[u8; 16] = b"0123456789ABCDEF";
        let disk = self.media_source(source)?;
        let lba = if key == 6 { lba.min(disk.sectors.saturating_sub(1)) } else { lba };
        if lba >= disk.sectors || page > 7 {
            return Err(b"error: sector outside VM disk\r\n");
        }
        let (lba, page) = match key {
            110 | 112 => disk.seek_data((lba, page), key == 110)?
                .unwrap_or((lba, page)),
            _ => (lba, page),
        };
        let mut data = [0; SECTOR];
        disk.read(lba, &mut data)?;
        crate::serial::clear();
        let id = match source {
            MediaSource::Attached(id) => { print(b"  VM handle "); id }
            MediaSource::Detached(id) => { print(b"  RAM disk "); id }
        };
        decimal(id);
        print(b"    READ ONLY\r\n  LBA ");
        decimal(lba);
        print(b"    Page ");
        decimal(u32::from(page).saturating_add(1));
        print(b"/8\r\n  Nonzero sectors: ");
        decimal(disk.occupied() as u32);
        print(b"\r\n");
        for (row, bytes) in (0usize..64).zip(data.chunks_exact(8)) {
            if row / 8 != usize::from(page) {
                continue;
            }
            let offset = row.wrapping_mul(8);
            print(&[HEX[(offset >> 8) & 15], HEX[(offset >> 4) & 15], HEX[offset & 15], b' ']);
            for &byte in bytes {
                print(&[HEX[usize::from(byte >> 4)], HEX[usize::from(byte & 15)], b' ']);
            }
            print(b" ");
            for &byte in bytes {
                print(&[if (32..=126).contains(&byte) { byte } else { b'.' }]);
            }
            print(b"\r\n");
        }
        print(b"\r\n  N next data     P previous data\r\n  Up/Down page   Left/Right sector\r\n  Home/End first/last page   Esc exit\r\n");
        Ok((lba, page))
    }

    pub fn inspect_disk(&self, id: u32) -> Status {
        let disk = self.detached(id)?;
        print(b"Volatile disk MiB=");
        decimal(disk.sectors / 2048);
        print(b" frame bytes=");
        let frames = disk.data.iter().flatten().count() as u32;
        decimal(frames.saturating_mul(PAGE as u32));
        print(b"\r\nNonzero sectors:");
        if frames == 0 {
            print(b" none");
        }
        for &lba in disk.keys.iter().flatten() {
            print(b" ");
            decimal(lba);
        }
        print(b"\r\n");
        Ok(())
    }

    fn disk_pair(&self, left: u32, right: u32, extended: bool)
        -> Result<(&Scratch, &Scratch), &'static [u8]>
    {
        if left == right {
            return Err(b"error: choose two different disks\r\n");
        }
        let source = self.detached(left)?;
        let target = self.detached(right)?;
        if extended {
            if target.sectors <= source.sectors {
                return Err(b"error: expected a larger second disk\r\n");
            }
        } else if source.sectors != target.sectors {
            return Err(b"error: RAM disk capacity mismatch\r\n");
        }
        Ok((source, target))
    }

    pub(super) fn view_diff(&self, left: u32, right: u32, extended: bool, key: usize, sector: u8, page: u8)
        -> Result<Option<(u8, u8)>, &'static [u8]>
    {
        let (source, target) = self.disk_pair(left, right, extended)?;
        // At most two disjoint sets of sparse slots. Order by logical address.
        let mut rows = [u32::MAX; SLOTS * 2];
        let mut count = 0u8;
        source.visit_differences(target, |mut lba| {
            for slot in &mut rows {
                if lba < *slot {
                    core::mem::swap(slot, &mut lba);
                }
                if lba == u32::MAX {
                    break;
                }
            }
            count = count.saturating_add(1);
        })?;
        if count == 0 {
            print(b"Different sectors=0\r\n");
            return Ok(None);
        }
        let last = count.saturating_sub(1);
        let index = match key {
            0 => 0,
            2 | 112 => if sector == 0 { last } else { sector.saturating_sub(1) },
            6 | 110 => if sector >= last { 0 } else { sector.saturating_add(1) },
            _ => sector,
        };
        let Some(&lba) = rows.get(usize::from(index)).filter(|_| index < count) else {
            return Err(b"error: invalid disk selection\r\n");
        };
        let mut a = [0; SECTOR];
        let mut b = [0; SECTOR];
        source.read(lba, &mut a)?;
        target.read(lba, &mut b)?;
        let changes = || (0usize..SECTOR).zip(a.iter().zip(&b)).filter(|(_, (x, y))| x != y);
        let total = changes().fold(0u32, |n, _| n.saturating_add(1));
        let end = (total.saturating_sub(1) / 8) as u8;
        let page = match key {
            5 => end,
            16 => page.saturating_sub(1).min(end),
            14 => page.saturating_add(1).min(end),
            _ => 0,
        };
        crate::serial::clear();
        print(b"  DISK DIFF   ");
        decimal(left);
        print(b" -> ");
        decimal(right);
        print(b"\r\n  LBA ");
        decimal(lba);
        print(b"    Sector ");
        decimal(u32::from(index).saturating_add(1));
        print(b"/");
        decimal(u32::from(count));
        print(b"\r\n  Changed bytes ");
        decimal(total);
        print(b"    Page ");
        decimal(u32::from(page).saturating_add(1));
        print(b"/");
        decimal(u32::from(end).saturating_add(1));
        print(b"\r\n  Offset    Left    Right\r\n");
        const HEX: &[u8; 16] = b"0123456789ABCDEF";
        for (n, (off, (&x, &y))) in (0usize..SECTOR).zip(changes()) {
            if n / 8 == usize::from(page) {
                print(b"  ");
                print(&[HEX[(off >> 8) & 15], HEX[(off >> 4) & 15], HEX[off & 15]]);
                print(b"   ");
                for v in [x, y] {
                    let ch = if (32..=126).contains(&v) { v } else { b'.' };
                    print(&[32, 32, 32, 32, HEX[usize::from(v >> 4)], HEX[usize::from(v & 15)], 32, ch]);
                }
                print(b"\r\n");
            }
        }
        print(b"  Left/Right sector   Up/Down page\r\n  Home/End first/last page   Esc exit\r\n");
        Ok(Some((index, page)))
    }

    pub fn compare_disks(&self, left: u32, right: u32, extended: bool) -> Status {
        let (source, target) = self.disk_pair(left, right, extended)?;
        let count = source.padded_differences(target)?;
        if extended {
            print(b"Expected zero extension MiB=");
            decimal(target.sectors.saturating_sub(source.sectors) / 2048);
            print(b"\r\n");
        }
        print(b"Different sectors=");
        decimal(count);
        print(b"\r\n");
        Ok(())
    }

    pub fn detach(&mut self, id: u32) -> Result<u32, &'static [u8]> {
        self.store_disk(|table| {
            let machine = table.stopped(id)?;
            if machine.planned_sectors == 0 {
                return Err(DISKLESS);
            }
            machine.disk.take().ok_or(DETACHED)
        })
    }

    pub fn attach(&mut self, id: u32, disk: u32) -> Status {
        let machine = Self::idle(&mut self.slots, id)?;
        if machine.planned_sectors == 0 {
            return Err(DISKLESS);
        }
        if machine.disk.is_some() {
            return Err(b"error: detach current RAM disk first\r\n");
        }
        let slot = Self::find_disk(&mut self.media, disk)?;
        if slot.as_ref().ok_or(MISSING)?.disk.sectors != machine.planned_sectors {
            return Err(b"error: RAM disk capacity mismatch\r\n");
        }
        // Move the sole owner only after every check succeeds.
        machine.disk = Some(slot.take().ok_or(MISSING)?.disk);
        Ok(())
    }

    fn find_disk(media: &mut Media, id: u32) -> Result<&mut Option<Detached>, &'static [u8]> {
        media.iter_mut().find(|s| s.as_ref().is_some_and(|d| d.id == id)).ok_or(MISSING)
    }

    // None clears a whole sector. File patches preserve bytes outside the range.
    pub(super) fn edit_sector(
        &mut self, id: u32, lba: u32, offset: usize, patch: Option<&[u8]>, mode: SectorMode,
    ) -> Result<u32, &'static [u8]> {
        let disk = &mut Self::find_disk(&mut self.media, id)?.as_mut().ok_or(MISSING)?.disk;
        if lba >= disk.sectors {
            return Err(b"error: sector outside VM disk\r\n");
        }
        let mut sector = [0; SECTOR];
        disk.read(lba, &mut sector)?;
        let changed = if let Some(data) = patch {
            let dst = sector.get_mut(offset..).and_then(|tail| tail.get_mut(..data.len()))
                .ok_or(&b"error: file does not fit sector\r\n"[..])?;
            let mut count = 0u32;
            for (byte, &value) in dst.iter_mut().zip(data) {
                count = count.saturating_add(u32::from(*byte != value));
                *byte = value;
            }
            count
        } else {
            let count = sector.iter().fold(0u32, |n, &b| n.saturating_add(u32::from(b != 0)));
            sector.fill(0);
            count
        };
        if changed != 0 {
            match mode {
                SectorMode::Apply => disk.write(lba, &sector)?,
                SectorMode::Preview if !disk.keys.contains(&Some(lba)) && disk.occupied() == SLOTS => {
                    return Err(DISK_FULL);
                }
                _ => {}
            }
        }
        Ok(changed)
    }

    pub fn discard(&mut self, disk: u32) -> Status {
        *Self::find_disk(&mut self.media, disk)? = None;
        Ok(())
    }

    pub fn media(&self) {
        for entry in self.media.iter().flatten() {
            print(b"disk ");
            decimal(entry.id);
            print(b" sectors=");
            decimal(entry.disk.sectors);
            print(b" nonzero=");
            decimal(entry.disk.occupied() as u32);
            print(b"/64\r\n");
        }
        print(b"Detached RAM disks=");
        decimal(self.media.iter().flatten().count() as u32);
        print(b"/4 volatile\r\n");
    }

    pub fn input(&mut self, id: u32, text: &[u8]) -> Result<usize, &'static [u8]> {
        let session = self.machine(id)?.paused.as_mut().ok_or(IDLE)?;
        session.enqueue(text)?;
        Ok(session.queued())
    }

    pub fn stop(&mut self, id: u32) -> Status {
        let session = self.machine(id)?.paused.take().ok_or(IDLE)?;
        self.history.record(id, &session, Reason::Stop);
        Ok(())
    }

    pub fn exits(&self, id: Option<u32>) {
        let mut found = false;
        for record in self.history.entries(id) {
            found = true;
            print(b"handle ");
            decimal(record.id);
            print(b" exit=");
            print(record.reason.label());
            print(b" offset=");
            decimal(record.offset);
            print(b" completed=");
            decimal(record.completed);
            print(b"\r\n");
        }
        if !found {
            print(b"No recorded serial exits\r\n");
        }
    }

    pub(super) fn serial(&mut self, id: u32, start: Option<SerialSource>, steps: u32) -> Status {
        // Take ownership on resume. Errors and HLT drop the session. Only a
        // successful pause puts it back into this handle.
        let mut session = match start {
            Some(SerialSource::Memory(offset, len)) => {
                let mut buffer = [0; 120];
                let code = buffer.get_mut(..len).ok_or(UNBACKED)?;
                self.fetch(id, offset, code)?;
                Session::new(code)?
            }
            Some(SerialSource::Disk(lba, offset, len)) => {
                let disk = self.media_source(MediaSource::Attached(id))?;
                if lba >= disk.sectors {
                    return Err(b"error: sector outside VM disk\r\n");
                }
                let mut sector = [0; SECTOR];
                disk.read(lba, &mut sector)?;
                let code = sector.get(offset..).and_then(|tail| tail.get(..len))
                    .ok_or(&b"error: code must fit in one sector\r\n"[..])?;
                Session::new(code)?
            }
            None => self.machine(id)?.paused.take().ok_or(IDLE)?,
        };
        let result = match session.advance(steps) {
            Err(fault) => {
                self.history.record(id, &session, Reason::Fault(fault));
                return Err(fault.message());
            }
            Ok(result) => result,
        };
        if let Some(output) = result {
            print(b"Software x86 HLT, virtual COM1: ");
            print(output);
            print(b"\r\n");
            self.history.record(id, &session, Reason::Halt);
        } else {
            print(if session.waiting() {
                b"Waiting for virtual COM1 input, instructions remaining="
            } else {
                b"Software serial paused, instructions remaining="
            });
            decimal(session.remaining());
            print(b"\r\n");
            self.machine(id)?.paused = Some(session);
        }
        Ok(())
    }

    pub fn protect(&mut self, id: u32, first: u32, count: u32, read_only: bool) -> Status {
        let machine = self.stopped(id)?;
        let end = first.checked_add(count).ok_or(UNBACKED)?;
        if count == 0 || count as usize > EXTRA + 2 || end > machine.page_count() {
            return Err(UNBACKED);
        }
        // Validate the entire range under the same exclusive handle borrow.
        for number in first..end {
            machine.page(number).ok_or(UNBACKED)?;
        }
        for number in first..end {
            machine.page(number).ok_or(UNBACKED)?.read_only = read_only;
        }
        Ok(())
    }

    // Discard the scratch buffer on any failed fetch before interpreting it.
    fn fetch(&mut self, id: u32, start: usize, code: &mut [u8]) -> Status {
        const RANGE: &[u8] = b"error: VM range not fully backed\r\n";
        let machine = self.stopped(id)?;
        let end = start.checked_add(code.len()).ok_or(RANGE)?;
        for (addr, byte) in (start..end).zip(code) {
            let page = machine.at(addr).ok_or(RANGE)?;
            if !page.read_only {
                return Err(b"error: protect VM code pages read-only first\r\n");
            }
            *byte = page.read(addr % PAGE).ok_or(RANGE)?;
        }
        Ok(())
    }

    pub fn transfer(&mut self, id: u32, start: usize, data: &[u8], load: bool) -> Status {
        const RANGE: &[u8] = b"error: VM range not fully backed\r\n";
        let machine = self.machine(id)?;
        if load && machine.paused.is_some() {
            return Err(PAUSED);
        }
        if data.is_empty() {
            return Err(b"error: empty VM input\r\n");
        }
        let end = start.checked_add(data.len()).ok_or(RANGE)?;
        // Check every touched page before changing any byte. The shell gate
        // serializes mappings and close for the duration of this borrow.
        let mut address = start;
        while address < end {
            if machine.at(address).ok_or(RANGE)?.read_only && load {
                return Err(READ_ONLY);
            }
            address = address.saturating_add(PAGE - address % PAGE);
        }
        for (addr, &value) in (start..end).zip(data) {
            let page = machine.at(addr).ok_or(RANGE)?;
            if load {
                *page.writable(addr % PAGE).ok_or(READ_ONLY)? = value;
            } else if page.read(addr % PAGE) != Some(value) {
                return Err(b"error: VM bytes differ\r\n");
            }
        }
        Ok(())
    }

    pub fn sector(&mut self, id: u32, request: Option<(bool, u32, usize)>) -> Status {
        let machine = self.stopped(id)?;
        if machine.planned_sectors == 0 {
            return Err(DISKLESS);
        }
        let disk = machine.disk.as_ref().ok_or(DETACHED)?;
        let Some((write, lba, start)) = request else {
            print(b"RAM disk sectors=");
            decimal(disk.sectors);
            print(b" nonzero=");
            decimal(disk.occupied() as u32);
            print(b"/64 volatile\r\n");
            return Ok(());
        };
        if lba >= disk.sectors {
            return Err(b"error: sector outside VM disk\r\n");
        }
        let mut bytes = [0; SECTOR];
        if write {
            // Gather the entire source before committing or allocating.
            let end = start.checked_add(SECTOR).ok_or(RANGE)?;
            for (addr, byte) in (start..end).zip(&mut bytes) {
                *byte = machine.at(addr).and_then(|p| p.read(addr % PAGE)).ok_or(RANGE)?;
            }
            machine.disk.as_mut().ok_or(DETACHED)?.write(lba, &bytes)
        } else {
            disk.read(lba, &mut bytes)?;
            self.transfer(id, start, &bytes, true)
        }
    }

    pub fn pages(&mut self, id: u32) -> Status {
        self.machine(id)?.pages();
        Ok(())
    }

    pub fn change(&mut self, id: u32, first: u32, count: u32, map: bool) -> Status {
        self.stopped(id)?
            .change(first, count, map, || unsafe { Frame::take() })
    }

    pub fn close(&mut self, id: u32) -> bool {
        for slot in &mut self.slots {
            if slot.as_ref().is_some_and(|m| m.id == id) {
                if let Some(session) = slot.take().and_then(|m| m.paused) {
                    self.history.record(id, &session, Reason::Close);
                }
                return true;
            }
        }
        false
    }

    pub fn list(&self) {
        let mut count = 0u32;
        for m in self.slots.iter().flatten() {
            print(b"handle ");
            decimal(m.id);
            print(b" ");
            print(unpack(&m.name));
            print(b" vCPU=");
            decimal(m.cpus);
            print(b" RAM-MiB=");
            decimal(m.ram);
            print(b" backed-KiB=");
            decimal(8 + 4 * m.extra.iter().flatten().count() as u32);
            if let Some(session) = &m.paused {
                print(if session.waiting() {
                    b" serial-waiting remaining="
                } else {
                    b" serial-paused remaining="
                });
                decimal(session.remaining());
                print(b" queued=");
                decimal(session.queued() as u32);
                print(b"\r\n");
            } else {
                print(b" stopped\r\n");
            }
            count = count.saturating_add(1);
        }
        print(b"VM handles=");
        decimal(count);
        print(b"\r\n");
    }

    fn byte(&mut self, id: u32, address: usize) -> Option<&mut u8> {
        self.machine(id).ok()?.at(address)?.writable(address % PAGE)
    }
}

// Safety: run once with interrupts masked, before the shell owns HANDLES.
pub unsafe fn probe() -> Option<()> {
    let before = frames::free();
    let table = &mut *core::ptr::addr_of_mut!(super::HANDLES);
    let mut single = Some(unsafe { Frame::take()? });
    table.allocate(b"partial", 1, 512, 0, None, || single.take()).err()?;
    if unsafe { frames::free() } != before {
        return None;
    }
    let a = table.open(b"A", 1, 512, 1).ok()?;
    let b = table.open(b"B", 1, 512, 0).ok()?;
    let end = 512 << 20;
    for addr in [0, PAGE - 1, end - PAGE, end - 1] {
        *table.byte(a, addr)? = 42;
        if *table.byte(b, addr)? != 0 {
            return None;
        }
        *table.byte(b, addr)? = 7;
        if *table.byte(a, addr)? != 42 {
            return None;
        }
    }
    for addr in [PAGE, end - PAGE - 1, end, usize::MAX] {
        if table.byte(a, addr).is_some() {
            return None;
        }
    }
    let edge = PAGE - 2;
    table.transfer(a, edge, b"AB", true).ok()?;
    if table.transfer(a, edge, b"XYZ", true).is_ok()
        || table.transfer(a, usize::MAX, b"x", true).is_ok()
        || table.transfer(a, end - 1, b"AB", true).is_ok()
        || table.transfer(a, 0, b"", true).is_ok()
    {
        return None;
    }
    table.transfer(a, edge, b"AB", false).ok()?;
    table.change(a, 1, 2, true).ok()?;
    table.change(b, 1, 2, true).ok()?;
    table.transfer(a, edge, b"ABCD", true).ok()?;
    table.transfer(a, edge, b"ABCD", false).ok()?;
    if table.transfer(b, edge, b"ABCD", false).is_ok() || *table.byte(a, PAGE)? != b'C' {
        return None;
    }
    table.protect(a, 1, 1, true).ok()?;
    if table.transfer(a, edge, b"XXXX", true) != Err(READ_ONLY)
        || table.change(a, 1, 2, false) != Err(READ_ONLY)
        || table.protect(a, 1, 3, false).is_ok()
        || table.byte(a, PAGE).is_some()
    {
        return None;
    }
    table.transfer(a, edge, b"ABCD", false).ok()?;
    if table.sector(b, Some((false, 0, 0))).is_ok() {
        return None;
    }
    table.sector(a, Some((true, 2047, edge))).ok()?;
    // Fail on the disk frame. Earlier copies must be reclaimed, including
    // the protected page, without publishing a handle or spending its ID.
    let free = frames::free();
    let mut supply = (0..4).map(|_| Frame::take()).flatten();
    if table.duplicate(a, || supply.next()) != Err(OOM) || frames::free() != free || table.last != b {
        return None;
    }
    let copy = table.copy(a).ok()?;
    table.transfer(copy, edge, b"ABCD", false).ok()?;
    if table.byte(copy, PAGE).is_some() || *table.byte(copy, end - 1)? != 42 {
        return None;
    }
    table.sector(copy, Some((false, 2047, 0))).ok()?;
    table.transfer(copy, 0, b"ABCD", false).ok()?;
    table.protect(copy, 1, 1, false).ok()?;
    table.transfer(copy, edge, b"XXXX", true).ok()?;
    table.transfer(a, edge, b"ABCD", false).ok()?;
    if !table.close(copy) || frames::free() != free {
        return None;
    }
    // A zero overwrite releases the last disk frame.
    table.sector(a, Some((true, 2047, 512))).ok()?;
    if frames::free() != free.saturating_add(1) {
        return None;
    }
    table.transfer(b, edge, b"XXXX", true).ok()?;
    table.protect(a, 1, 1, false).ok()?;
    *table.byte(a, PAGE)? = 31;
    *table.byte(a, 3 * PAGE - 1)? = 32;
    let baseline = unsafe { frames::free() };
    let mut single = Some(unsafe { Frame::take()? });
    let result = table.machine(a).ok()?.change(3, 2, true, || single.take());
    if result != Err(OOM)
        || unsafe { frames::free() } != baseline
        || table.byte(a, 3 * PAGE).is_some()
        || *table.byte(b, PAGE)? != b'X'
        || table.change(a, 2, 2, false).is_ok()
        || *table.byte(a, 3 * PAGE - 1)? != 32
    {
        return None;
    }
    table.change(a, 1, 1, false).ok()?;
    if table.byte(a, PAGE).is_some() {
        return None;
    }
    table.change(a, 1, 1, true).ok()?;
    if *table.byte(a, PAGE)? != 0 || *table.byte(a, 3 * PAGE - 1)? != 32 {
        return None;
    }
    // Detaching transfers frame ownership to the shell until table cleanup.
    let initial = frames::free();
    for lba in 0..SLOTS as u32 {
        table.sector(a, Some((true, lba, 0))).ok()?;
    }
    let detached = table.detach(a).ok()?;
    let full = frames::free();
    if full.saturating_add(DISK_FRAMES) != initial {
        return None;
    }
    // Fail on the final frame and verify rollback of the partial clone.
    let mut supply = (1..DISK_FRAMES).filter_map(|_| Frame::take());
    let failed = table.store_disk(|t| t.detached(detached)?.duplicate(|| supply.next()));
    if failed != Err(OOM) || table.last_disk != detached || frames::free() != full {
        return None;
    }
    let cloned = table.clone_disk(detached, None).ok()?;
    let source = table.detached(detached).ok()?;
    if table.detached(cloned).ok()?.differences(source).ok()? != 0 {
        return None;
    }
    if table.attach(b, detached) != Err(DISKLESS) || table.detach(a) != Err(DETACHED) {
        return None;
    }
    table.attach(a, cloned).ok()?;
    let copied = frames::free();
    for lba in 0..PER_FRAME as u32 {
        table.sector(a, Some((true, lba, 512))).ok()?;
    }
    if frames::free() != copied.saturating_add(1) {
        return None;
    }
    table.sector(a, Some((false, SLOTS as u32 - 1, 512))).ok()?;
    if *table.byte(a, 512)? != 42 {
        return None;
    }
    if !table.close(a) {
        return None;
    }
    let c = table.open(b"C", 1, 512, 0).ok()?;
    if table.byte(a, 0).is_some()
        || table.close(a)
        || *table.byte(c, 0)? != 0
        || *table.byte(c, end - 1)? != 0
        || *table.byte(b, 0)? != 7
    {
        return None;
    }
    table.clear();
    table.last = 0;
    table.last_disk = 0;
    (frames::free() == before).then_some(())
}

//! Shell-only stopped VM prototypes. The boot CPU serializes access through
//! the shell call gate. No worker, hardware page tables or vCPU exists yet.
use super::{decimal, print, store, unpack};
use crate::frames::{self, Frame};

const PAGE: usize = 4096;
const EXTRA: usize = 16;
const OOM: &[u8] = b"error: insufficient VM frames\r\n";
const UNKNOWN: &[u8] = b"error: unknown VM handle\r\n";
type Status = Result<(), &'static [u8]>;

struct Machine {
    id: u32,
    name: [u8; 16],
    cpus: u32,
    ram: u32,
    low: Frame,
    high: Frame,
    extra: [Option<(u32, Frame)>; EXTRA],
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
                Some((n, _)) if selected.contains(n) => matches = matches.saturating_add(1),
                _ => {}
            }
        }
        if !map {
            if matches != count {
                return Err(b"error: range contains unbacked pages\r\n");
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
            *slot = Some((n, take().ok_or(OOM)?));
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

    fn pages(&self) {
        print(b"Guest pages (4 KiB) fixed=0,");
        decimal(self.page_count().saturating_sub(1));
        print(b" extra:");
        for (number, _) in self.extra.iter().flatten() {
            print(b" ");
            decimal(*number);
        }
        print(b"\r\n");
    }

    // A borrow cannot outlive the machine or cross an unassigned page.
    fn byte(&mut self, address: usize) -> Option<&mut u8> {
        let end = (self.ram as usize).checked_mul(1 << 20)?;
        let frame = if address < PAGE {
            &self.low
        } else if address < end && address >= end.checked_sub(PAGE)? {
            &self.high
        } else if address < end {
            let number = (address / PAGE) as u32;
            &self.extra.iter().flatten().find(|(n, _)| *n == number)?.1
        } else {
            return None;
        };
        let offset = address % PAGE;
        // Each Frame owns an aligned page in the supervisor identity map.
        unsafe { Some(&mut *(frame.address() as *mut u8).add(offset)) }
    }
}

pub struct Table {
    last: u32,
    slots: [Option<Machine>; 4],
}

impl Table {
    pub const fn new() -> Self {
        Self {
            last: 0,
            slots: [const { None }; 4],
        }
    }

    pub fn clear(&mut self) {
        for slot in &mut self.slots {
            *slot = None;
        }
    }

    fn allocate(
        &mut self,
        name: &[u8],
        cpus: u32,
        ram: u32,
        mut take: impl FnMut() -> Option<Frame>,
    ) -> Result<u32, &'static [u8]> {
        let id = self
            .last
            .checked_add(1)
            .ok_or(&b"error: VM IDs exhausted\r\n"[..])?;
        let slot = self
            .slots
            .iter_mut()
            .find(|s| s.is_none())
            .ok_or(&b"error: close a VM handle first\r\n"[..])?;
        let mut label = [0; 16];
        store(&mut label, name);
        // A failed second allocation drops the first before returning.
        let low = take().ok_or(OOM)?;
        let high = take().ok_or(OOM)?;
        *slot = Some(Machine {
            id,
            name: label,
            cpus,
            ram,
            low,
            high,
            extra: [const { None }; EXTRA],
        });
        self.last = id;
        Ok(id)
    }

    pub fn open(&mut self, name: &[u8], cpus: u32, ram: u32) -> Result<u32, &'static [u8]> {
        self.allocate(name, cpus, ram, || unsafe { Frame::take() })
    }

    fn machine(&mut self, id: u32) -> Result<&mut Machine, &'static [u8]> {
        self.slots
            .iter_mut()
            .flatten()
            .find(|m| m.id == id)
            .ok_or(UNKNOWN)
    }

    pub fn transfer(&mut self, id: u32, start: usize, data: &[u8], load: bool) -> Status {
        const RANGE: &[u8] = b"error: VM range not fully backed\r\n";
        let machine = self.machine(id)?;
        if data.is_empty() {
            return Err(b"error: empty VM input\r\n");
        }
        let end = start.checked_add(data.len()).ok_or(RANGE)?;
        // Check every touched page before changing any byte. The shell gate
        // serializes mappings and close for the duration of this borrow.
        let mut address = start;
        while address < end {
            machine.byte(address).ok_or(RANGE)?;
            address = address.saturating_add(PAGE - address % PAGE);
        }
        for (addr, &value) in (start..end).zip(data) {
            let byte = machine.byte(addr).ok_or(RANGE)?;
            if load {
                *byte = value;
            } else if *byte != value {
                return Err(b"error: VM bytes differ\r\n");
            }
        }
        Ok(())
    }

    pub fn pages(&mut self, id: u32) -> Status {
        self.machine(id)?.pages();
        Ok(())
    }

    pub fn change(&mut self, id: u32, first: u32, count: u32, map: bool) -> Status {
        self.machine(id)?
            .change(first, count, map, || unsafe { Frame::take() })
    }

    pub fn close(&mut self, id: u32) -> bool {
        for slot in &mut self.slots {
            if slot.as_ref().is_some_and(|m| m.id == id) {
                *slot = None;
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
            print(b" stopped\r\n");
            count = count.saturating_add(1);
        }
        print(b"VM handles=");
        decimal(count);
        print(b"\r\n");
    }

    fn byte(&mut self, id: u32, address: usize) -> Option<&mut u8> {
        self.machine(id).ok()?.byte(address)
    }
}

// Run before enabling interrupts, against real supervisor frames.
pub fn probe() -> Option<()> {
    let before = unsafe { frames::free() };
    let mut table = Table::new();
    let mut single = Some(unsafe { Frame::take()? });
    table.allocate(b"partial", 1, 512, || single.take()).err()?;
    if unsafe { frames::free() } != before {
        return None;
    }
    let a = table.open(b"A", 1, 512).ok()?;
    let b = table.open(b"B", 1, 512).ok()?;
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
    if table.transfer(b, edge, b"ABCD", false).is_ok()
        || *table.byte(a, PAGE)? != b'C'
    {
        return None;
    }
    *table.byte(a, PAGE)? = 31;
    *table.byte(a, 3 * PAGE - 1)? = 32;
    let baseline = unsafe { frames::free() };
    let mut single = Some(unsafe { Frame::take()? });
    let result = table.machine(a).ok()?.change(3, 2, true, || single.take());
    if result != Err(OOM)
        || unsafe { frames::free() } != baseline
        || table.byte(a, 3 * PAGE).is_some()
        || *table.byte(b, PAGE)? != 0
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
    if !table.close(a) {
        return None;
    }
    let c = table.open(b"C", 1, 512).ok()?;
    if table.byte(a, 0).is_some()
        || table.close(a)
        || *table.byte(c, 0)? != 0
        || *table.byte(c, end - 1)? != 0
        || *table.byte(b, 0)? != 7
    {
        return None;
    }
    table.clear();
    (unsafe { frames::free() } == before).then_some(())
}

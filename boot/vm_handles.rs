//! Shell-only stopped VM prototypes. The boot CPU serializes access through
//! the shell call gate. No worker, hardware page tables or vCPU exists yet.
use super::{decimal, print, store, unpack};
use crate::frames::{self, Frame};

const PAGE: usize = 4096;

struct Machine {
    id: u32,
    name: [u8; 16],
    cpus: u32,
    ram: u32,
    low: Frame,
    high: Frame,
}

impl Machine {
    // Only the first and last pages of the configured GPA range are backed.
    // A borrow cannot outlive the machine or cross an unassigned page.
    fn byte(&mut self, address: usize) -> Option<&mut u8> {
        let end = (self.ram as usize).checked_mul(1 << 20)?;
        let frame = if address < PAGE {
            &self.low
        } else if address < end && address >= end.checked_sub(PAGE)? {
            &self.high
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
        const OOM: &[u8] = b"error: insufficient VM frames\r\n";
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
        });
        self.last = id;
        Ok(id)
    }

    pub fn open(&mut self, name: &[u8], cpus: u32, ram: u32) -> Result<u32, &'static [u8]> {
        self.allocate(name, cpus, ram, || unsafe { Frame::take() })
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
            print(b" backed-KiB=8 stopped\r\n");
            count = count.saturating_add(1);
        }
        print(b"VM handles=");
        decimal(count);
        print(b"\r\n");
    }

    fn byte(&mut self, id: u32, address: usize) -> Option<&mut u8> {
        self.slots
            .iter_mut()
            .flatten()
            .find(|m| m.id == id)?
            .byte(address)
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

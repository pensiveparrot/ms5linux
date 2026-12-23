//! Where each name of a large folder is, so that finding or adding one does not
//! read the folder again. A hash table maps names to entry blocks. A tree of
//! maxima finds the first block with enough room. Both are built when a folder
//! is first used, follow its changes and may be forgotten at any time, so the
//! disk never holds them.
//!
//! The host checks compile this file unchanged.
use crate::page::Run;

/// Slots of the smallest hash table and entry blocks of the smallest tree.
const SLOTS: usize = 512;
const BLOCKS: usize = 1024;
/// Names in one folder before it is read block by block instead.
const MOST: usize = 3 << 18;

pub struct Names {
    /// Identifies the contents of the folder described here. Zero for none.
    tag: u64,
    /// Follows a change that is not saved yet.
    changed: bool,
    count: usize,
    /// Hash of a name above the number of its entry block plus one.
    slots: Option<Run>,
    /// Free bytes of each entry block in the second half. Every other entry
    /// is the larger of the two below it, and the first one is unused.
    rooms: Option<Run>,
}

fn table(run: &Option<Run>) -> &[u8] {
    run.as_ref().map_or(&[], Run::view)
}

impl Names {
    pub const NONE: Self = Self { tag: 0, changed: false, count: 0, slots: None, rooms: None };

    pub fn new(tag: u64) -> Option<Self> {
        Some(Self { tag, changed: false, count: 0, slots: Some(Run::take(SLOTS * 8)?), rooms: Some(Run::take(BLOCKS * 4)?) })
    }

    pub fn is(&self, tag: u64) -> bool {
        self.tag == tag && tag != 0
    }

    /// The folder moved on to new contents that are not saved yet.
    pub fn follow(&mut self, tag: u64) {
        (self.tag, self.changed) = (tag, true);
    }

    pub fn saved(&mut self) {
        self.changed = false;
    }

    /// The change was given up.
    pub fn undo(&mut self) {
        if self.changed {
            *self = Self::NONE;
        }
    }

    // --- Names -----------------------------------------------------------

    fn slot(&self, at: usize) -> u64 {
        table(&self.slots).get(at.wrapping_mul(8)..).and_then(<[u8]>::first_chunk).map_or(0, |b| u64::from_le_bytes(*b))
    }

    fn set_slot(&mut self, at: usize, value: u64) {
        let place = self.slots.as_mut().and_then(|run| run.bytes().get_mut(at.wrapping_mul(8)..)?.first_chunk_mut());
        if let Some(place) = place {
            *place = value.to_le_bytes();
        }
    }

    /// The number of slots is a power of two.
    fn mask(&self) -> usize {
        (table(&self.slots).len() / 8).wrapping_sub(1)
    }

    /// The next block that may hold a name with this hash.
    pub fn next(&self, hash: u32, step: &mut usize) -> Option<u32> {
        // A quarter of the slots is always empty, which ends the search.
        loop {
            let slot = self.slot((hash as usize).wrapping_add(*step) & self.mask());
            *step = step.wrapping_add(1);
            if slot == 0 {
                return None;
            }
            if (slot >> 32) as u32 == hash {
                return Some((slot as u32).wrapping_sub(1));
            }
        }
    }

    fn place(&mut self, slot: u64) {
        let mut at = (slot >> 32) as usize & self.mask();
        while self.slot(at) != 0 {
            at = at.wrapping_add(1) & self.mask();
        }
        self.set_slot(at, slot);
    }

    /// Returns false if there is no memory left to hold it.
    pub fn add(&mut self, hash: u32, block: u32) -> bool {
        let slots = self.mask().wrapping_add(1);
        if self.count.wrapping_mul(4) >= slots.wrapping_mul(3) {
            let Some(wider) = Run::take(slots.wrapping_mul(16)).filter(|_| self.count < MOST) else { return false };
            let old = self.slots.replace(wider);
            for slot in table(&old).as_chunks::<8>().0 {
                if *slot != [0; 8] {
                    self.place(u64::from_le_bytes(*slot));
                }
            }
        }
        self.place(u64::from(hash) << 32 | u64::from(block.wrapping_add(1)));
        self.count = self.count.wrapping_add(1);
        true
    }

    pub fn remove(&mut self, hash: u32, block: u32) {
        let mask = self.mask();
        let slot = u64::from(hash) << 32 | u64::from(block.wrapping_add(1));
        let mut hole = hash as usize & mask;
        while self.slot(hole) != slot {
            if self.slot(hole) == 0 {
                return;
            }
            hole = hole.wrapping_add(1) & mask;
        }
        // Close the gap with later names that would have liked an earlier slot.
        let mut at = hole;
        loop {
            at = at.wrapping_add(1) & mask;
            let next = self.slot(at);
            if next == 0 {
                break;
            }
            let wish = (next >> 32) as usize & mask;
            if at.wrapping_sub(wish) & mask >= at.wrapping_sub(hole) & mask {
                self.set_slot(hole, next);
                hole = at;
            }
        }
        self.set_slot(hole, 0);
        self.count = self.count.wrapping_sub(1);
    }

    // --- Room ------------------------------------------------------------

    fn room(&self, at: usize) -> u16 {
        table(&self.rooms).get(at.wrapping_mul(2)..).and_then(<[u8]>::first_chunk).map_or(0, |b| u16::from_le_bytes(*b))
    }

    fn put_room(&mut self, at: usize, value: u16) {
        let place = self.rooms.as_mut().and_then(|run| run.bytes().get_mut(at.wrapping_mul(2)..)?.first_chunk_mut());
        if let Some(place) = place {
            *place = value.to_le_bytes();
        }
    }

    /// Entry blocks that the tree can describe, a power of two.
    fn blocks(&self) -> usize {
        table(&self.rooms).len() / 4
    }

    /// Returns false if there is no memory left to hold it.
    pub fn set_room(&mut self, block: u32, free: usize) -> bool {
        while block as usize >= self.blocks() {
            let blocks = self.blocks();
            let Some(wider) = Run::take(blocks.wrapping_mul(8)) else { return false };
            let old = self.rooms.replace(wider);
            let rooms = table(&old).as_chunks::<2>().0;
            for at in 0..blocks {
                let room = rooms.get(blocks | at).map_or(0, |room| u16::from_le_bytes(*room));
                self.put_room(blocks.wrapping_mul(2) | at, room);
            }
            for at in (1..blocks.wrapping_mul(2)).rev() {
                self.sum(at);
            }
        }
        let mut at = self.blocks().wrapping_add(block as usize);
        self.put_room(at, free as u16);
        while at > 1 {
            at /= 2;
            self.sum(at);
        }
        true
    }

    fn sum(&mut self, at: usize) {
        let below = at.wrapping_mul(2);
        self.put_room(at, self.room(below).max(self.room(below | 1)));
    }

    /// The first entry block with this many free bytes.
    pub fn first_room(&self, need: usize) -> Option<u32> {
        let fits = |at: usize| usize::from(self.room(at)) >= need;
        if !fits(1) {
            return None;
        }
        let mut at = 1usize;
        while at < self.blocks() {
            at = at.wrapping_mul(2);
            at |= !fits(at) as usize;
        }
        Some(at.wrapping_sub(self.blocks()) as u32)
    }
}

//! Joins neighboring blocks into long transfers between a volume and its disk,
//! and keeps copies of blocks in memory. Writes and reads have separate
//! buffers, so copying a file uses both. The host checks compile this file
//! unchanged over a simulated disk.
use crate::{
    page::Run,
    volume::{Block, Device, BLOCK},
};

/// Most blocks in one transfer.
pub const RUN: usize = 128;
/// The first transfer once reads arrive in order. It doubles from there.
const SOON: u32 = 16;
/// The two buffers.
pub const WRITES: usize = 0;
pub const READS: usize = 1;

/// A disk that moves consecutive blocks between itself and a buffer.
pub trait Bulk {
    /// Memory for RUN blocks.
    fn buffer(&mut self, which: usize) -> &mut [u8];
    fn load(&mut self, span: Span) -> bool;
    fn save(&mut self, span: Span) -> bool;
    /// Make everything saved so far permanent. The last save may have been
    /// nothing but the header of the volume.
    fn flush(&mut self, header: bool) -> bool;
    /// The disk has given up and refuses every request from now on.
    fn stopped(&self) -> bool {
        false
    }
}

/// Consecutive blocks, held at the start of a buffer.
#[derive(Clone, Copy)]
pub struct Span {
    pub first: u32,
    pub count: u32,
}
const NONE: Span = Span { first: 0, count: 0 };

impl Span {
    fn has(&self, block: u32) -> bool {
        block.wrapping_sub(self.first) < self.count
    }

    fn meets(&self, other: Self) -> bool {
        self.count != 0 && other.count != 0 && (self.has(other.first) || other.has(self.first))
    }

    /// Where a block starts in the buffer.
    fn at(&self, block: u32) -> usize {
        block.wrapping_sub(self.first) as usize % RUN * BLOCK
    }
}

/// Copies of blocks. Each block has one possible place, so finding one takes
/// the same time however large the disk and the memory are. The volume checks
/// the checksum of whatever it gets from here.
struct Copies {
    data: Option<Run>,
    /// Number of the block at each place, or zero.
    marks: Option<Run>,
    count: usize,
}

impl Copies {
    fn mark(&mut self, block: u32) -> Option<&mut [u8; 4]> {
        let place = (block as usize).checked_rem(self.count)?;
        self.marks.as_mut()?.bytes().get_mut(place.wrapping_mul(4)..)?.first_chunk_mut()
    }

    fn room(&mut self, block: u32) -> Option<&mut Block> {
        let place = (block as usize).checked_rem(self.count)?;
        self.data.as_mut()?.bytes().get_mut(place.wrapping_mul(BLOCK)..)?.first_chunk_mut()
    }

    fn find(&mut self, block: u32) -> Option<&Block> {
        if block == 0 || *self.mark(block)? != block.to_le_bytes() {
            return None;
        }
        self.room(block).map(|data| &*data)
    }

    fn keep(&mut self, block: u32, data: &Block) {
        if let Some(room) = self.room(block) {
            *room = *data;
        }
        if let Some(mark) = self.mark(block) {
            *mark = block.to_le_bytes();
        }
    }
}

pub struct Buffered<D> {
    pub disk: D,
    copies: Copies,
    blocks: u32,
    /// What the disk still lacks, and what was read ahead from it.
    writes: Span,
    reads: Span,
    /// Block after the last one read, and how many to read ahead next time.
    next: u32,
    ahead: u32,
}

impl<D: Bulk> Buffered<D> {
    pub const fn new(disk: D, blocks: u32) -> Self {
        let copies = Copies { data: None, marks: None, count: 0 };
        Self { disk, copies, blocks, writes: NONE, reads: NONE, next: u32::MAX, ahead: SOON }
    }

    /// Keep copies of up to this many blocks. Works without them, too.
    pub fn remember(&mut self, count: usize) {
        self.copies.data = Run::take(count.wrapping_mul(BLOCK));
        self.copies.marks = Run::take(count.wrapping_mul(4));
        self.copies.count = if self.copies.data.is_some() && self.copies.marks.is_some() { count } else { 0 };
    }

    /// Hand waiting writes to the disk.
    fn drain(&mut self) -> bool {
        let span = core::mem::replace(&mut self.writes, NONE);
        span.count == 0 || self.disk.save(span)
    }

    /// Read a block, and the ones behind it once reads arrive in order.
    fn fetch(&mut self, block: u32) -> bool {
        let count = if block == self.next { self.ahead } else { 1 };
        self.ahead = if count == 1 { SOON } else { count.wrapping_mul(2).min(RUN as u32) };
        let span = Span { first: block, count: count.min(self.blocks.saturating_sub(block)) };
        self.reads = NONE;
        if span.count == 0 || (self.writes.meets(span) && !self.drain()) || !self.disk.load(span) {
            return false;
        }
        self.reads = span;
        for block in span.first..span.first.saturating_add(span.count) {
            if let Some(data) = self.disk.buffer(READS).get(span.at(block)..).and_then(<[u8]>::first_chunk) {
                self.copies.keep(block, data);
            }
        }
        true
    }
}

impl<D: Bulk> Device for Buffered<D> {
    fn read(&mut self, block: u32, data: &mut Block) -> bool {
        // A disk that has given up answers nothing, and neither do the copies
        // of its blocks: what a command left in memory may never have arrived.
        if self.disk.stopped() {
            return false;
        }
        if let Some(copy) = self.copies.find(block) {
            *data = *copy;
            self.next = block.wrapping_add(1);
            return true;
        }
        let (which, span) = if self.writes.has(block) {
            (WRITES, self.writes)
        } else if self.reads.has(block) || self.fetch(block) {
            (READS, self.reads)
        } else {
            return false;
        };
        self.next = block.wrapping_add(1);
        let place = self.disk.buffer(which).get(span.at(block)..).and_then(<[u8]>::first_chunk);
        place.map(|place| *data = *place).is_some()
    }

    fn write(&mut self, block: u32, data: &Block) -> bool {
        if block >= self.blocks {
            return false;
        }
        self.copies.keep(block, data);
        let used = self.writes.count;
        if used == 0 || used as usize >= RUN || block.wrapping_sub(self.writes.first) != used {
            if !self.drain() {
                return false;
            }
            self.writes = Span { first: block, count: 0 };
        }
        if self.reads.has(block) {
            // The copy that was read ahead is outdated from here on.
            self.reads.count = block.wrapping_sub(self.reads.first);
        }
        let place = self.disk.buffer(WRITES).get_mut(self.writes.at(block)..).and_then(<[u8]>::first_chunk_mut);
        self.writes.count = self.writes.count.wrapping_add(1);
        place.map(|place| *place = *data).is_some()
    }

    fn flush(&mut self) -> bool {
        let header = self.writes.count == 1 && matches!(self.writes.first, 0 | 256);
        self.drain() && self.disk.flush(header)
    }
}

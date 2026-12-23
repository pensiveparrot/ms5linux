//! Joins neighboring blocks into long transfers between a volume and its disk.
//! Writes and reads have separate buffers, so copying a file uses both. The
//! host checks compile this file unchanged over a simulated disk.
use crate::volume::{Block, Device, BLOCK};

/// Most blocks in one transfer.
pub const RUN: usize = 32;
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

pub struct Buffered<D> {
    pub disk: D,
    blocks: u32,
    /// What the disk still lacks, and what was read ahead from it.
    writes: Span,
    reads: Span,
    /// Block after the last one read.
    next: u32,
}

impl<D: Bulk> Buffered<D> {
    pub const fn new(disk: D, blocks: u32) -> Self {
        Self { disk, blocks, writes: NONE, reads: NONE, next: u32::MAX }
    }

    /// Hand waiting writes to the disk.
    fn drain(&mut self) -> bool {
        let span = core::mem::replace(&mut self.writes, NONE);
        span.count == 0 || self.disk.save(span)
    }

    /// Read a block, and the ones behind it once reads arrive in order.
    fn fetch(&mut self, block: u32) -> bool {
        let count = if block == self.next { RUN as u32 } else { 1 };
        let span = Span { first: block, count: count.min(self.blocks.saturating_sub(block)) };
        self.reads = NONE;
        if span.count == 0 || (self.writes.meets(span) && !self.drain()) || !self.disk.load(span) {
            return false;
        }
        self.reads = span;
        true
    }
}

impl<D: Bulk> Device for Buffered<D> {
    fn read(&mut self, block: u32, data: &mut Block) -> bool {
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

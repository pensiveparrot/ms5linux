//! MS5FS003: folders and files in a checksummed copy-on-write tree.
//!
//! A block never changes once a saved generation points at it. A change writes
//! new blocks up to a new root folder, flushes them, then replaces the older of
//! two superblocks. Losing power at any point keeps the last finished change,
//! and the generation before it stays intact as well. Every pointer carries
//! the checksum of its target, so one superblock vouches for the whole volume.
//! The map of free blocks is never stored. Mounting rebuilds it from the tree,
//! so it cannot disagree with the files.
//!
//! The host checks compile this file unchanged over a simulated disk.
use crate::{crc, names::Names, page::Page, path::name_ok};

pub const BLOCK: usize = 4096;
pub type Block = [u8; BLOCK];

const MAGIC: &[u8; 8] = b"MS5FS003";
const LEAF: &[u8; 4] = b"DIR3";
/// The two superblocks sit 1 MiB apart.
const SUPERS: [u32; 2] = [0, 256];
/// Pointers in one block, and how many levels of them a file may use.
const FANOUT: usize = BLOCK / 8;
const LEVELS: usize = 3;
/// Pages in one block map. 512 of them cover 64 GiB.
const MAP_PAGES: usize = 512;
const WORDS: usize = BLOCK / 8;
/// Bytes before the name of an entry and before the first entry of a block.
const NODE: usize = 48;
const HEAD: usize = 8;
const CACHED: usize = 48;
/// Large folders whose index is remembered.
const INDEXED: usize = 4;

pub const LEAST: u32 = 1024;
pub const MOST: u32 = (MAP_PAGES * BLOCK * 8) as u32;
pub const NOTE: usize = 1024;
/// Longest path inside the volume in bytes, and the deepest item.
pub const PATH: usize = 512;
pub const DEPTH: usize = 32;
/// Blocks that only deletion and moves may use, so a full volume can recover.
const RESERVE: u32 = 64;

/// A block store that keeps what it accepted once flush succeeds.
pub trait Device {
    fn read(&mut self, block: u32, data: &mut Block) -> bool;
    fn write(&mut self, block: u32, data: &Block) -> bool;
    fn flush(&mut self) -> bool;
    /// No generation needs this block any more.
    fn discard(&mut self, _block: u32) {}
    /// Blocks it can still take. Volumes in memory compete with programs.
    fn room(&self) -> u32 {
        u32::MAX
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Error {
    Name,
    Path,
    Absent,
    Exists,
    NotFolder,
    IsFolder,
    NotEmpty,
    /// The destination lies inside the folder being moved or copied.
    Inside,
    Full,
    TooLarge,
    ReadOnly,
    Damaged,
    Memory,
}
type Result<T> = core::result::Result<T, Error>;

fn get32(data: &[u8], at: usize) -> u32 {
    data.get(at..).and_then(<[u8]>::first_chunk).map_or(0, |b| u32::from_le_bytes(*b))
}
fn get64(data: &[u8], at: usize) -> u64 {
    data.get(at..).and_then(<[u8]>::first_chunk).map_or(0, |b| u64::from_le_bytes(*b))
}
fn get16(data: &[u8], at: usize) -> usize {
    data.get(at..).and_then(<[u8]>::first_chunk).map_or(0, |b| usize::from(u16::from_le_bytes(*b)))
}
fn put32(data: &mut [u8], at: usize, value: u32) {
    copy(data, at, &value.to_le_bytes());
}
fn put64(data: &mut [u8], at: usize, value: u64) {
    copy(data, at, &value.to_le_bytes());
}
fn copy(data: &mut [u8], at: usize, source: &[u8]) {
    let room = data.get_mut(at..).unwrap_or_default();
    for (out, byte) in room.iter_mut().zip(source) {
        *out = *byte;
    }
}
fn page() -> Result<Page> {
    Page::new().ok_or(Error::Memory)
}

/// Block number and checksum. Block zero means nothing is stored there and the
/// contents read as zeros.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Ptr {
    block: u32,
    crc: u32,
}
const HOLE: Ptr = Ptr { block: 0, crc: 0 };

fn pointer(page: &Block, slot: usize) -> Ptr {
    let at = (slot & (FANOUT - 1)) * 8;
    Ptr { block: get32(page, at), crc: get32(page, at | 4) }
}
fn set_pointer(page: &mut Block, slot: usize, ptr: Ptr) {
    let at = (slot & (FANOUT - 1)) * 8;
    put32(page, at, ptr.block);
    put32(page, at | 4, ptr.crc);
}
/// Slot for one block of a tree in the pointer block at this level.
fn slot(index: u32, level: usize) -> usize {
    (index >> (9 * (level & 3))) as usize & (FANOUT - 1)
}
fn span(height: usize) -> u64 {
    1 << (9 * (height & 3))
}

/// A file or folder. Folder entries embed it, so there is no separate table
/// and moving a folder never touches its contents.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Node {
    pub folder: bool,
    height: u8,
    /// Bytes stored. For a folder, the bytes of its entry blocks.
    pub size: u64,
    /// Seconds since 1970 on the computer's clock.
    pub modified: u64,
    root: Ptr,
    /// Bytes of every file inside a folder. For a file, its size.
    pub total: u64,
    /// Files and folders inside a folder at any depth.
    pub count: u32,
    /// Disk blocks used by the item and everything inside.
    pub blocks: u32,
}

impl Node {
    const fn folder(modified: u64) -> Self {
        Self { folder: true, height: 0, size: 0, modified, root: HOLE, total: 0, count: 0, blocks: 0 }
    }

    /// Stands for something that is not stored on the volume.
    #[allow(dead_code)] // only the kernel makes up files
    pub const fn blank(folder: bool) -> Self {
        Self { folder, ..Self::folder(0) }
    }

    fn decode(data: &[u8]) -> Option<Self> {
        let &[kind, height, _, flags, ..] = data.first_chunk::<NODE>()?;
        let node = Self {
            folder: kind == 2,
            height,
            size: get64(data, 8),
            modified: get64(data, 16),
            root: Ptr { block: get32(data, 24), crc: get32(data, 28) },
            total: get64(data, 32),
            count: get32(data, 40),
            blocks: get32(data, 44),
        };
        let levels = usize::from(height);
        (matches!(kind, 1 | 2) && flags == 0 && levels <= LEVELS && node.size <= span(levels) << 12
            && if node.folder { node.size % BLOCK as u64 == 0 } else { node.total == node.size && node.count == 0 })
            .then_some(node)
    }

    /// Leaves the name and note lengths alone.
    fn encode(&self, data: &mut [u8]) {
        copy(data, 0, &[if self.folder { 2 } else { 1 }, self.height]);
        put64(data, 8, self.size);
        put64(data, 16, self.modified);
        put32(data, 24, self.root.block);
        put32(data, 28, self.root.crc);
        put64(data, 32, self.total);
        put32(data, 40, self.count);
        put32(data, 44, self.blocks);
    }

    fn extent(&self) -> u32 {
        self.size.div_ceil(BLOCK as u64) as u32
    }

    /// Changes whenever the contents are saved again.
    pub fn tag(&self) -> u64 {
        u64::from(self.root.block) | u64::from(self.root.crc) << 32
    }

    /// Replace the share of one item in a folder's totals.
    fn tally(&mut self, old: Option<&Node>, new: Option<&Node>) {
        for (node, add) in [(new, true), (old, false)] {
            let Some(node) = node else { continue };
            let sum = |total: u64, part: u64| if add { total.wrapping_add(part) } else { total.wrapping_sub(part) };
            self.total = sum(self.total, node.total);
            self.count = sum(self.count.into(), u64::from(node.count).wrapping_add(1)) as u32;
            self.blocks = sum(self.blocks.into(), node.blocks.into()) as u32;
        }
    }
}

/// One name in a folder, borrowed from its entry block.
#[derive(Clone, Copy)]
pub struct Entry<'a> {
    pub node: Node,
    pub name: &'a [u8],
    /// Free-form attribute text. The trash keeps the original place here.
    pub note: &'a [u8],
}

fn entry_bytes(name: usize, note: usize) -> usize {
    NODE.wrapping_add(name).wrapping_add(note).wrapping_add(7) & !7
}

struct Entries<'a> {
    leaf: &'a Block,
    at: usize,
}
fn entries(leaf: &Block) -> Entries<'_> {
    Entries { leaf, at: HEAD }
}
impl<'a> Iterator for Entries<'a> {
    type Item = (usize, Entry<'a>);
    fn next(&mut self) -> Option<Self::Item> {
        let (at, end) = (self.at, get16(self.leaf, 4));
        let data = self.leaf.get(at..end).filter(|d| !d.is_empty())?;
        let name = usize::from(*data.get(2)?);
        let note = get16(data, 4);
        let (name_text, rest) = data.get(NODE..)?.split_at_checked(name)?;
        let entry = Entry { node: Node::decode(data)?, name: name_text, note: rest.get(..note)? };
        self.at = at.wrapping_add(entry_bytes(name, note));
        (self.at <= end).then_some((at, entry))
    }
}

/// Every byte of an entry block must belong to a well-formed entry.
fn sound(leaf: &Block) -> bool {
    let mut list = entries(leaf);
    let mut count = 0usize;
    for (_, entry) in list.by_ref() {
        if !name_ok(entry.name) {
            return false;
        }
        count = count.wrapping_add(1);
    }
    leaf.starts_with(LEAF) && list.at == get16(leaf, 4) && count == get16(leaf, 6)
}

/// Map pages whose summaries share one page. Each summary has 512 bits.
const SUMMARIES: usize = 64;

/// Which blocks each generation uses, one bit per block.
struct Maps {
    pages: [[Option<Page>; MAP_PAGES]; 3],
    /// One bit per map word with a block that no generation uses, and one bit
    /// per map page with such a word. Finding a free block looks at a few
    /// words, however large and full the volume is.
    words: [Option<Page>; MAP_PAGES / SUMMARIES],
    whole: [u64; MAP_PAGES / 64],
    /// Saves left until a page is the same in all three maps again.
    age: [u8; MAP_PAGES],
    blocks: u32,
    cursor: u32,
    used: u32,
    /// Blocks that only older generations still use.
    held: u32,
    /// The two counts at the last save.
    kept: (u32, u32),
    /// Blocks taken and given back so far.
    moves: u32,
}
/// The generation being built, the last one saved and the one before it.
const NEW: usize = 0;
const LAST: usize = 1;
const OLD: usize = 2;

impl Maps {
    const fn new() -> Self {
        Self {
            pages: [const { [const { None }; MAP_PAGES] }; 3],
            words: [const { None }; MAP_PAGES / SUMMARIES],
            whole: [0; MAP_PAGES / 64],
            age: [0; MAP_PAGES],
            blocks: 0,
            cursor: 0,
            used: 0,
            held: 0,
            kept: (0, 0),
            moves: 0,
        }
    }

    fn prepare(&mut self, blocks: u32) -> Result<()> {
        let pages = (blocks as usize).div_ceil(BLOCK * 8);
        self.blocks = blocks;
        (self.cursor, self.used, self.held) = (0, 0, 0);
        self.age.fill(0);
        for map in &mut self.pages {
            for (index, slot) in (0..MAP_PAGES).zip(map) {
                *slot = None;
                if index < pages {
                    *slot = Some(page()?);
                }
            }
        }
        self.whole.fill(0);
        for (index, slot) in (0..MAP_PAGES / SUMMARIES).zip(&mut self.words) {
            *slot = if index < pages.div_ceil(SUMMARIES) { Some(page()?) } else { None };
        }
        for word in 0..pages.wrapping_mul(WORDS) {
            self.record(word, true);
        }
        // The superblocks and the bits past the end are never free.
        for block in SUPERS {
            self.flip(NEW, block);
        }
        let end = (pages as u32).wrapping_mul(BLOCK as u32 * 8);
        for block in blocks..end {
            self.flip(NEW, block);
        }
        Ok(())
    }

    fn word(&self, map: usize, index: usize) -> u64 {
        let page = self.pages.get(map).and_then(|m| m.get(index / WORDS)).and_then(Option::as_ref);
        page.map_or(0, |p| get64(&p[..], index % WORDS * 8))
    }

    fn has(&self, map: usize, block: u32) -> bool {
        self.word(map, block as usize / 64) >> (block % 64) & 1 != 0
    }

    fn flip(&mut self, map: usize, block: u32) {
        let index = block as usize / 64;
        let word = self.word(map, index) ^ 1 << (block % 64);
        let page = self.pages.get_mut(map).and_then(|m| m.get_mut(index / WORDS)).and_then(Option::as_mut);
        if let Some(page) = page {
            put64(&mut page[..], index % WORDS * 8, word);
        }
        self.record(index, self.gaps(index) != 0);
    }

    /// Blocks of one map word that no generation uses.
    fn gaps(&self, index: usize) -> u64 {
        !(self.word(NEW, index) | self.word(LAST, index) | self.word(OLD, index))
    }

    fn summary(&self, index: usize) -> u64 {
        let page = self.words.get(index / WORDS).and_then(Option::as_ref);
        page.map_or(0, |p| get64(&p[..], index % WORDS * 8))
    }

    /// Note whether a map word has gaps.
    fn record(&mut self, index: usize, gaps: bool) {
        let place = index / 64;
        let bits = with(self.summary(place), index, gaps);
        if let Some(page) = self.words.get_mut(place / WORDS).and_then(Option::as_mut) {
            put64(&mut page[..], place % WORDS * 8, bits);
        }
        let any = bits != 0 || (0..8).any(|i| self.summary(place & !7 | i) != 0);
        if let Some(whole) = self.whole.get_mut(index / WORDS / 64) {
            *whole = with(*whole, index / WORDS, any);
        }
    }

    /// The first map word with gaps, from a position on.
    fn roomy(&self, from: usize) -> Option<usize> {
        let inside = |page: usize, from: usize| {
            let found = next_bit(|i| self.summary(page.wrapping_mul(8).wrapping_add(i)), from, WORDS)?;
            Some(page.wrapping_mul(WORDS).wrapping_add(found))
        };
        inside(from / WORDS, from % WORDS).or_else(|| {
            let later = (from / WORDS).wrapping_add(1);
            inside(next_bit(|i| self.whole.get(i).copied().unwrap_or(0), later, MAP_PAGES)?, 0)
        })
    }

    fn touch(&mut self, block: u32) {
        if let Some(age) = self.age.get_mut(block as usize / (BLOCK * 8)) {
            *age = 2;
        }
    }

    fn open(&self) -> u32 {
        self.blocks.saturating_sub(SUPERS.len() as u32).saturating_sub(self.used).saturating_sub(self.held)
    }

    /// Claim the next free block after the previous one, so files stay in order.
    fn take(&mut self) -> Option<u32> {
        let here = self.cursor as usize / 64;
        let ahead = u64::MAX << (self.cursor % 64);
        let (index, gaps) = if self.cursor < self.blocks && self.gaps(here) & ahead != 0 {
            (here, self.gaps(here) & ahead)
        } else {
            let index = self.roomy(here.wrapping_add(1)).or_else(|| self.roomy(0))?;
            (index, self.gaps(index))
        };
        let block = (index as u32).wrapping_mul(64).wrapping_add(gaps.trailing_zeros());
        debug_assert!(self.nearest(block), "a free block before {block} was skipped");
        self.flip(NEW, block);
        self.touch(block);
        self.used = self.used.wrapping_add(1);
        self.moves = self.moves.wrapping_add(1);
        self.cursor = block.wrapping_add(1);
        Some(block)
    }

    /// Whether no block between the last one taken and this one is free. Only
    /// the host checks ask, because it reads the whole map.
    fn nearest(&self, block: u32) -> bool {
        let taken = |mut range: core::ops::Range<u32>| range.all(|b| self.gaps(b as usize / 64) >> (b % 64) & 1 == 0);
        if block >= self.cursor { taken(self.cursor..block) } else { taken(self.cursor..self.blocks) && taken(0..block) }
    }

    /// Returns true if no saved generation needs the block either.
    fn give(&mut self, block: u32) -> bool {
        if !self.has(NEW, block) {
            return false;
        }
        self.flip(NEW, block);
        self.touch(block);
        self.used = self.used.wrapping_sub(1);
        self.moves = self.moves.wrapping_add(1);
        let kept = self.has(LAST, block) || self.has(OLD, block);
        self.held = self.held.wrapping_add(kept as u32);
        !kept
    }

    /// Copy one page from the first map to the second.
    fn copy_page(&mut self, pair: (usize, usize), index: usize) {
        let [new, last, old] = self.pages.each_mut().map(|map| map.get_mut(index).and_then(Option::as_mut));
        let (source, dest) = match pair {
            (NEW, LAST) => (new, last),
            (LAST, OLD) => (last, old),
            _ => (last, new),
        };
        if let (Some(source), Some(dest)) = (source, dest) {
            **dest = **source;
        }
    }

    /// The generation being built became the last one saved.
    fn settle(&mut self, device: &mut impl Device) {
        self.held = 0;
        for index in 0..MAP_PAGES {
            let Some(age) = self.age.get_mut(index).filter(|age| **age != 0) else { continue };
            *age = age.wrapping_sub(1);
            for word in index * WORDS..index * WORDS + WORDS {
                let (new, last, old) = (self.word(NEW, word), self.word(LAST, word), self.word(OLD, word));
                self.discard(device, word, old & !(new | last));
                self.held = self.held.wrapping_add((last & !new).count_ones());
            }
            self.copy_page((LAST, OLD), index);
            self.copy_page((NEW, LAST), index);
        }
        self.kept = (self.used, self.held);
    }

    /// Forget the generation being built.
    fn undo(&mut self, device: &mut impl Device) {
        for index in 0..MAP_PAGES {
            let Some(age) = self.age.get_mut(index).filter(|age| **age == 2) else { continue };
            *age = 1;
            for word in index * WORDS..index * WORDS + WORDS {
                self.discard(device, word, self.word(NEW, word) & !(self.word(LAST, word) | self.word(OLD, word)));
            }
            self.copy_page((LAST, NEW), index);
        }
        (self.used, self.held) = self.kept;
    }

    /// Start from the tree just read from the disk.
    fn adopt(&mut self) {
        for index in 0..MAP_PAGES {
            self.copy_page((NEW, LAST), index);
        }
        self.held = 0;
        self.kept = (self.used, 0);
    }

    /// These blocks of one map word are about to become free.
    fn discard(&mut self, device: &mut impl Device, word: usize, mut bits: u64) {
        if bits != 0 {
            self.record(word, true);
        }
        while bits != 0 {
            device.discard((word as u32).wrapping_mul(64).wrapping_add(bits.trailing_zeros()));
            bits &= bits.wrapping_sub(1);
        }
    }
}

fn with(word: u64, bit: usize, on: bool) -> u64 {
    let mask = 1 << (bit % 64);
    if on { word | mask } else { word & !mask }
}

/// The first bit that is set, from a position on, in a map of this many bits.
fn next_bit(word: impl Fn(usize) -> u64, from: usize, bits: usize) -> Option<usize> {
    let mut mask = u64::MAX << (from % 64);
    for index in from / 64..bits / 64 {
        let found = word(index) & mask;
        if found != 0 {
            return Some((index * 64).wrapping_add(found.trailing_zeros() as usize));
        }
        mask = u64::MAX;
    }
    None
}

#[derive(Clone, Copy)]
struct Step {
    node: Node,
    /// Entry block and offset of this item in the folder before it.
    leaf: u32,
    at: usize,
}

/// The folders from the root to one item.
#[derive(Clone, Copy)]
struct Trail {
    steps: [Step; DEPTH + 1],
    depth: usize,
}

impl Trail {
    fn end(&mut self) -> &mut Step {
        &mut self.steps[if self.depth > DEPTH { DEPTH } else { self.depth }]
    }
}

/// Collects block pointers of a new file in order. Full pointer blocks are
/// written once and never revised.
struct Builder {
    levels: [Option<(Page, usize)>; LEVELS],
    blocks: u32,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum State {
    /// No volume is mounted.
    Offline,
    Ready,
    /// Mounted from the generation before the newest, which was unreadable.
    Restored,
    /// Part of the tree is unreadable. Nothing can be changed.
    Damaged,
    /// The disk refused a write. Nothing more is written.
    Stopped,
}

#[derive(Clone, Copy, Default)]
pub struct Space {
    pub blocks: u32,
    pub used: u32,
    pub free: u32,
}

pub struct Volume<D> {
    pub device: D,
    pub state: State,
    pub id: [u8; 16],
    /// Stamp for items changed by the next call. The caller keeps it current.
    pub now: u64,
    /// Highest generation seen, even if it could not be used.
    generation: u64,
    /// Superblock that holds the mounted generation.
    slot: usize,
    root: Node,
    saved: Node,
    spare: u32,
    maps: Maps,
    /// Recently used pointer and entry blocks, already verified.
    cache: [Option<(Ptr, Page)>; CACHED],
    victim: usize,
    names: [Names; INDEXED],
    oldest: usize,
    /// Folders of up to this many entry blocks are simply read in order.
    pub few: u32,
    /// Collect changes in one unsaved generation until settle(). Programs of
    /// other systems write often and say when it matters.
    pub lazy: bool,
    /// Such changes got lost, because a later one failed halfway.
    lost: bool,
}

impl<D: Device> Volume<D> {
    pub const fn new(device: D) -> Self {
        Self {
            device,
            state: State::Offline,
            id: [0; 16],
            now: 0,
            generation: 0,
            slot: 0,
            root: Node::folder(0),
            saved: Node::folder(0),
            spare: RESERVE,
            maps: Maps::new(),
            cache: [const { None }; CACHED],
            victim: 0,
            names: [const { Names::NONE }; INDEXED],
            oldest: 0,
            few: 4,
            lazy: false,
            lost: false,
        }
    }

    pub fn writable(&self) -> bool {
        matches!(self.state, State::Ready | State::Restored)
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn space(&self) -> Space {
        let free = self.maps.open().saturating_add(self.maps.held).saturating_sub(RESERVE);
        Space { blocks: self.maps.blocks, used: self.maps.used, free: free.min(self.device.room()) }
    }

    // --- Mounting --------------------------------------------------------

    fn reset(&mut self, blocks: u32) -> Result<()> {
        self.state = State::Offline;
        for entry in &mut self.cache {
            *entry = None;
        }
        for names in &mut self.names {
            *names = Names::NONE;
        }
        self.maps.prepare(blocks)
    }

    fn read_super(&mut self, slot: usize, capacity: u32) -> Option<(u64, Node, [u8; 16])> {
        let mut page = Page::new()?;
        let intact = self.device.read(*SUPERS.get(slot)?, &mut page)
            && page.starts_with(MAGIC)
            && crc::whole(page.get(..BLOCK - 4)?) == get32(&page[..], BLOCK - 4)
            && page.get(40 + NODE..BLOCK - 4)?.iter().all(|&b| b == 0);
        let blocks = get32(&page[..], 16);
        let root = Node::decode(page.get(40..)?).filter(|root| root.folder)?;
        (intact && (LEAST..=capacity).contains(&blocks))
            .then_some((get64(&page[..], 8), root, *page.get(24..)?.first_chunk()?))
    }

    /// Use the newest generation whose tree is complete. If neither is, show
    /// what remains of the newest without allowing changes. A volume grows to
    /// the capacity of its device, because only the superblock records a size.
    pub fn mount(&mut self, capacity: u32) -> Result<()> {
        self.state = State::Offline;
        let capacity = capacity.min(MOST);
        let found = [self.read_super(0, capacity), self.read_super(1, capacity)];
        let age = |slot: usize| found.get(slot).copied().flatten().map_or(0, |s| s.0);
        let newest = (age(1) > age(0)) as usize;
        self.generation = age(0).max(age(1));
        for slot in [newest, newest ^ 1] {
            let Some((_, root, id)) = found.get(slot).copied().flatten() else { continue };
            self.reset(capacity)?;
            (self.root, self.saved, self.slot, self.id) = (root, root, slot, id);
            if self.claim(NEW, &root, 0).is_err() {
                continue;
            }
            self.maps.adopt();
            // A power cut can tear a header, or it was damaged later. Either
            // way the last change may be missing, and the next one repairs it.
            let whole = slot == newest && found.iter().all(Option::is_some);
            self.state = if whole { State::Ready } else { State::Restored };
            if let (Some((_, older, _)), State::Ready) = (found.get(slot ^ 1).copied().flatten(), self.state) {
                // Protect the older generation as far as it is readable.
                let _ = self.claim(OLD, &older, 0);
                self.maps.kept.1 = self.maps.held;
            }
            return Ok(());
        }
        let (_, root, id) = found.get(newest).copied().flatten().ok_or(Error::Absent)?;
        self.reset(capacity)?;
        (self.root, self.saved, self.slot, self.id) = (root, root, newest, id);
        self.state = State::Damaged;
        Ok(())
    }

    /// Mark every block of a tree. In the map of the older generation, blocks
    /// shared with the last one end the search because their contents match.
    fn claim(&mut self, map: usize, node: &Node, depth: usize) -> Result<()> {
        if !self.claim_tree(map, node.root, node.height.into())? || !node.folder {
            return Ok(());
        }
        for index in 0..node.extent() {
            let leaf = self.leaf(node, index)?;
            for (_, entry) in entries(&leaf) {
                if depth >= DEPTH {
                    return Err(Error::Damaged);
                }
                self.claim(map, &entry.node, depth.wrapping_add(1))?;
            }
        }
        Ok(())
    }

    fn claim_tree(&mut self, map: usize, ptr: Ptr, height: usize) -> Result<bool> {
        if ptr.block == 0 {
            return Ok(true);
        }
        if ptr.block >= self.maps.blocks || SUPERS.iter().any(|&s| s == ptr.block) {
            return Err(Error::Damaged);
        }
        if map == OLD && self.maps.has(LAST, ptr.block) {
            return Ok(false);
        }
        if self.maps.has(map, ptr.block) {
            return Err(Error::Damaged);
        }
        self.maps.flip(map, ptr.block);
        if map == NEW {
            self.maps.used = self.maps.used.wrapping_add(1);
        } else {
            self.maps.touch(ptr.block);
            self.maps.held = self.maps.held.wrapping_add(1);
        }
        if height != 0 {
            let page = self.load(ptr)?;
            for slot in 0..FANOUT {
                self.claim_tree(map, pointer(&page, slot), height.wrapping_sub(1))?;
            }
        }
        Ok(true)
    }

    // --- Blocks ----------------------------------------------------------

    fn fetch(&mut self, ptr: Ptr, out: &mut Block) -> Result<()> {
        if ptr.block == 0 {
            out.fill(0);
            return Ok(());
        }
        let intact = ptr.block < self.maps.blocks && self.device.read(ptr.block, out) && crc::whole(out) == ptr.crc;
        if intact { Ok(()) } else { Err(Error::Damaged) }
    }

    /// A verified pointer or entry block, kept for the next use.
    fn view(&mut self, ptr: Ptr) -> Result<&Block> {
        let known = self.cache.iter().position(|c| c.as_ref().is_some_and(|c| c.0 == ptr));
        let index = match known {
            Some(index) => index,
            None => {
                let mut page = page()?;
                self.fetch(ptr, &mut page)?;
                self.remember(ptr, page)
            }
        };
        self.cache.get(index).and_then(Option::as_ref).map(|c| &*c.1).ok_or(Error::Memory)
    }

    fn remember(&mut self, ptr: Ptr, page: Page) -> usize {
        self.victim = if self.victim.wrapping_add(1) < CACHED { self.victim.wrapping_add(1) } else { 0 };
        if let Some(entry) = self.cache.get_mut(self.victim) {
            *entry = Some((ptr, page));
        }
        self.victim
    }

    fn load(&mut self, ptr: Ptr) -> Result<Page> {
        let mut copy = page()?;
        *copy = *self.view(ptr)?;
        Ok(copy)
    }

    fn store(&mut self, data: &Block) -> Result<Ptr> {
        if self.maps.open() <= self.spare || self.device.room() == 0 {
            return Err(Error::Full);
        }
        let block = self.maps.take().ok_or(Error::Full)?;
        if !self.device.write(block, data) {
            self.state = State::Stopped;
            return Err(Error::ReadOnly);
        }
        Ok(Ptr { block, crc: crc::whole(data) })
    }

    /// Store a pointer or entry block that is likely to be read again.
    fn keep(&mut self, data: &Page) -> Result<Ptr> {
        let ptr = self.store(data)?;
        if let Some(mut copy) = Page::new() {
            *copy = **data;
            self.remember(ptr, copy);
        }
        Ok(ptr)
    }

    fn free(&mut self, ptr: Ptr) {
        if ptr.block != 0 && self.maps.give(ptr.block) {
            self.device.discard(ptr.block);
        }
    }

    // --- Trees -----------------------------------------------------------

    fn find(&mut self, node: &Node, index: u32) -> Result<Ptr> {
        let height = usize::from(node.height);
        if u64::from(index) >= span(height) {
            return Ok(HOLE);
        }
        let mut ptr = node.root;
        for level in (0..height).rev() {
            if ptr.block == 0 {
                break;
            }
            ptr = pointer(self.view(ptr)?, slot(index, level));
        }
        Ok(ptr)
    }

    /// Replace one block of a tree and every pointer block above it.
    fn put(&mut self, node: &mut Node, index: u32, data: &Page) -> Result<()> {
        let ptr = self.keep(data)?;
        self.place(node, index, &[ptr])
    }

    /// Let a tree lead to new blocks. They are neighbors below one pointer
    /// block, so each pointer block above them is written once.
    fn place(&mut self, node: &mut Node, index: u32, fresh: &[Ptr]) -> Result<()> {
        let last = u64::from(index).saturating_add(fresh.len() as u64).saturating_sub(1);
        while last >= span(node.height.into()) {
            if usize::from(node.height) >= LEVELS {
                return Err(Error::TooLarge);
            }
            if node.root.block != 0 {
                let mut page = page()?;
                set_pointer(&mut page, 0, node.root);
                node.root = self.keep(&page)?;
                node.blocks = node.blocks.wrapping_add(1);
            }
            node.height = node.height.wrapping_add(1);
        }
        let height = usize::from(node.height);
        let mut path = [const { None }; LEVELS];
        let mut ptr = node.root;
        for level in (0..height).rev() {
            let page = if ptr.block == 0 { page()? } else { self.load(ptr)? };
            let next = pointer(&page, slot(index, level));
            if let Some(step) = path.get_mut(level) {
                *step = Some((page, ptr));
            }
            ptr = next;
        }
        let mut next = *fresh.first().ok_or(Error::Damaged)?;
        let mut replaced = ptr;
        for level in 0..height {
            let Some((mut page, old)) = path.get_mut(level).and_then(Option::take) else { continue };
            if level == 0 {
                for (after, ptr) in (0..fresh.len()).zip(fresh) {
                    let at = slot(index, 0).wrapping_add(after);
                    self.replace(node, pointer(&page, at), *ptr);
                    set_pointer(&mut page, at, *ptr);
                }
            } else {
                self.replace(node, replaced, next);
                set_pointer(&mut page, slot(index, level), next);
            }
            next = self.keep(&page)?;
            replaced = old;
        }
        self.replace(node, replaced, next);
        node.root = next;
        Ok(())
    }

    /// Count and free the block that a new one stands in for.
    fn replace(&mut self, node: &mut Node, old: Ptr, new: Ptr) {
        node.blocks = node.blocks.wrapping_add((new.block != 0) as u32).wrapping_sub((old.block != 0) as u32);
        self.free(old);
    }

    fn push(&mut self, builder: &mut Builder, ptr: Ptr) -> Result<()> {
        let mut ptr = ptr;
        for level in &mut builder.levels {
            if level.is_none() {
                *level = Some((page()?, 0));
            }
            let Some((page, used)) = level else { break };
            set_pointer(page, *used, ptr);
            *used = used.wrapping_add(1);
            if *used < FANOUT {
                return Ok(());
            }
            ptr = self.keep(page)?;
            builder.blocks = builder.blocks.wrapping_add(1);
            *level = None;
        }
        Err(Error::TooLarge)
    }

    /// Root and height of the smallest tree over the pushed pointers.
    fn finish(&mut self, builder: &mut Builder) -> Result<(Ptr, u8)> {
        let mut carry = None;
        for level in 0..LEVELS {
            let higher = builder.levels.iter().skip(level).skip(1).any(Option::is_some);
            let Some(place) = builder.levels.get_mut(level) else { break };
            let taken = place.take();
            let (mut page, mut used) = match (taken, carry) {
                (None, None) => continue,
                (Some(part), _) => part,
                (None, Some(_)) => (page()?, 0),
            };
            if let Some(ptr) = carry {
                set_pointer(&mut page, used, ptr);
                used = used.wrapping_add(1);
            }
            if used == 1 && !higher {
                return Ok((pointer(&page, 0), level as u8));
            }
            carry = Some(self.keep(&page)?);
            builder.blocks = builder.blocks.wrapping_add(1);
        }
        Ok((carry.unwrap_or(HOLE), if carry.is_some() { LEVELS as u8 } else { 0 }))
    }

    fn drop_tree(&mut self, ptr: Ptr, height: usize) {
        if ptr.block == 0 {
            return;
        }
        if height != 0 {
            // An unreadable branch keeps its blocks until the next mount.
            let Ok(page) = self.load(ptr) else { return };
            for slot in 0..FANOUT {
                self.drop_tree(pointer(&page, slot), height.wrapping_sub(1));
            }
        }
        self.free(ptr);
    }

    /// Free an item and everything inside it.
    fn release(&mut self, node: &Node) {
        if node.folder {
            for index in 0..node.extent() {
                let Ok(leaf) = self.leaf(node, index) else { continue };
                for (_, entry) in entries(&leaf) {
                    self.release(&entry.node);
                }
            }
        }
        self.drop_tree(node.root, node.height.into());
    }

    fn build(&mut self, data: &[u8]) -> Result<Node> {
        let mut builder = Builder { levels: [const { None }; LEVELS], blocks: 0 };
        let mut last = page()?;
        for piece in data.chunks(BLOCK) {
            let ptr = if piece.iter().all(|&b| b == 0) {
                HOLE
            } else if let Ok(full) = piece.try_into() {
                self.store(full)?
            } else {
                copy(&mut last[..], 0, piece);
                self.store(&last)?
            };
            builder.blocks = builder.blocks.wrapping_add((ptr != HOLE) as u32);
            self.push(&mut builder, ptr)?;
        }
        let (root, height) = self.finish(&mut builder)?;
        let size = data.len() as u64;
        Ok(Node { folder: false, height, size, modified: self.now, root, total: size, count: 0, blocks: builder.blocks })
    }

    /// Copy an item with everything inside. Dates stay as they are.
    fn duplicate(&mut self, node: &Node) -> Result<Node> {
        let mut builder = Builder { levels: [const { None }; LEVELS], blocks: 0 };
        let mut inside = 0u32;
        for index in 0..node.extent() {
            let ptr = if node.folder {
                let source = self.leaf(node, index)?;
                let mut leaf = page()?;
                *leaf = *source;
                for (at, entry) in entries(&source) {
                    let next = self.duplicate(&entry.node)?;
                    inside = inside.wrapping_add(next.blocks);
                    next.encode(leaf.get_mut(at..).unwrap_or_default());
                }
                self.keep(&leaf)?
            } else {
                match self.find(node, index)? {
                    HOLE => HOLE,
                    ptr => {
                        let mut data = page()?;
                        self.fetch(ptr, &mut data)?;
                        self.store(&data)?
                    }
                }
            };
            builder.blocks = builder.blocks.wrapping_add((ptr != HOLE) as u32);
            self.push(&mut builder, ptr)?;
        }
        let (root, height) = self.finish(&mut builder)?;
        Ok(Node { root, height, blocks: builder.blocks.wrapping_add(inside), ..*node })
    }

    // --- Folders ---------------------------------------------------------

    fn leaf(&mut self, folder: &Node, index: u32) -> Result<Page> {
        let ptr = self.find(folder, index)?;
        let leaf = self.load(ptr)?;
        if sound(&leaf) { Ok(leaf) } else { Err(Error::Damaged) }
    }

    /// The index of a large folder, built if needed. None if there is no memory
    /// for it or a part of the folder is unreadable. Then the folder is read in
    /// order, which still finds what is intact.
    fn index(&mut self, folder: &Node) -> Option<usize> {
        if folder.extent() <= self.few {
            return None;
        }
        if let Some(known) = self.names.iter().position(|names| names.is(folder.tag())) {
            return Some(known);
        }
        let mut names = Names::new(folder.tag())?;
        for block in 0..folder.extent() {
            let leaf = self.leaf(folder, block).ok()?;
            for (_, entry) in entries(&leaf) {
                names.add(crc::whole(entry.name), block).then_some(())?;
            }
            names.set_room(block, BLOCK.wrapping_sub(get16(&leaf[..], 4))).then_some(())?;
        }
        self.oldest = self.oldest.wrapping_add(1) % INDEXED;
        *self.names.get_mut(self.oldest)? = names;
        Some(self.oldest)
    }

    fn lookup(&mut self, folder: &Node, name: &[u8]) -> Result<Option<Step>> {
        let index = self.index(folder);
        let (mut step, hash) = (0, crc::whole(name));
        loop {
            let known = index.and_then(|at| self.names.get(at));
            let block = match known {
                Some(names) => names.next(hash, &mut step),
                None => {
                    step = step.wrapping_add(1);
                    Some(step.wrapping_sub(1) as u32).filter(|&block| block < folder.extent())
                }
            };
            let Some(block) = block else { return Ok(None) };
            let leaf = self.leaf(folder, block)?;
            if let Some((at, entry)) = entries(&leaf).find(|(_, entry)| entry.name == name) {
                return Ok(Some(Step { node: entry.node, leaf: block, at }));
            }
        }
    }

    /// The first entry block with enough room for a new entry.
    fn vacancy(&mut self, folder: &Node, index: Option<usize>, need: usize) -> Result<Option<u32>> {
        if let Some(names) = index.and_then(|at| self.names.get(at)) {
            return Ok(names.first_room(need));
        }
        for block in 0..folder.extent() {
            if get16(&self.leaf(folder, block)?[..], 4).wrapping_add(need) <= BLOCK {
                return Ok(Some(block));
            }
        }
        Ok(None)
    }

    fn walk(&mut self, path: &[u8]) -> Result<Trail> {
        if path.len() > PATH {
            return Err(Error::Path);
        }
        let root = Step { node: self.root, leaf: 0, at: 0 };
        let mut trail = Trail { steps: [root; DEPTH + 1], depth: 0 };
        for name in path.split(|&b| b == b'/').filter(|part| !part.is_empty()) {
            let folder = trail.end().node;
            if !folder.folder {
                return Err(Error::NotFolder);
            }
            let step = self.lookup(&folder, name)?.ok_or(Error::Absent)?;
            if trail.depth >= DEPTH {
                return Err(Error::Path);
            }
            trail.depth = trail.depth.wrapping_add(1);
            *trail.end() = step;
        }
        Ok(trail)
    }

    fn insert(&mut self, folder: &mut Node, name: &[u8], note: &[u8], node: &Node) -> Result<()> {
        if !name_ok(name) || note.len() > NOTE {
            return Err(Error::Name);
        }
        let need = entry_bytes(name.len(), note.len());
        let index = self.index(folder);
        let (block, mut leaf) = match self.vacancy(folder, index, need)? {
            Some(block) => (block, self.leaf(folder, block)?),
            None => {
                let mut leaf = page()?;
                copy(&mut leaf[..], 0, LEAF);
                copy(&mut leaf[..], 4, &(HEAD as u16).to_le_bytes());
                let last = folder.extent();
                folder.size = folder.size.wrapping_add(BLOCK as u64);
                (last, leaf)
            }
        };
        let (used, count) = (get16(&leaf[..], 4), get16(&leaf[..], 6));
        let entry = leaf.get_mut(used..).unwrap_or_default();
        node.encode(entry);
        copy(entry, 2, &[name.len() as u8, 0]);
        copy(entry, 4, &(note.len() as u32).to_le_bytes());
        copy(entry, NODE, name);
        copy(entry, NODE.wrapping_add(name.len()), note);
        copy(&mut leaf[..], 4, &(used.wrapping_add(need) as u16).to_le_bytes());
        copy(&mut leaf[..], 6, &(count.wrapping_add(1) as u16).to_le_bytes());
        self.put(folder, block, &leaf)?;
        if let Some(names) = index.and_then(|at| self.names.get_mut(at)) {
            names.follow(folder.tag());
            let room = BLOCK.wrapping_sub(used).wrapping_sub(need);
            if !(names.add(crc::whole(name), block) && names.set_room(block, room)) {
                *names = Names::NONE;
            }
        }
        folder.tally(None, Some(node));
        folder.modified = self.now;
        Ok(())
    }

    /// Take one entry out of a folder without freeing the item.
    fn detach(&mut self, folder: &mut Node, step: &Step) -> Result<()> {
        folder.tally(Some(&step.node), None);
        folder.modified = self.now;
        if folder.count == 0 {
            // The entry blocks go too. An empty folder uses no space.
            self.drop_tree(folder.root, folder.height.into());
            (folder.root, folder.height, folder.size, folder.blocks) = (HOLE, 0, 0, 0);
            return Ok(());
        }
        let index = self.index(folder);
        let source = self.leaf(folder, step.leaf)?;
        let mut leaf = page()?;
        copy(&mut leaf[..], 0, LEAF);
        let (mut used, mut count, mut hash) = (HEAD, 0u16, 0);
        for (at, entry) in entries(&source) {
            if at == step.at {
                hash = crc::whole(entry.name);
                continue;
            }
            let size = entry_bytes(entry.name.len(), entry.note.len());
            let bytes = source.get(at..).and_then(|rest| rest.get(..size)).unwrap_or_default();
            copy(&mut leaf[..], used, bytes);
            used = used.wrapping_add(size);
            count = count.wrapping_add(1);
        }
        copy(&mut leaf[..], 4, &(used as u16).to_le_bytes());
        copy(&mut leaf[..], 6, &count.to_le_bytes());
        self.put(folder, step.leaf, &leaf)?;
        if let Some(names) = index.and_then(|at| self.names.get_mut(at)) {
            names.follow(folder.tag());
            names.remove(hash, step.leaf);
            names.set_room(step.leaf, BLOCK.wrapping_sub(used));
        }
        Ok(())
    }

    /// Record the last item of a trail in its folder, and so on up to the root.
    fn climb(&mut self, trail: &mut Trail) -> Result<()> {
        while trail.depth != 0 {
            let child = *trail.end();
            trail.depth = trail.depth.wrapping_sub(1);
            let folder = &mut trail.end().node;
            let mut leaf = self.leaf(folder, child.leaf)?;
            let entry = leaf.get_mut(child.at..).unwrap_or_default();
            let old = Node::decode(entry).ok_or(Error::Damaged)?;
            child.node.encode(entry);
            folder.tally(Some(&old), Some(&child.node));
            let before = folder.tag();
            self.put(folder, child.leaf, &leaf)?;
            // The names and their places stay the same.
            if let Some(names) = self.names.iter_mut().find(|names| names.is(before)) {
                names.follow(folder.tag());
            }
        }
        self.root = trail.end().node;
        Ok(())
    }

    // --- Changes ---------------------------------------------------------

    /// Apply a change completely or not at all.
    fn change<T>(&mut self, spare: u32, mut work: impl FnMut(&mut Self) -> Result<T>) -> Result<T> {
        if !self.writable() {
            return Err(Error::ReadOnly);
        }
        // Changes wait for others only while there is plenty of room.
        let margin = (self.maps.blocks / 8).min(16_384);
        let lazy = self.lazy && self.maps.open() > margin && self.device.room() > margin;
        if self.root != self.saved && !lazy {
            self.publish()?;
        }
        self.spare = spare;
        let (waiting, moves) = (self.root != self.saved, self.maps.moves);
        let mut outcome = work(self);
        if matches!(outcome, Err(Error::Full)) && self.maps.kept.1 != 0 && !waiting {
            // Recently freed blocks still belong to the last two generations.
            self.undo();
            self.publish()?;
            self.publish()?;
            outcome = work(self);
        }
        if outcome.is_err() {
            // A change that failed before it wrote anything left no traces.
            if !waiting || self.maps.moves != moves {
                self.lost |= waiting;
                self.undo();
            }
        } else if self.root != self.saved && !lazy {
            self.publish()?;
        }
        outcome
    }

    /// Are there changes that no saved generation has?
    pub fn waiting(&self) -> bool {
        self.root != self.saved
    }

    /// Save the changes that waited. False if any of them got lost.
    pub fn settle(&mut self) -> bool {
        let saved = !self.waiting() || self.publish().is_ok();
        saved && !core::mem::take(&mut self.lost)
    }

    fn undo(&mut self) {
        self.names.iter_mut().for_each(Names::undo);
        self.root = self.saved;
        self.maps.undo(&mut self.device);
    }

    /// Make the tree under construction the newest generation.
    fn publish(&mut self) -> Result<()> {
        let generation = self.generation.wrapping_add(1);
        let mut page = match page() {
            Ok(page) => page,
            Err(error) => {
                self.undo();
                return Err(error);
            }
        };
        copy(&mut page[..], 0, MAGIC);
        put64(&mut page[..], 8, generation);
        put32(&mut page[..], 16, self.maps.blocks);
        copy(&mut page[..], 24, &self.id);
        self.root.encode(page.get_mut(40..).unwrap_or_default());
        let sum = crc::whole(page.get(..BLOCK - 4).unwrap_or_default());
        put32(&mut page[..], BLOCK - 4, sum);
        let target = if self.slot == 0 { SUPERS[1] } else { SUPERS[0] };
        if !(self.device.flush() && self.device.write(target, &page) && self.device.flush()) {
            // Either generation may be on the disk now. Both are complete.
            self.state = State::Stopped;
            self.undo();
            return Err(Error::ReadOnly);
        }
        self.slot ^= 1;
        self.generation = generation;
        self.saved = self.root;
        self.names.iter_mut().for_each(Names::saved);
        self.maps.settle(&mut self.device);
        Ok(())
    }

    pub fn make_folder(&mut self, path: &[u8]) -> Result<()> {
        let (parent, name) = split(path)?;
        self.change(RESERVE, |v| {
            let mut trail = v.walk(parent)?;
            v.vacant(&mut trail, name)?;
            let node = Node::folder(v.now);
            v.insert(&mut trail.end().node, name, b"", &node)?;
            v.climb(&mut trail)
        })
    }

    /// The last item of the trail is a folder without this name.
    fn vacant(&mut self, trail: &mut Trail, name: &[u8]) -> Result<()> {
        let folder = trail.end().node;
        if !folder.folder {
            return Err(Error::NotFolder);
        }
        if trail.depth >= DEPTH {
            return Err(Error::Path);
        }
        match self.lookup(&folder, name)? {
            Some(_) => Err(Error::Exists),
            None => Ok(()),
        }
    }

    /// Save a whole file. The old contents stay until the new ones are safe.
    pub fn write(&mut self, path: &[u8], data: &[u8], create: bool) -> Result<()> {
        let (parent, name) = split(path)?;
        self.change(RESERVE, |v| {
            let mut trail = v.walk(parent)?;
            match v.vacant(&mut trail, name) {
                Err(Error::Exists) if !create => {
                    let mut trail = v.walk(path)?;
                    let old = trail.end().node;
                    if old.folder {
                        return Err(Error::IsFolder);
                    }
                    let new = v.build(data)?;
                    v.release(&old);
                    trail.end().node = new;
                    v.climb(&mut trail)
                }
                Err(error) => Err(error),
                Ok(()) => {
                    let node = v.build(data)?;
                    v.insert(&mut trail.end().node, name, b"", &node)?;
                    v.climb(&mut trail)
                }
            }
        })
    }

    pub fn append(&mut self, path: &[u8], data: &[u8]) -> Result<()> {
        self.patch(path, None, data)
    }

    /// Write into a file at a place, or at its end. A gap reads as zeros.
    pub fn patch(&mut self, path: &[u8], at: Option<u64>, data: &[u8]) -> Result<()> {
        self.change(RESERVE, |v| {
            let mut trail = v.walk(path)?;
            let mut node = trail.end().node;
            if node.folder {
                return Err(Error::IsFolder);
            }
            let (mut at, mut rest) = (at.unwrap_or(node.size), data);
            if at.saturating_add(data.len() as u64) > span(LEVELS) << 12 {
                return Err(Error::TooLarge);
            }
            while !rest.is_empty() {
                // All blocks below one pointer block at a time.
                let first = (at / BLOCK as u64) as u32;
                let (mut fresh, mut used) = ([HOLE; FANOUT], 0usize);
                while let Some(slot) = fresh.get_mut(used).filter(|_| !rest.is_empty()) {
                    let (index, within) = ((at / BLOCK as u64) as u32, at as usize % BLOCK);
                    if index >> 9 != first >> 9 {
                        break;
                    }
                    let (piece, later) = rest.split_at_checked(BLOCK.wrapping_sub(within)).unwrap_or((rest, b""));
                    *slot = if let Ok(whole) = <&Block>::try_from(piece) {
                        if whole.iter().all(|&b| b == 0) { HOLE } else { v.store(whole)? }
                    } else {
                        let mut page = page()?;
                        if u64::from(index) << 12 < node.size {
                            let ptr = v.find(&node, index)?;
                            v.fetch(ptr, &mut page)?;
                        }
                        copy(&mut page[..], within, piece);
                        v.store(&page)?
                    };
                    used = used.wrapping_add(1);
                    at = at.wrapping_add(piece.len() as u64);
                    rest = later;
                }
                v.place(&mut node, first, fresh.get(..used).unwrap_or_default())?;
                node.size = node.size.max(at);
            }
            node.total = node.size;
            node.modified = v.now;
            trail.end().node = node;
            v.climb(&mut trail)
        })
    }

    /// Set the time of the last change.
    pub fn stamp(&mut self, path: &[u8], modified: u64) -> Result<()> {
        self.change(RESERVE, |v| {
            let mut trail = v.walk(path)?;
            trail.end().node.modified = modified;
            v.climb(&mut trail)
        })
    }

    /// Delete for good. A folder with contents needs `whole`.
    pub fn remove(&mut self, path: &[u8], whole: bool) -> Result<()> {
        self.change(0, |v| {
            let mut trail = v.walk(path)?;
            let step = *trail.end();
            if trail.depth == 0 {
                return Err(Error::Name);
            }
            if step.node.count != 0 && !whole {
                return Err(Error::NotEmpty);
            }
            v.release(&step.node);
            trail.depth = trail.depth.wrapping_sub(1);
            v.detach(&mut trail.end().node, &step)?;
            v.climb(&mut trail)
        })
    }

    /// Make room if a file is about to take the place of another file. The
    /// caller reports every other conflict.
    fn clear(&mut self, from: &[u8], to: &[u8]) -> Result<()> {
        let source = self.walk(from)?.end().node;
        let Ok(mut trail) = self.walk(to) else { return Ok(()) };
        let step = *trail.end();
        if step.node.folder || source.folder || from == to {
            return Ok(());
        }
        self.release(&step.node);
        trail.depth = trail.depth.wrapping_sub(1);
        self.detach(&mut trail.end().node, &step)?;
        self.climb(&mut trail)
    }

    /// Move or rename in one step. A note replaces the one on the item.
    pub fn relocate(&mut self, from: &[u8], to: &[u8], note: &[u8], replace: bool) -> Result<()> {
        let (parent, name) = split(to)?;
        self.change(0, |v| {
            if replace {
                v.clear(from, to)?;
            }
            let mut trail = v.walk(from)?;
            let step = *trail.end();
            if trail.depth == 0 {
                return Err(Error::Name);
            }
            if step.node.folder && inside(to, from) {
                return Err(Error::Inside);
            }
            v.fits(&step.node, to)?;
            let mut target = v.walk(parent)?;
            v.vacant(&mut target, name)?;
            trail.depth = trail.depth.wrapping_sub(1);
            v.detach(&mut trail.end().node, &step)?;
            v.climb(&mut trail)?;
            // Entries may have moved, so find the destination again.
            let mut target = v.walk(parent)?;
            v.insert(&mut target.end().node, name, note, &step.node)?;
            v.climb(&mut target)
        })
    }

    pub fn copy(&mut self, from: &[u8], to: &[u8], replace: bool) -> Result<()> {
        let (parent, name) = split(to)?;
        self.change(RESERVE, |v| {
            if replace {
                v.clear(from, to)?;
            }
            let node = v.walk(from)?.end().node;
            if node.folder && inside(to, from) {
                return Err(Error::Inside);
            }
            v.fits(&node, to)?;
            let mut target = v.walk(parent)?;
            v.vacant(&mut target, name)?;
            let new = v.duplicate(&node)?;
            v.insert(&mut target.end().node, name, b"", &new)?;
            v.climb(&mut target)
        })
    }

    /// Everything inside must stay reachable by a path within the limits.
    fn fits(&mut self, node: &Node, to: &[u8]) -> Result<()> {
        let (mut deep, long) = self.reach(node)?;
        for _ in to.split(|&b| b == b'/').filter(|part| !part.is_empty()) {
            deep = deep.wrapping_add(1);
        }
        if deep > DEPTH || to.len().wrapping_add(long) > PATH {
            return Err(Error::Path);
        }
        Ok(())
    }

    fn reach(&mut self, node: &Node) -> Result<(usize, usize)> {
        let mut most = (0usize, 0usize);
        if node.folder {
            for index in 0..node.extent() {
                let leaf = self.leaf(node, index)?;
                for (_, entry) in entries(&leaf) {
                    let (deep, long) = self.reach(&entry.node)?;
                    most.0 = most.0.max(deep.wrapping_add(1));
                    most.1 = most.1.max(long.wrapping_add(entry.name.len()).wrapping_add(1));
                }
            }
        }
        Ok(most)
    }

    // --- Reading ---------------------------------------------------------

    pub fn stat(&mut self, path: &[u8]) -> Result<Node> {
        if self.state == State::Offline {
            return Err(Error::Absent);
        }
        Ok(self.walk(path)?.end().node)
    }

    /// Visit the entries of one folder until the visitor returns false.
    pub fn each(&mut self, folder: &Node, visit: &mut dyn FnMut(&mut Self, Entry) -> Result<bool>) -> Result<()> {
        if !folder.folder {
            return Err(Error::NotFolder);
        }
        for index in 0..folder.extent() {
            let leaf = self.leaf(folder, index)?;
            for (_, entry) in entries(&leaf) {
                if !visit(self, entry)? {
                    return Ok(());
                }
            }
        }
        Ok(())
    }

    /// Copy part of a file. Returns the number of bytes before its end.
    pub fn read(&mut self, file: &Node, offset: u64, out: &mut [u8]) -> Result<usize> {
        if file.folder {
            return Err(Error::IsFolder);
        }
        let length = file.size.saturating_sub(offset).min(out.len() as u64) as usize;
        let mut rest = out.get_mut(..length).unwrap_or_default();
        let mut at = offset;
        while !rest.is_empty() {
            let (index, within) = ((at / BLOCK as u64) as u32, at as usize % BLOCK);
            let ptr = self.find(file, index)?;
            let size = BLOCK.wrapping_sub(within).min(rest.len());
            let Some((part, later)) = core::mem::take(&mut rest).split_at_mut_checked(size) else { break };
            if let Ok(whole) = <&mut Block>::try_from(&mut *part) {
                self.fetch(ptr, whole)?;
            } else {
                let mut data = page()?;
                self.fetch(ptr, &mut data)?;
                copy(part, 0, data.get(within..).unwrap_or_default());
            }
            at = at.wrapping_add(size as u64);
            rest = later;
        }
        Ok(length)
    }

    /// Read every block of an item and compare all sums with the contents.
    pub fn verify(&mut self, node: &Node) -> Result<()> {
        self.verify_at(node, 0)
    }

    fn verify_at(&mut self, node: &Node, depth: usize) -> Result<()> {
        if depth > DEPTH {
            return Err(Error::Damaged);
        }
        let mut sum = Node { size: node.size, ..Node::folder(0) };
        let mut data = page()?;
        for index in 0..node.extent() {
            let ptr = self.find(node, index)?;
            if !node.folder {
                self.fetch(ptr, &mut data)?;
                continue;
            }
            let leaf = self.leaf(node, index)?;
            for (_, entry) in entries(&leaf) {
                self.verify_at(&entry.node, depth.wrapping_add(1))?;
                sum.tally(None, Some(&entry.node));
            }
        }
        let own = self.weigh(node.root, node.height.into())?;
        let total = if node.folder { sum.total } else { node.size };
        let same = (total, sum.count, sum.blocks.wrapping_add(own)) == (node.total, node.count, node.blocks);
        if same { Ok(()) } else { Err(Error::Damaged) }
    }

    fn weigh(&mut self, ptr: Ptr, height: usize) -> Result<u32> {
        if ptr.block == 0 {
            return Ok(0);
        }
        let mut blocks = 1u32;
        if height != 0 {
            let page = self.load(ptr)?;
            for slot in 0..FANOUT {
                blocks = blocks.wrapping_add(self.weigh(pointer(&page, slot), height.wrapping_sub(1))?);
            }
        }
        Ok(blocks)
    }
}

/// Folder and last name of a path to something that is about to exist.
fn split(path: &[u8]) -> Result<(&[u8], &[u8])> {
    if path.len() > PATH {
        return Err(Error::Path);
    }
    let cut = path.iter().rposition(|&b| b == b'/');
    let (parent, name) = match cut.and_then(|at| path.split_at_checked(at)) {
        Some((parent, name)) => (parent, name.get(1..).unwrap_or_default()),
        None => (&b""[..], path),
    };
    if name_ok(name) { Ok((parent, name)) } else { Err(Error::Name) }
}

/// True if a path names the folder itself or something inside it.
pub fn inside(path: &[u8], folder: &[u8]) -> bool {
    path.strip_prefix(folder).is_some_and(|rest| rest.is_empty() || rest.starts_with(b"/") || folder.is_empty())
}

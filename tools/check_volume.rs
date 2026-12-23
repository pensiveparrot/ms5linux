//! Host checks for boot/volume.rs over a simulated disk. The disk forgets or
//! tears writes that were not flushed, so every interruption can be replayed.
#![allow(dead_code)]
#[path = "../boot/buffer.rs"]
mod buffer;
#[path = "../boot/crc.rs"]
mod crc;
#[path = "../boot/names.rs"]
mod names;
#[path = "../desktop/path.rs"]
mod path;
#[path = "../boot/text.rs"]
mod text;
#[path = "../boot/volume.rs"]
mod volume;
mod page {
    use std::cell::Cell;
    use std::ops::{Deref, DerefMut};
    thread_local! { pub static BUDGET: Cell<usize> = const { Cell::new(usize::MAX) }; }
    pub struct Page(Box<[u8; 4096]>);
    impl Page {
        pub fn new() -> Option<Self> {
            let left = BUDGET.get().checked_sub(1)?;
            BUDGET.set(left);
            Some(Self(Box::new([0; 4096])))
        }
    }
    /// Neighboring pages as one buffer.
    pub struct Run(Vec<u8>);
    impl Run {
        pub fn take(bytes: usize) -> Option<Self> {
            let pages = bytes.div_ceil(4096).max(1);
            BUDGET.set(BUDGET.get().checked_sub(pages)?);
            Some(Self(vec![0; pages * 4096]))
        }
        pub fn view(&self) -> &[u8] { &self.0 }
        pub fn bytes(&mut self) -> &mut [u8] { &mut self.0 }
    }
    impl Deref for Page {
        type Target = [u8; 4096];
        fn deref(&self) -> &[u8; 4096] { &self.0 }
    }
    impl DerefMut for Page {
        fn deref_mut(&mut self) -> &mut [u8; 4096] { &mut self.0 }
    }
}
use buffer::{Buffered, Bulk, Span, READS, RUN, WRITES};
use std::collections::{BTreeMap, HashMap};
use volume::{Block, Device, Error, Node, State, Volume};

#[derive(Clone)]
enum Event { Write(u32, Box<Block>), Flush }

#[derive(Clone, Default)]
struct Disk {
    data: HashMap<u32, Box<Block>>,
    log: Vec<Event>,
    recording: bool,
    /// Writes that still succeed before the disk starts to refuse them.
    writes: Option<usize>,
    room: Option<u32>,
    reads: usize,
}
impl Device for Disk {
    fn read(&mut self, block: u32, out: &mut Block) -> bool {
        self.reads += 1;
        *out = self.data.get(&block).map_or([0; 4096], |b| **b);
        true
    }
    fn write(&mut self, block: u32, data: &Block) -> bool {
        if let Some(left) = &mut self.writes {
            if *left == 0 { return false }
            *left -= 1;
        }
        if self.recording { self.log.push(Event::Write(block, Box::new(*data))) }
        self.data.insert(block, Box::new(*data));
        true
    }
    fn flush(&mut self) -> bool {
        if self.writes == Some(0) { return false }
        if self.recording { self.log.push(Event::Flush) }
        true
    }
    fn discard(&mut self, block: u32) {
        // Volumes in memory really lose the contents. A refused write leaves none.
        let known = self.data.remove(&block).is_some();
        assert!(known || self.writes == Some(0), "discarded block {block} twice");
    }
    fn room(&self) -> u32 { self.room.unwrap_or(u32::MAX) }
}

/// The same disk as the SATA driver reaches it, in runs of blocks.
struct Runs { disk: Disk, memory: [Vec<u8>; 2], blocks: u32, commands: usize, stopped: bool }
impl Runs {
    /// Fill a buffer that nobody may read any more.
    fn spoil(&mut self, which: usize) { self.memory[which].fill(0xee) }
    fn command(&mut self, span: Span) {
        assert!((1..=RUN).contains(&(span.count as usize)) && span.first + span.count <= self.blocks);
        self.commands += 1;
    }
}
impl Bulk for Runs {
    fn buffer(&mut self, which: usize) -> &mut [u8] { &mut self.memory[which] }
    fn load(&mut self, span: Span) -> bool {
        self.command(span);
        self.spoil(READS);
        (span.first..).zip(self.memory[READS].chunks_exact_mut(4096)).take(span.count as usize)
            .all(|(block, out)| self.disk.read(block, out.try_into().unwrap()))
    }
    fn save(&mut self, span: Span) -> bool {
        self.command(span);
        let done = (span.first..).zip(self.memory[WRITES].chunks_exact(4096)).take(span.count as usize)
            .all(|(block, data)| self.disk.write(block, data.try_into().unwrap()));
        self.spoil(WRITES);
        done
    }
    fn flush(&mut self, header: bool) -> bool {
        self.commands += 1;
        // Volumes flush twice for every change, and only headers go alone.
        if let (true, Some(Event::Write(block, _))) = (self.disk.recording, self.disk.log.last()) {
            assert_eq!(header, matches!(block, 0 | 256));
        }
        self.disk.flush()
    }
    fn stopped(&self) -> bool { self.stopped }
}

/// Volumes in memory use the disk directly, installed ones through buffers.
trait Host: Device {
    const DISCARDS: bool;
    fn over(disk: Disk, blocks: u32) -> Self;
    fn disk(&mut self) -> &mut Disk;
}
impl Host for Disk {
    const DISCARDS: bool = true;
    fn over(disk: Disk, _: u32) -> Self { disk }
    fn disk(&mut self) -> &mut Disk { self }
}
impl Host for Buffered<Runs> {
    const DISCARDS: bool = false;
    fn over(disk: Disk, blocks: u32) -> Self {
        let mut buffered = Buffered::new(Runs { disk, memory: [vec![0xee; RUN * 4096], vec![0xee; RUN * 4096]], blocks, commands: 0, stopped: false }, blocks);
        buffered.remember(COPIES.get());
        buffered
    }
    fn disk(&mut self) -> &mut Disk { &mut self.disk.disk }
}

// Blocks of which new devices keep copies in memory.
thread_local! { static COPIES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

struct Random(u64);
impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize { (self.next() % n.max(1) as u64) as usize }
    fn bytes(&mut self, n: usize) -> Vec<u8> {
        // Some files hold long runs of zeros.
        let zero = self.below(4) == 0;
        (0..n).map(|i| if zero && i % 9000 > 700 { 0 } else { self.next() as u8 }).collect()
    }
}

/// Path to contents. Folders have none.
type Model = BTreeMap<Vec<u8>, Option<Vec<u8>>>;
type Tree<D = Disk> = Box<Volume<D>>;

fn collect<D: Host>(volume: &mut Volume<D>, folder: &Node, at: &[u8], out: &mut Model) -> Result<(), Error> {
    let mut found = Vec::new();
    volume.each(folder, &mut |_, entry| {
        found.push((entry.name.to_vec(), entry.node));
        Ok(true)
    })?;
    for (name, node) in found {
        let path = if at.is_empty() { name } else { [at, b"/", &name].concat() };
        if node.folder {
            collect(volume, &node, &path, out)?;
            assert!(out.insert(path, None).is_none());
        } else {
            let mut data = vec![1; node.size as usize + 1];
            let size = volume.read(&node, 0, &mut data)?;
            data.truncate(size);
            assert!(out.insert(path, Some(data)).is_none());
        }
    }
    Ok(())
}

fn contents<D: Host>(volume: &mut Volume<D>) -> Result<Model, Error> {
    let mut out = Model::new();
    let root = volume.stat(b"")?;
    collect(volume, &root, b"", &mut out)?;
    volume.verify(&root)?;
    Ok(out)
}

/// An empty volume as the builder writes it: two superblocks and nothing else.
fn fresh<D: Host>(blocks: u32) -> Tree<D> {
    let mut data = HashMap::new();
    for (block, generation) in [(0, 1u64), (256, 2)] {
        let mut page = Box::new([0; 4096]);
        page[..8].copy_from_slice(b"MS5FS003");
        page[8..16].copy_from_slice(&generation.to_le_bytes());
        page[16..20].copy_from_slice(&volume::LEAST.to_le_bytes());
        page[24..40].copy_from_slice(b"sixteen byte id!");
        page[40] = 2; // the root is an empty folder
        let sum = crc::whole(&page[..4092]);
        page[4092..].copy_from_slice(&sum.to_le_bytes());
        data.insert(block, page);
    }
    let mut volume = reopen(data, blocks).unwrap();
    volume.now = 1_000;
    volume
}

fn reopen<D: Host>(data: HashMap<u32, Box<Block>>, blocks: u32) -> Result<Tree<D>, Error> {
    let mut volume = Box::new(Volume::new(D::over(Disk { data, ..Disk::default() }, blocks)));
    volume.mount(blocks)?;
    Ok(volume)
}

/// Parent folders of a path in the model.
fn parent(path: &[u8]) -> &[u8] {
    path.iter().rposition(|&b| b == b'/').map_or(b"", |at| &path[..at])
}
fn is_folder(model: &Model, path: &[u8]) -> bool {
    path.is_empty() || model.get(path) == Some(&None)
}
fn below(model: &Model, path: &[u8]) -> Vec<Vec<u8>> {
    model.keys().filter(|p| volume::inside(p, path)).cloned().collect()
}

/// Apply one random change to both. Returns what the model says must happen.
fn step<D: Host>(random: &mut Random, volume: &mut Volume<D>, model: &mut Model) -> (String, Result<(), Error>, Model) {
    let mut paths: Vec<Vec<u8>> = model.keys().cloned().collect();
    paths.push(Vec::new());
    let pick = |random: &mut Random| paths[random.below(paths.len())].clone();
    let name = |random: &mut Random| match random.below(12) {
        0 => "x".repeat(200).into_bytes(),
        1 => "한글 메모.txt".as_bytes().to_vec(),
        2 => b"bad/../name".to_vec(),
        n => format!("n{}", n * random.below(5)).into_bytes(),
    };
    let join = |folder: Vec<u8>, name: Vec<u8>| if folder.is_empty() { name } else { [&folder[..], b"/", &name].concat() };
    let mut next = model.clone();
    let size = [0, 1, 300, 4096, 4097, 9000, 40_000][random.below(7)];
    let creates = |model: &Model, path: &[u8]| -> Result<(), Error> {
        if path.len() > volume::PATH { return Err(Error::Path) }
        let last = &path[parent(path).len()..];
        let last = last.strip_prefix(b"/").unwrap_or(last);
        if !path::name_ok(last) { return Err(Error::Name) }
        let mut at = Vec::new();
        for part in parent(path).split(|&b| b == b'/').filter(|p| !p.is_empty()) {
            at = join(at, part.to_vec());
            match model.get(&at) {
                None => return Err(Error::Absent),
                Some(Some(_)) => return Err(Error::NotFolder),
                Some(None) => {}
            }
        }
        Ok(())
    };
    match random.below(10) {
        0 | 1 => {
            let path = join(pick(random), name(random));
            let expected = creates(model, &path).and_then(|()| if model.contains_key(&path) { Err(Error::Exists) } else { Ok(()) });
            next.insert(path.clone(), None);
            let result = volume.make_folder(&path);
            assert_eq!(result, expected, "folder {}", String::from_utf8_lossy(&path));
            (format!("folder {}", String::from_utf8_lossy(&path)), result, next)
        }
        2..=4 => {
            let path = if random.below(3) == 0 { pick(random) } else { join(pick(random), name(random)) };
            let data = random.bytes(size);
            let create = random.below(2) == 0;
            let expected = creates(model, &path).and_then(|()| match model.get(&path) {
                Some(_) if create => Err(Error::Exists),
                Some(None) => Err(Error::IsFolder),
                _ => Ok(()),
            });
            next.insert(path.clone(), Some(data.clone()));
            let result = volume.write(&path, &data, create);
            assert_eq!(result, expected, "write {} {create}", String::from_utf8_lossy(&path));
            (format!("write {} {size}", String::from_utf8_lossy(&path)), result, next)
        }
        5 => {
            let path = pick(random);
            let data = random.bytes(size);
            if let Some(Some(old)) = next.get_mut(&path) { old.extend(&data) }
            let result = volume.append(&path, &data);
            assert_eq!(result, if is_folder(model, &path) { Err(Error::IsFolder) } else { Ok(()) });
            (format!("append {} {size}", String::from_utf8_lossy(&path)), result, next)
        }
        6 => {
            let path = pick(random);
            let whole = random.below(3) != 0;
            let inner = below(model, &path);
            let expected = if path.is_empty() { Err(Error::Name) } else if inner.len() > 1 && !whole { Err(Error::NotEmpty) } else { Ok(()) };
            inner.iter().for_each(|p| { next.remove(p); });
            let result = volume.remove(&path, whole);
            assert_eq!(result, expected, "remove {}", String::from_utf8_lossy(&path));
            (format!("remove {}", String::from_utf8_lossy(&path)), result, next)
        }
        kind => {
            let (from, to) = (pick(random), join(pick(random), name(random)));
            let (moving, replace) = (kind != 9, random.below(3) == 0);
            let swap = replace && from != to && [&from, &to].iter().all(|path| matches!(model.get(*path), Some(Some(_))));
            let inner = below(model, &from);
            if replace && model.get(&to).is_some_and(Option::is_none) && !from.is_empty() {
                // A folder is never replaced.
                assert!(volume.relocate(&from, &to, b"", true).is_err());
            }
            let renamed = |path: &Vec<u8>| [&to[..], &path[from.len().min(path.len())..]].concat();
            let far = |path: Vec<u8>| path.len() > volume::PATH || path.split(|&b| b == b'/').count() > volume::DEPTH;
            let expected = match creates(model, &to) {
                _ if swap => Ok(()),
                Err(error @ (Error::Path | Error::Name)) => Err(error),
                _ if from.is_empty() && moving => Err(Error::Name),
                _ if is_folder(model, &from) && volume::inside(&to, &from) => Err(Error::Inside),
                _ if inner.iter().any(|path| far(renamed(path))) => Err(Error::Path),
                Err(error) => Err(error),
                Ok(()) if model.contains_key(&to) => Err(Error::Exists),
                Ok(()) => Ok(()),
            };
            for path in below(model, &from).iter().filter(|p| !p.is_empty()) {
                let value = model[path].clone();
                if moving { next.remove(path); }
                next.insert([&to[..], &path[from.len()..]].concat(), value);
            }
            let result = if moving { volume.relocate(&from, &to, b"", replace) } else { volume.copy(&from, &to, replace) };
            let label = format!("{} {} to {}", if moving { "move" } else { "copy" }, String::from_utf8_lossy(&from), String::from_utf8_lossy(&to));
            assert_eq!(result, expected, "{label}");
            (label, result, next)
        }
    }
}

/// Every write and flush of a change is a possible last moment.
fn interruptions(random: &mut Random, before: &HashMap<u32, Box<Block>>, log: &[Event], old: &Model, new: &Model, blocks: u32) -> usize {
    let mut checked = 0;
    for cut in 0..=log.len() {
        let start = log[..cut].iter().rposition(|e| matches!(e, Event::Flush)).map_or(0, |i| i + 1);
        for style in 0..3 {
            let mut data = before.clone();
            let mut header = false;
            for (i, event) in log[..cut].iter().enumerate() {
                let Event::Write(block, bytes) = event else { continue };
                let lands = i < start || match style { 0 => true, 1 => false, _ => random.below(2) == 0 };
                if lands {
                    data.insert(*block, bytes.clone());
                } else if style == 2 {
                    // Tear the block at a sector boundary.
                    let mut torn = data.get(block).cloned().unwrap_or_else(|| Box::new([0; 4096]));
                    let end = random.below(9) * 512;
                    torn[..end].copy_from_slice(&bytes[..end]);
                    header |= matches!(block, 0 | 256) && (512..4096).contains(&end);
                    data.insert(*block, torn);
                }
            }
            let mut volume: Tree = reopen(data, blocks).expect("mount after interruption");
            // Only a torn header is reported. The change was not saved yet.
            assert_eq!(volume.state, if header { State::Restored } else { State::Ready });
            let now = contents(&mut volume).unwrap();
            assert!(now == *old || now == *new, "interruption left a mixture");
            // Only the superblock write decides, and a finished change stays.
            if cut == log.len() { assert!(now == *new) }
            checked += 1;
        }
        if start == cut && cut != log.len() { continue }
    }
    checked
}

fn histories<D: Host>(seeds: std::ops::Range<u64>, steps: usize, cuts: bool) {
    let (mut done, mut refused, mut checked) = (0, 0, 0);
    for seed in seeds {
        let mut random = Random(0x9e37_79b9_7f4a_7c15 ^ (seed + 1).wrapping_mul(0x2545_f491_4f6c_dd1d));
        let mut volume = fresh::<D>(2048);
        // Half of the runs index even the smallest folders.
        volume.few = (seed % 2 * 4) as u32;
        let mut model = Model::new();
        for _ in 0..steps {
            let before = volume.device.disk().data.clone();
            let generation = volume.generation();
            // Discards would hide what an interrupted disk still holds.
            volume.device.disk().recording = true;
            volume.device.disk().log.clear();
            volume.now += 1;
            let (label, result, next) = step(&mut random, &mut volume, &mut model);
            let log = std::mem::take(&mut volume.device.disk().log);
            if result.is_err() {
                refused += 1;
                assert_eq!(contents(&mut volume).unwrap(), model, "failed {label} changed something");
                continue;
            }
            done += 1;
            let now = contents(&mut volume).unwrap();
            assert!(now == next, "{label} at generation {generation}");
            if !D::DISCARDS {
                // Nothing may wait in a buffer once a change is saved.
                let mut again: Tree = reopen(volume.device.disk().data.clone(), 2048).unwrap();
                assert!(contents(&mut again).unwrap() == next, "{label} did not reach the disk");
            }
            if cuts {
                checked += interruptions(&mut random, &before, &log, &model, &next, 2048);
            }
            model = next;
        }
        // The newest generation also survives a clean remount.
        let mut again: Tree<D> = reopen(volume.device.disk().data.clone(), 2048).unwrap();
        assert_eq!(contents(&mut again).unwrap(), model);
        let used = again.space().used;
        assert_eq!(used, volume.space().used, "map differs after mounting");
        let everything: Vec<_> = model.keys().filter(|p| parent(p).is_empty()).cloned().collect();
        for path in everything { volume.remove(&path, true).unwrap() }
        assert_eq!((volume.space().used, volume.stat(b"").unwrap().blocks), (0, 0), "blocks leaked");
        volume.write(b"a", b"", true).unwrap();
        volume.remove(b"a", false).unwrap();
        volume.make_folder(b"b").unwrap();
        volume.remove(b"b", false).unwrap();
        volume.make_folder(b"c").unwrap();
        // Superblocks, one entry block in each generation and nothing else.
        let kept = volume.device.disk().data.len();
        assert!(kept <= 5 || !D::DISCARDS, "{kept} blocks kept");
    }
    println!("PASS histories changes={done} refused={refused} interruptions={checked}");
}

/// Changes that wait for others. Everybody sees them at once, but the disk only
/// has complete generations: the last one saved, or the one being saved.
fn patience<D: Host>(seeds: std::ops::Range<u64>, steps: usize, cuts: bool) {
    let (mut done, mut saves, mut checked) = (0, 0, 0);
    for seed in seeds {
        let mut random = Random(0x1234_5678_9abc_def1 ^ (seed + 1).wrapping_mul(0x2545_f491_4f6c_dd1d));
        let mut volume = fresh::<D>(2048);
        volume.few = (seed % 2 * 4) as u32;
        let (mut model, mut saved) = (Model::new(), Model::new());
        let mut before = volume.device.disk().data.clone();
        volume.device.disk().recording = cuts;
        for _ in 0..steps {
            let generation = volume.generation();
            volume.now += 1;
            volume.lazy = random.below(6) != 0;
            let was_waiting = volume.waiting();
            let (label, result, next) = step(&mut random, &mut volume, &mut model);
            let failed = result.is_err();
            let now = contents(&mut volume).unwrap();
            assert!(now == if failed { model.clone() } else { next.clone() }, "{label} after {generation}, failed: {failed}");
            if !failed { (done, model) = (done + 1, next) }
            let settle = random.below(5) == 0;
            if settle { assert!(volume.settle()) }
            if volume.waiting() { continue }
            // A change that does not wait saves the others first, on their own.
            let alone = was_waiting && !settle && !volume.lazy && !failed;
            let log = std::mem::take(&mut volume.device.disk().log);
            if cuts && !alone && volume.generation() == generation + 1 {
                checked += interruptions(&mut random, &before, &log, &saved, &model, 2048);
            }
            saves += 1;
            let mut again: Tree = reopen(volume.device.disk().data.clone(), 2048).unwrap();
            assert!(contents(&mut again).unwrap() == model, "{label} did not reach the disk");
            assert_eq!(again.space().used, volume.space().used, "map differs after mounting");
            before = volume.device.disk().data.clone();
            saved = model.clone();
        }
    }
    println!("PASS waiting changes={done} saves={saves} interruptions={checked}");
}

fn sizes<D: Host>() {
    let mut volume = fresh::<D>(60_000);
    let mut random = Random(77);
    for size in [0, 1, 4095, 4096, 4097, 511 * 4096, 512 * 4096, 512 * 4096 + 1, 513 * 4096, 40_000_000] {
        let data: Vec<u8> = (0..size).map(|i| (i as u64 * 2654435761 >> 13) as u8 | 1).collect();
        volume.write(b"file", &data, false).unwrap();
        let node = volume.stat(b"file").unwrap();
        assert_eq!(node.size, size as u64);
        let mut all = vec![0; size];
        assert_eq!(volume.read(&node, 0, &mut all), Ok(size));
        assert!(all == data, "size {size}");
        for _ in 0..50 {
            let (at, length) = (random.below(size + 10), random.below(9000));
            let mut part = vec![0; length];
            let got = volume.read(&node, at as u64, &mut part).unwrap();
            assert_eq!(&part[..got], &data[at.min(size)..(at + length).min(size)]);
        }
        volume.verify(&node).unwrap();
        // Growing in steps gives the same bytes as writing at once.
        volume.write(b"parts", &data[..size / 3], false).unwrap();
        for piece in data[size / 3..].chunks((size / 7).max(1)) { volume.append(b"parts", piece).unwrap() }
        let node = volume.stat(b"parts").unwrap();
        let mut again = vec![0; size];
        assert_eq!(volume.read(&node, 0, &mut again), Ok(size));
        assert!(again == data);
        volume.verify(&node).unwrap();
    }
    let sparse = vec![0u8; 9_000_000];
    volume.write(b"zeros", &sparse, true).unwrap();
    assert_eq!(volume.stat(b"zeros").unwrap().blocks, 6); // pointer blocks only
    let node = volume.stat(b"zeros").unwrap();
    let mut back = vec![9; sparse.len()];
    volume.read(&node, 0, &mut back).unwrap();
    assert!(back == sparse);
    println!("PASS sizes to 40 MB, partial reads, appends and holes");
}

fn full() {
    let mut volume: Tree = fresh(1024);
    let free = volume.space().free;
    let block = vec![7u8; 4096];
    let mut stored = 0;
    let end = loop {
        match volume.write(format!("f{stored}").as_bytes(), &block, true) {
            Ok(()) => stored += 1,
            Err(error) => break error,
        }
    };
    assert_eq!(end, Error::Full);
    assert!(stored as u32 > free * 9 / 10, "only {stored} of {free}");
    assert_eq!(volume.append(b"f0", &vec![1; 400_000]), Err(Error::Full));
    // A full volume can still delete, rename and then use the space again.
    volume.relocate(b"f1", b"renamed", b"", false).unwrap();
    for i in 2..stored { volume.remove(format!("f{i}").as_bytes(), false).unwrap() }
    volume.write(b"big", &vec![3; (free as usize - 60) * 4096], true).unwrap();
    contents(&mut volume).unwrap();
    // One large replacement needs the space of the file it just replaced.
    volume.remove(b"big", false).unwrap();
    volume.write(b"big", &vec![4; (free as usize - 60) * 4096], true).unwrap();
    contents(&mut volume).unwrap();
    // Memory for a volume in RAM can run out before its blocks do.
    let mut volume: Tree = fresh(4096);
    volume.device.room = Some(0);
    assert_eq!(volume.make_folder(b"a"), Err(Error::Full));
    volume.device.room = None;
    volume.make_folder(b"a").unwrap();
    println!("PASS full volume files={stored} free-at-start={free}");
}

fn failures<D: Host>() {
    let mut random = Random(5);
    let mut volume = fresh::<D>(4096);
    volume.make_folder(b"docs").unwrap();
    volume.write(b"docs/a", &random.bytes(30_000), true).unwrap();
    let model = contents(&mut volume).unwrap();
    let saved = volume.device.disk().data.clone();
    let data = random.bytes(50_000);
    // A refused write stops all changes and keeps the last generation.
    let mut stopped = 0;
    for limit in 0.. {
        let mut volume: Tree<D> = reopen(saved.clone(), 4096).unwrap();
        volume.device.disk().writes = Some(limit);
        if volume.write(b"docs/b", &data, true).is_ok() { break }
        stopped += 1;
        assert_eq!(volume.state, State::Stopped);
        assert_eq!(volume.make_folder(b"x"), Err(Error::ReadOnly));
        assert_eq!(contents(&mut volume).unwrap(), model);
        volume.device.disk().writes = None;
        let mut again: Tree<D> = reopen(volume.device.disk().data.clone(), 4096).unwrap();
        let now = contents(&mut again).unwrap();
        assert!(now == model || now.contains_key(&b"docs/b"[..]));
        again.make_folder(b"x").unwrap();
    }
    // So does running out of memory, and later changes work.
    let mut starved = 0;
    for budget in 0.. {
        let mut volume: Tree<D> = reopen(saved.clone(), 4096).unwrap();
        volume.few = 0;
        page::BUDGET.set(budget);
        let result = volume.relocate(b"docs", b"moved", b"", false);
        page::BUDGET.set(usize::MAX);
        if result.is_ok() { break }
        starved += 1;
        assert_eq!(result, Err(Error::Memory));
        assert_eq!(contents(&mut volume).unwrap(), model);
        volume.write(b"docs/b", &data, true).unwrap();
        contents(&mut volume).unwrap();
    }
    assert!(stopped > 10 && starved > 5);
    println!("PASS refused writes={stopped} memory shortages={starved}");
}

/// Damage never turns into wrong contents.
fn damage() {
    let mut random = Random(11);
    let (mut restored, mut limited, mut reads, mut intact) = (0, 0, 0, 0);
    for seed in 0..40u64 {
        let mut volume: Tree = fresh(1024);
        let mut steps = Random(seed * 77 + 9);
        let mut model = Model::new();
        for _ in 0..25 {
            let (_, result, next) = step(&mut steps, &mut volume, &mut model);
            if result.is_ok() { model = next }
        }
        // Keep the state before one last change to compare against.
        let earlier = model.clone();
        volume.write(b"last", b"change", false).unwrap();
        let latest = contents(&mut volume).unwrap();
        for _ in 0..40 {
            let mut data = volume.device.data.clone();
            let mut keys: Vec<u32> = data.keys().copied().collect();
            keys.sort();
            let hit = keys[random.below(keys.len())];
            let at = random.below(4096);
            data.get_mut(&hit).unwrap()[at] ^= 1 << random.below(8);
            let mut again: Tree = reopen(data, 1024).expect("one superblock always remains");
            match contents(&mut again) {
                Ok(now) => {
                    let fallback = again.state == State::Restored;
                    assert!(fallback || (hit != 0 && hit != 256), "damaged header {hit} went unnoticed");
                    assert!(now == latest || (fallback && now == earlier));
                    restored += (now != latest) as usize;
                    intact += (now == latest) as usize;
                    if again.writable() { again.make_folder(b"works").unwrap() }
                }
                Err(error) => {
                    assert_eq!(error, Error::Damaged);
                    if again.state == State::Damaged {
                        limited += 1;
                        assert_eq!(again.make_folder(b"x"), Err(Error::ReadOnly));
                    } else {
                        reads += 1; // file contents are checked when read
                    }
                }
            }
        }
    }
    // A damaged root folder falls back to the generation before it.
    let mut volume: Tree = fresh(1024);
    volume.write(b"a", b"one", true).unwrap();
    volume.write(b"b", b"two", true).unwrap();
    let mut data = volume.device.data.clone();
    let newest = if volume.generation() % 2 == 1 { 0 } else { 256 };
    let root = u32::from_le_bytes(data[&newest][64..68].try_into().unwrap());
    data.get_mut(&root).unwrap()[100] ^= 1;
    let mut again: Tree = reopen(data, 1024).unwrap();
    assert_eq!(again.state, State::Restored);
    assert_eq!(contents(&mut again).unwrap().len(), 1);
    again.write(b"c", b"three", true).unwrap();
    let mut third: Tree = reopen(again.device.data.clone(), 1024).unwrap();
    assert_eq!((third.state, contents(&mut third).unwrap().len()), (State::Ready, 2));
    assert!(third.generation() > volume.generation());
    println!("PASS damage intact={intact} restored={restored} read-only={limited} detected-on-read={reads}");
}

fn limits() {
    let mut volume: Tree = fresh(4096);
    let mut path = Vec::new();
    for depth in 0..volume::DEPTH {
        path = if depth == 0 { b"d".to_vec() } else { [&path[..], b"/d"].concat() };
        volume.make_folder(&path).unwrap();
    }
    assert_eq!(volume.make_folder(&[&path[..], b"/d"].concat()), Err(Error::Path));
    assert_eq!(volume.write(&[&path[..], b"/f"].concat(), b"x", true), Err(Error::Path));
    volume.make_folder(b"top").unwrap();
    assert_eq!(volume.relocate(b"d", b"top/d", b"", false), Err(Error::Path));
    assert_eq!(volume.copy(b"d", b"top/d", false), Err(Error::Path));
    assert_eq!(volume.relocate(b"d", b"d/d/x", b"", false), Err(Error::Inside));
    let long = vec![b'n'; 255];
    volume.write(&long, b"", true).unwrap();
    assert_eq!(volume.write(&[b'n'; 256], b"", true), Err(Error::Name));
    volume.make_folder(b"p").unwrap();
    volume.make_folder(&[b"p/", &long[..]].concat()).unwrap();
    assert_eq!(volume.write(&[b"p/", &long[..], b"/", &long[..]].concat(), b"", true), Err(Error::Path));
    for bad in [&b""[..], b".", b"..", b" a", b"a ", b"a\nb", b"a\x7f", b"\xff", "a\u{2028}b".as_bytes()] {
        assert_eq!(volume.make_folder(bad), Err(Error::Name), "{bad:?}");
    }
    // Notes travel with an item and vanish on the next move.
    volume.write(b"n", b"text", true).unwrap();
    volume.relocate(b"n", b"m", b"/old/place", false).unwrap();
    let root = volume.stat(b"").unwrap();
    let mut note = Vec::new();
    volume.each(&root, &mut |_, e| { if e.name == b"m" { note = e.note.to_vec() } Ok(true) }).unwrap();
    assert_eq!(note, b"/old/place");
    // A folder with many names spans several entry blocks.
    volume.make_folder(b"many").unwrap();
    for i in 0..3000 { volume.write(format!("many/file number {i}").as_bytes(), b"", true).unwrap() }
    assert_eq!(volume.stat(b"many").unwrap().count, 3000);
    for i in (0..3000).step_by(2) { volume.remove(format!("many/file number {i}").as_bytes(), false).unwrap() }
    let size = volume.stat(b"many").unwrap().size;
    for i in 0..1000 { volume.write(format!("many/new {i}").as_bytes(), b"", true).unwrap() }
    let node = volume.stat(b"many").unwrap();
    assert_eq!((node.count, node.size), (2500, size), "freed places are used first");
    let root = volume.stat(b"").unwrap();
    volume.verify(&root).unwrap();
    println!("PASS limits, names, notes and a folder with 3000 files");
}

/// Alternating streams of reads and writes, compared with plain memory.
fn streams() {
    const BLOCKS: u32 = 150;
    let mut random = Random(21);
    let mut device = Buffered::<Runs>::over(Disk::default(), BLOCKS);
    let mut model = vec![0u32; BLOCKS as usize];
    for round in 1..60_000u32 {
        let mut place = random.below(BLOCKS as usize) as u32;
        let mut streams = [0; 2].map(|_| {
            place += random.below(4) as u32;
            (place, [1, 2, 5, 50][random.below(4)])
        });
        while streams.iter().any(|s| s.1 != 0) {
            let which = random.below(2);
            let (block, left) = &mut streams[which];
            if *left == 0 { continue }
            let known = model.get_mut(*block as usize);
            let mut data = [0; 4096];
            if which == 0 {
                assert_eq!(device.read(*block, &mut data), known.is_some());
                let value = u32::from_le_bytes(data[4092..].try_into().unwrap());
                assert!(known.is_none_or(|known| *known == value), "block {block} is outdated in round {round}");
            } else {
                data[4092..].copy_from_slice(&round.to_le_bytes());
                assert_eq!(device.write(*block, &data), known.is_some());
                known.map(|known| *known = round);
            }
            (*block, *left) = (*block + 1, *left - 1);
        }
        if random.below(5) == 0 {
            assert!(device.flush());
            let disk = &device.disk.disk.data;
            for (block, value) in (0..).zip(&model).filter(|(_, v)| **v != 0) { assert_eq!(disk[&block][4092..], value.to_le_bytes()) }
        }
    }
    println!("PASS streams commands={}", device.disk.commands);
    // A disk that has given up answers nothing, and neither do the copies of
    // its blocks in memory.
    let mut device = Buffered::<Runs>::over(Disk::default(), BLOCKS);
    let mut data = [7; 4096];
    assert!(device.write(3, &data) && device.flush() && device.read(3, &mut data) && device.read(90, &mut data));
    device.disk.stopped = true;
    assert!(!device.read(3, &mut data) && !device.read(90, &mut data));
    println!("PASS a stopped disk answers nothing");
}

/// Large files must travel in long runs, also while reads and writes alternate.
fn runs() {
    let mut volume: Tree<Buffered<Runs>> = fresh(4096);
    let mut random = Random(3);
    let data: Vec<u8> = (0..1024 * 4096).map(|_| random.next() as u8).collect();
    let least = 1024 / RUN;
    let count = |volume: &mut Tree<Buffered<Runs>>, name: &str, expected: usize, action: &dyn Fn(&mut Tree<Buffered<Runs>>)| {
        volume.device.disk.commands = 0;
        action(volume);
        let commands = volume.device.disk.commands;
        assert!((expected..expected + 14).contains(&commands), "{name} took {commands} commands");
        commands
    };
    let write = count(&mut volume, "write", least, &|v| v.write(b"large", &data, true).unwrap());
    let copy = count(&mut volume, "copy", 2 * least, &|v| v.copy(b"large", b"second", false).unwrap());
    let check = count(&mut volume, "check", 2 * least, &|v| { let root = v.stat(b"").unwrap(); v.verify(&root).unwrap() });
    assert!(contents(&mut volume).unwrap()[&b"second"[..]].as_ref() == Some(&data));
    println!("PASS runs for 4 MB write={write} copy={copy} check-both={check}");
}

fn speed() {
    let mut volume: Tree = fresh(200_000);
    let data = vec![5u8; 100_000_000];
    let clock = std::time::Instant::now();
    volume.write(b"big", &data, true).unwrap();
    let wrote = clock.elapsed();
    let clock = std::time::Instant::now();
    let mut back = vec![0; data.len()];
    let node = volume.stat(b"big").unwrap();
    volume.read(&node, 0, &mut back).unwrap();
    println!("INFO 100 MB write {wrote:?} read {:?}", clock.elapsed());
    let clock = std::time::Instant::now();
    volume.mount(200_000).unwrap();
    println!("INFO mount {:?} state {:?}", clock.elapsed(), volume.state);
}

/// Device reads and time per operation in a folder of growing size.
fn growth(most: u64) {
    let clock = std::time::Instant::now;
    let mut volume: Tree = fresh(400_000);
    volume.make_folder(b"many").unwrap();
    let name = |i: u64| format!("many/file number {i}").into_bytes();
    let mut random = Random(77);
    let mut made = 0;
    for size in [1_000u64, 4_000, 16_000, 64_000].into_iter().filter(|&n| n <= most) {
        let start = clock();
        while made < size - 100 { volume.write(&name(made), b"", true).unwrap(); made += 1 }
        let filled = start.elapsed();
        let mut report = String::new();
        for what in ["create", "look up", "miss", "replace", "rename", "delete"] {
            volume.device.reads = 0;
            let start = clock();
            for i in 0..100 {
                let any = random.next() % made;
                match what {
                    "create" => { volume.write(&name(made), b"", true).unwrap(); made += 1 }
                    "look up" => { volume.stat(&name(any)).unwrap(); }
                    "miss" => { volume.stat(&name(any + 1_000_000)).unwrap_err(); }
                    "replace" => volume.write(&name(any), b"new", false).unwrap(),
                    "rename" => {
                        volume.relocate(&name(any), &name(2_000_000 + i), b"", false).unwrap();
                        volume.relocate(&name(2_000_000 + i), &name(any), b"", false).unwrap();
                    }
                    _ => { volume.remove(&name(any), false).unwrap(); volume.write(&name(any), b"", true).unwrap() }
                }
            }
            report += &format!("  {what} {:.1} us {:.1} reads", start.elapsed().as_secs_f64() * 1e4, volume.device.reads as f64 / 100.0);
        }
        println!("{size} files, filled in {filled:?}:{report}");
    }
}

/// The index of a folder against plain lists, with many equal hashes.
fn names() {
    let mut random = Random(5);
    for round in 0..40u32 {
        let mut index = names::Names::new(1).unwrap();
        let (mut known, mut rooms): (Vec<(u32, u32)>, Vec<usize>) = (Vec::new(), Vec::new());
        let kinds = [3, 700, 1 << 20, 1 << 32][random.below(4)];
        for _ in 0..[300, 3000, 9000][random.below(3)] {
            if random.below(3) != 0 || known.is_empty() {
                let entry = ((random.next() % kinds) as u32, random.below(4000) as u32);
                assert!(index.add(entry.0, entry.1));
                known.push(entry);
            } else {
                let (hash, block) = known.swap_remove(random.below(known.len()));
                index.remove(hash, block);
            }
            if random.below(20) == 0 {
                let block = random.below(rooms.len() + 2).min(rooms.len());
                let free = random.below(4089);
                if block == rooms.len() { rooms.push(free) } else { rooms[block] = free }
                assert!(index.set_room(block as u32, free));
                let need = random.below(4089) + 1;
                assert_eq!(index.first_room(need), rooms.iter().position(|&r| r >= need).map(|b| b as u32));
            }
            if kinds > 3 || random.below(50) == 0 {
                let hash = if random.below(2) == 0 && !known.is_empty() { known[random.below(known.len())].0 } else { (random.next() % kinds) as u32 };
                let (mut step, mut found) = (0, Vec::new());
                while let Some(block) = index.next(hash, &mut step) { found.push(block) }
                let mut expected: Vec<u32> = known.iter().filter(|k| k.0 == hash).map(|k| k.1).collect();
                found.sort();
                expected.sort();
                assert_eq!(found, expected, "round {round}");
            }
        }
    }
    println!("PASS names");
}

fn main() {
    let mode = std::env::args().nth(1).unwrap_or_default();
    let number = |n: usize, default: u64| std::env::args().nth(n).map_or(default, |v| v.parse().unwrap());
    match mode.as_str() {
        "histories" => histories::<Disk>(number(2, 0)..number(3, 8), 120, false),
        "buffered" => histories::<Buffered<Runs>>(number(2, 0)..number(3, 8), 120, false),
        "cached" => { COPIES.set(number(4, 100) as usize); histories::<Buffered<Runs>>(number(2, 0)..number(3, 8), 120, false) }
        "waiting" => patience::<Disk>(number(2, 0)..number(3, 8), 200, false),
        "waiting-cuts" => { COPIES.set(37); patience::<Buffered<Runs>>(number(2, 0)..number(3, 4), 60, true) }
        "cuts" => histories::<Buffered<Runs>>(number(2, 100)..number(3, 104), 40, true),
        "speed" => speed(),
        "growth" => growth(number(2, 16_000)),
        // Write a sample image for the independent reader.
        "image" => {
            let mut random = Random(number(3, 1) * 1234567 + 1);
            let mut volume: Tree = fresh(2048);
            let mut model = Model::new();
            for _ in 0..60 {
                let (_, result, next) = step(&mut random, &mut volume, &mut model);
                if result.is_ok() { model = next }
            }
            let mut image = vec![0u8; 2048 * 4096];
            for (block, data) in &volume.device.data { image[*block as usize * 4096..][..4096].copy_from_slice(&data[..]) }
            std::fs::write(std::env::args().nth(2).unwrap(), image).unwrap();
            for (path, data) in &model {
                let sum = data.as_ref().map_or("folder".into(), |d| format!("{} {:08x}", d.len(), crc::whole(d)));
                println!("{sum} {}", String::from_utf8_lossy(path));
            }
        }
        // Read an image made by the independent writer.
        "open" => {
            let image = std::fs::read(std::env::args().nth(2).unwrap()).unwrap();
            let blocks = (image.len() / 4096) as u32;
            let data = image.chunks_exact(4096).enumerate().map(|(i, b)| (i as u32, Box::new(b.try_into().unwrap()))).collect();
            let mut volume: Tree = reopen(data, blocks).unwrap();
            println!("state {:?} used {}", volume.state, volume.space().used);
            for (path, data) in contents(&mut volume).unwrap() {
                let sum = data.as_ref().map_or("folder".into(), |d| format!("{} {:08x}", d.len(), crc::whole(d)));
                println!("{sum} {}", String::from_utf8_lossy(&path));
            }
            volume.make_folder(b"added by the kernel code").unwrap();
        }
        "driver" => {
            streams();
            runs();
            sizes::<Buffered<Runs>>();
            failures::<Buffered<Runs>>();
            for copies in [1, 700] {
                COPIES.set(copies);
                sizes::<Buffered<Runs>>();
                failures::<Buffered<Runs>>();
            }
        }
        _ => { names(); sizes::<Disk>(); full(); failures::<Disk>(); damage(); limits(); }
    }
}

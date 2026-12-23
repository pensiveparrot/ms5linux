//! One file tree over both volumes. Settings and machine plans sit at the top,
//! their last saved state is readable under /.previous and personal files live
//! under /home. The shell, the desktop and the host checks share these rules.
use crate::{
    abi::{self, Item, Request},
    page::Page,
    path::Path,
    search::Search,
    volume::{inside, Device, Entry, Error, Node, State, Volume, BLOCK, DEPTH},
};

pub const HOME: &[u8] = b"/home";
const EARLIER: &[u8] = b"/.previous";
/// Inside the home volume. Names starting with a dot stay out of listings.
pub const TRASH: &[u8] = b".trash";
/// Line break inside a settings file, which holds a single line.
const BREAK: &[u8] = "\u{2028}".as_bytes();

/// Settings files. They hold up to 240 bytes and cannot be nested.
pub trait System {
    /// Visit every name and text, from the current or the last saved state.
    fn each(&self, older: bool, visit: &mut dyn FnMut(&[u8], &[u8]));
    /// Save, delete or rename as in abi::SAVE, DELETE and RENAME.
    fn change(&mut self, op: usize, arg: usize, record: &[u8; 256]) -> usize;
}

pub struct Tree<'a, D> {
    pub system: &'a mut dyn System,
    pub home: &'a mut Volume<D>,
}

enum Place<'a> {
    Top,
    Earlier,
    /// Name of a settings file, and whether it comes from the last saved state.
    Setting(&'a [u8], bool),
    /// Path inside the home volume.
    Home(&'a [u8]),
}

fn place(path: &Path) -> Place<'_> {
    if path.is_top() {
        Place::Top
    } else if let Some(rest) = path.below(HOME) {
        Place::Home(rest)
    } else {
        match path.below(EARLIER) {
            Some(b"") => Place::Earlier,
            Some(name) => Place::Setting(name, true),
            None => Place::Setting(path.as_bytes().get(1..).unwrap_or_default(), false),
        }
    }
}

type Outcome<T> = Result<T, usize>;

fn code(error: Error) -> usize {
    match error {
        Error::Name => abi::BAD_NAME,
        Error::Path => abi::LONG_PATH,
        Error::Absent => abi::ABSENT,
        Error::Exists => abi::EXISTS,
        Error::NotFolder => abi::NOT_FOLDER,
        Error::IsFolder => abi::IS_FOLDER,
        Error::NotEmpty => abi::NOT_EMPTY,
        Error::Inside => abi::INSIDE,
        Error::Full => abi::FULL,
        Error::TooLarge => abi::TOO_LARGE,
        Error::ReadOnly => abi::READ_ONLY,
        Error::Damaged => abi::DAMAGED,
        Error::Memory => abi::NO_MEMORY,
    }
}

fn checked(result: usize) -> Outcome<()> {
    if result == abi::OK { Ok(()) } else { Err(result) }
}

fn item(node: &Node) -> Item {
    Item {
        size: node.total,
        modified: node.modified,
        tag: node.tag(),
        count: node.count,
        kind: if node.folder { abi::DIRECTORY } else { abi::FILE },
    }
}

fn setting(text: &[u8]) -> Item {
    let size = text.len().wrapping_sub(tally(text.windows(3).filter(|w| *w == BREAK)).wrapping_mul(2));
    // Any change to the text changes the tag. The high bit keeps it nonzero.
    Item { size: size as u64, modified: 0, tag: u64::from(crate::crc::whole(text)) | 1 << 32, count: 0, kind: abi::SETTING }
}

/// Settings text with ordinary line breaks. Returns the bytes written.
fn unfold(text: &[u8], out: &mut [u8]) -> usize {
    let mut used = 0usize;
    let mut rest = text;
    while let Some((&byte, later)) = rest.split_first() {
        let (value, after) = match rest.strip_prefix(BREAK) {
            Some(after) => (b'\n', after),
            None => (byte, later),
        };
        let Some(slot) = out.get_mut(used) else { break };
        *slot = value;
        used = used.wrapping_add(1);
        rest = after;
    }
    used
}

/// Settings record for a save: the padded name and one line of text.
fn fold(name: &[u8], data: &[u8]) -> Outcome<([u8; 256], usize)> {
    let mut record = [0; 256];
    let (key, body) = record.split_at_mut(abi::NAME_BYTES);
    if name.len() > key.len() || name.is_empty() {
        return Err(abi::BAD_NAME);
    }
    fill(key, name);
    let mut slots = body.iter_mut();
    let (mut used, mut rest) = (0usize, data);
    while let Some((&byte, later)) = rest.split_first() {
        rest = later;
        if byte == b'\r' && later.first() == Some(&b'\n') {
            continue;
        }
        let piece = if byte == b'\n' { BREAK } else { core::slice::from_ref(&byte) };
        for &value in piece {
            *slots.next().ok_or(abi::TOO_LARGE)? = value;
            used = used.wrapping_add(1);
        }
    }
    Ok((record, used))
}

/// The break that ends the last line of a text file means nothing in a
/// settings file and would become part of its value.
pub fn ended<'a>(path: &Path, data: &'a [u8]) -> &'a [u8] {
    match data.strip_suffix(b"\n") {
        Some(line) if !path.in_home() => line.strip_suffix(b"\r").unwrap_or(line),
        _ => data,
    }
}

fn fill(out: &mut [u8], text: &[u8]) {
    for (slot, byte) in out.iter_mut().zip(text) {
        *slot = *byte;
    }
}

/// Case matters only outside ASCII.
pub fn holds(text: &[u8], query: &[u8]) -> bool {
    query.is_empty() || Search::new(query, false).is_some_and(|mut search| search.within(text))
}

/// Length of an iterator. The standard count checks for overflow and would
/// pull in the panic machinery.
pub fn tally(items: impl Iterator) -> usize {
    let mut count = 0usize;
    for _ in items {
        count = count.wrapping_add(1);
    }
    count
}

pub fn decimal(mut value: u64, digits: &mut [u8; 20]) -> &[u8] {
    let mut start = digits.len();
    for slot in digits.iter_mut().rev() {
        *slot = b'0' + (value % 10) as u8;
        value /= 10;
        start = start.wrapping_sub(1);
        if value == 0 {
            break;
        }
    }
    digits.get(start..).unwrap_or_default()
}

/// Packs listing records until the buffer is full.
struct Listing<'a> {
    room: &'a mut [u8],
    used: u64,
    count: u32,
    more: bool,
}

impl Listing<'_> {
    fn add(&mut self, item: &Item, name: &[u8], note: &[u8]) -> bool {
        let Some(size) = item.pack(name, note, self.room) else {
            self.more = true;
            return false;
        };
        self.room = core::mem::take(&mut self.room).get_mut(size..).unwrap_or_default();
        self.used = self.used.wrapping_add(size as u64);
        self.count = self.count.wrapping_add(1);
        true
    }
}

impl<D: Device> Tree<'_, D> {
    /// Run one operation. The buffer holds the contents to write, or receives
    /// contents and listings.
    pub fn serve(&mut self, op: usize, request: &mut Request, buffer: &mut [u8]) -> usize {
        match self.run(op, request, buffer) {
            Ok(()) => abi::OK,
            Err(result) => result,
        }
    }

    fn run(&mut self, op: usize, request: &mut Request, buffer: &mut [u8]) -> Outcome<()> {
        let (path, other) = (request.path, request.other);
        match op & 255 {
            abi::LIST => {
                let mut list = Listing { room: buffer, used: 0, count: 0, more: false };
                self.list(&path, &mut |item, name, note| list.add(item, name, note))?;
                (request.size, request.count, request.flags) = (list.used, list.count, list.more as u32);
            }
            abi::STAT => describe(request, &self.stat(&path)?),
            abi::READ => {
                describe(request, &self.stat(&path)?);
                request.length = self.read(&path, request.offset, buffer)? as u64;
            }
            abi::WRITE => {
                if op & abi::MATCH != 0 && self.stat(&path).map_or(0, |item| item.tag) != request.tag {
                    return Err(abi::CHANGED);
                }
                self.write(&path, buffer, op & abi::CREATE != 0)?;
                describe(request, &self.stat(&path)?);
            }
            abi::FOLDER => self.make_folder(&path)?,
            abi::REMOVE => self.remove(&path, true)?,
            abi::MOVE | abi::COPY => {
                let target = if op & abi::KEEP_BOTH != 0 { self.free_name(&other)? } else { other };
                self.transfer(&path, &target, op & 255 == abi::MOVE, op & abi::REPLACE != 0)?;
                request.other = target;
            }
            abi::TRASH => request.other = self.discard(&path)?,
            abi::RESTORE => request.other = self.recover(&path)?,
            abi::SPACE => {
                let space = self.home.space();
                let bytes = |blocks: u32| u64::from(blocks).wrapping_mul(BLOCK as u64);
                let root = self.volume()?;
                (request.size, request.total, request.count) = (bytes(space.blocks), bytes(space.free), root.count);
                request.offset = bytes(space.used);
                (request.tag, request.modified) = (self.home.generation(), root.modified);
                request.flags = match self.home.state {
                    State::Restored => abi::USED_OLDER,
                    State::Damaged => abi::HAS_DAMAGE,
                    State::Stopped => abi::STOPPED,
                    _ => abi::HEALTHY,
                };
            }
            abi::FIND => {
                let mut list = Listing { room: buffer, used: 0, count: 0, more: false };
                let Some(folder) = path.below(HOME) else { return Err(abi::NO_VOLUME) };
                let query = other.as_bytes().get(1..).unwrap_or_default();
                let node = self.home.stat(folder).map_err(code)?;
                let mut name = Path::TOP;
                self.search(&node, &mut name, 0, query, op & abi::CONTENTS != 0, &mut |item, name| list.add(item, name, b""))?;
                (request.size, request.count, request.flags) = (list.used, list.count, list.more as u32);
            }
            abi::CHECK => {
                let root = self.volume()?;
                let mut name = Path::from(HOME);
                request.count = 0;
                request.other = Path::TOP;
                self.inspect(&root, &mut name, 0, request);
            }
            _ => return Err(abi::DENIED),
        }
        Ok(())
    }

    /// Root folder of the home volume.
    fn volume(&mut self) -> Outcome<Node> {
        if self.home.state == State::Offline { Err(abi::NO_VOLUME) } else { self.home.stat(b"").map_err(code) }
    }

    /// Run an action on one settings file.
    fn setting<T>(&self, name: &[u8], older: bool, action: &mut dyn FnMut(&[u8]) -> T) -> Outcome<T> {
        let mut result = Err(abi::ABSENT);
        self.system.each(older, &mut |key, text| {
            if key == name {
                result = Ok(action(text));
            }
        });
        result
    }

    pub fn stat(&mut self, path: &Path) -> Outcome<Item> {
        let folder = |count: u32| Item { size: 0, modified: 0, tag: 0, count, kind: abi::DIRECTORY };
        match place(path) {
            Place::Home(b"") => self.volume().map(|node| item(&node)),
            Place::Home(rest) => {
                self.volume()?;
                self.home.stat(rest).map(|node| item(&node)).map_err(code)
            }
            Place::Setting(name, older) => self.setting(name, older, &mut setting),
            here => {
                let mut count = matches!(here, Place::Top) as u32;
                self.system.each(matches!(here, Place::Earlier), &mut |_, _| count = count.wrapping_add(1));
                Ok(folder(count))
            }
        }
    }

    pub fn list(&mut self, path: &Path, visit: &mut dyn FnMut(&Item, &[u8], &[u8]) -> bool) -> Outcome<()> {
        match place(path) {
            Place::Home(rest) => {
                self.volume()?;
                let folder = self.home.stat(rest).map_err(code)?;
                self.home.each(&folder, &mut |_, entry| Ok(visit(&item(&entry.node), entry.name, entry.note))).map_err(code)
            }
            Place::Setting(name, older) => Err(self.setting(name, older, &mut |_| ()).map_or(abi::ABSENT, |()| abi::NOT_FOLDER)),
            here => {
                let mut open = true;
                if matches!(here, Place::Top) {
                    if let Ok(root) = self.volume() {
                        open = visit(&item(&root), b"home", b"");
                    }
                }
                self.system.each(matches!(here, Place::Earlier), &mut |name, text| {
                    open = open && visit(&setting(text), name, b"");
                });
                Ok(())
            }
        }
    }

    pub fn read(&mut self, path: &Path, offset: u64, out: &mut [u8]) -> Outcome<usize> {
        match place(path) {
            Place::Home(rest) => {
                self.volume()?;
                let file = self.home.stat(rest).map_err(code)?;
                self.home.read(&file, offset, out).map_err(code)
            }
            Place::Setting(name, older) => self.setting(name, older, &mut |text| {
                let mut plain = [0; abi::TEXT_BYTES];
                let used = unfold(text, &mut plain);
                let rest = plain.get(offset.min(used as u64) as usize..used).unwrap_or_default();
                fill(out, rest);
                rest.len().min(out.len())
            }),
            _ => Err(abi::IS_FOLDER),
        }
    }

    pub fn write(&mut self, path: &Path, data: &[u8], create: bool) -> Outcome<()> {
        match place(path) {
            Place::Home(rest) => {
                self.volume()?;
                self.home.write(rest, data, create).map_err(code)
            }
            Place::Setting(name, false) => {
                let (record, used) = fold(name, data)?;
                checked(self.system.change(abi::SAVE, used | if create { abi::CREATE } else { 0 }, &record))
            }
            Place::Setting(..) => Err(abi::READ_ONLY),
            _ => Err(abi::IS_FOLDER),
        }
    }

    /// Add to the end of a file, creating it if necessary.
    pub fn append(&mut self, path: &Path, data: &[u8]) -> Outcome<()> {
        match place(path) {
            Place::Home(rest) => {
                self.volume()?;
                match self.home.append(rest, data) {
                    Err(Error::Absent) => self.home.write(rest, data, true).map_err(code),
                    result => result.map_err(code),
                }
            }
            _ => {
                let mut whole = Page::new().ok_or(abi::NO_MEMORY)?;
                let used = match self.read(path, 0, &mut whole[..]) {
                    Err(abi::ABSENT) => 0,
                    used => used?,
                };
                let room = whole.get_mut(used..).unwrap_or_default();
                if room.len() < data.len() {
                    return Err(abi::TOO_LARGE);
                }
                fill(room, data);
                self.write(path, whole.get(..used.wrapping_add(data.len())).unwrap_or_default(), false)
            }
        }
    }

    pub fn make_folder(&mut self, path: &Path) -> Outcome<()> {
        match place(path) {
            Place::Home(b"") | Place::Top | Place::Earlier => Err(abi::EXISTS),
            Place::Home(rest) => {
                self.volume()?;
                self.home.make_folder(rest).map_err(code)
            }
            Place::Setting(..) => Err(abi::SETTINGS_ONLY),
        }
    }

    pub fn remove(&mut self, path: &Path, whole: bool) -> Outcome<()> {
        match place(path) {
            Place::Home(b"") | Place::Top | Place::Earlier => Err(abi::DENIED),
            Place::Home(rest) => {
                self.volume()?;
                self.home.remove(rest, whole).map_err(code)
            }
            Place::Setting(_, true) => Err(abi::READ_ONLY),
            Place::Setting(name, false) => checked(self.system.change(abi::DELETE, 0, &fold(name, b"")?.0)),
        }
    }

    /// Move or copy an item to its exact new path.
    pub fn transfer(&mut self, from: &Path, to: &Path, moving: bool, replace: bool) -> Outcome<()> {
        if moving && from == to {
            return self.stat(from).map(|_| ());
        }
        match (place(from), place(to)) {
            (Place::Home(b"") | Place::Top | Place::Earlier, _) => Err(abi::DENIED),
            (_, Place::Home(b"") | Place::Top | Place::Earlier) => Err(abi::EXISTS),
            (_, Place::Setting(_, true)) => Err(abi::READ_ONLY),
            (Place::Setting(_, true), _) if moving => Err(abi::READ_ONLY),
            (Place::Home(source), Place::Home(target)) => {
                self.volume()?;
                if moving {
                    self.home.relocate(source, target, b"", replace).map_err(code)
                } else {
                    self.home.copy(source, target, replace).map_err(code)
                }
            }
            (Place::Setting(name, false), Place::Setting(target, false)) if moving && !replace => {
                let (mut record, _) = fold(name, b"")?;
                if target.len() > abi::NAME_BYTES {
                    return Err(abi::BAD_NAME);
                }
                fill(record.get_mut(abi::NAME_BYTES..).unwrap_or_default(), target);
                checked(self.system.change(abi::RENAME, 0, &record))
            }
            _ => {
                // Between the volumes. Settings are far smaller than a page.
                let info = self.stat(from)?;
                if info.kind == abi::DIRECTORY {
                    return Err(abi::SETTINGS_ONLY);
                }
                let mut data = Page::new().ok_or(abi::NO_MEMORY)?;
                if info.size > data.len() as u64 {
                    return Err(abi::TOO_LARGE);
                }
                let used = self.read(from, 0, &mut data[..])?;
                self.write(to, ended(to, data.get(..used).unwrap_or_default()), !replace)?;
                if moving { self.remove(from, false) } else { Ok(()) }
            }
        }
    }

    /// The wanted path, or the first free one with a number before the suffix.
    pub fn free_name(&mut self, wanted: &Path) -> Outcome<Path> {
        if self.stat(wanted) == Err(abi::ABSENT) {
            return Ok(*wanted);
        }
        let folder = wanted.parent();
        let name = wanted.name();
        let dot = name.iter().rposition(|&b| b == b'.').filter(|&at| at != 0).unwrap_or(name.len());
        let (stem, suffix) = name.split_at_checked(dot).unwrap_or((name, b""));
        for number in 2..10_000u64 {
            let mut digits = [0; 20];
            let mut text = [0; 256];
            let mut slots = text.iter_mut();
            let space: &[u8] = if folder.is_top() { b"-" } else { b" " };
            let parts = [stem, space, decimal(number, &mut digits), suffix];
            for (slot, byte) in slots.by_ref().zip(parts.into_iter().flatten()) {
                *slot = *byte;
            }
            let used = parts.iter().fold(0usize, |n, part| n.wrapping_add(part.len()));
            let next = folder.join(text.get(..used).ok_or(abi::LONG_PATH)?).ok_or(abi::LONG_PATH)?;
            match self.stat(&next) {
                Err(abi::ABSENT) => return Ok(next),
                Err(error) => return Err(error),
                Ok(_) => {}
            }
        }
        Err(abi::EXISTS)
    }

    // --- Trash -----------------------------------------------------------

    /// Returns the item's place in the trash. Settings have none: their last
    /// saved state stays under /.previous.
    pub fn discard(&mut self, path: &Path) -> Outcome<Path> {
        let Place::Home(rest) = place(path) else { return self.remove(path, false).map(|()| Path::TOP) };
        self.volume()?;
        if rest.is_empty() || inside(rest, TRASH) {
            return Err(abi::DENIED);
        }
        match self.home.make_folder(TRASH) {
            Ok(()) | Err(Error::Exists) => {}
            Err(error) => return Err(code(error)),
        }
        // Every save has its own number, so names in the trash never repeat.
        let mut target = Path::from(HOME);
        target.push(TRASH);
        target.push(decimal(self.home.generation(), &mut [0; 20]));
        self.home.relocate(rest, target.below(HOME).unwrap_or_default(), rest, false).map_err(code)?;
        Ok(target)
    }

    /// Put a trash item back. Missing folders are created again.
    pub fn recover(&mut self, path: &Path) -> Outcome<Path> {
        let Place::Home(rest) = place(path) else { return Err(abi::ABSENT) };
        self.volume()?;
        if path.parent().below(HOME) != Some(TRASH) {
            return Err(abi::ABSENT);
        }
        let folder = self.home.stat(TRASH).map_err(code)?;
        let mut home = Path::TOP;
        home.push(b"home");
        let mut origin = None;
        self.home.each(&folder, &mut |_, entry| {
            if path.name() == entry.name {
                origin = Path::resolve(&home, entry.note);
            }
            Ok(origin.is_none())
        }).map_err(code)?;
        let origin = origin.filter(|o| !o.is_top() && o.below(HOME).is_some_and(|r| !r.is_empty())).ok_or(abi::ABSENT)?;
        let mut parent = home;
        let missing = origin.parent();
        for part in missing.below(HOME).unwrap_or_default().split(|&b| b == b'/').filter(|p| !p.is_empty()) {
            parent.push(part);
            match self.make_folder(&parent) {
                Ok(()) | Err(abi::EXISTS) => {}
                Err(error) => return Err(error),
            }
        }
        let target = self.free_name(&origin)?;
        self.home.relocate(rest, target.below(HOME).unwrap_or_default(), b"", false).map_err(code)?;
        Ok(target)
    }

    // --- Whole-tree walks -------------------------------------------------

    /// Visit items whose name matches. `at` holds the path below the start.
    pub fn search(&mut self, folder: &Node, at: &mut Path, depth: usize, query: &[u8], contents: bool,
                  visit: &mut dyn FnMut(&Item, &[u8]) -> bool) -> Outcome<bool> {
        let mut open = true;
        let result = self.home.each(folder, &mut |home, entry| {
            let hidden = depth == 0 && entry.name == TRASH;
            if hidden || !at.push(entry.name) {
                return Ok(true);
            }
            if holds(entry.name, query) || (contents && holds_inside(home, &entry, query)) {
                open = visit(&item(&entry.node), at.as_bytes().get(1..).unwrap_or_default());
            }
            if open && entry.node.folder && depth < DEPTH {
                // The nested walk needs the tree, not only its volume.
                let mut inner = Tree { system: &mut Nothing, home };
                open = inner.search(&entry.node, at, depth.wrapping_add(1), query, contents, visit).unwrap_or(true);
            }
            at.pop();
            Ok(open)
        });
        result.map(|()| open).map_err(code)
    }

    /// Read every file below a folder and count the damaged ones.
    fn inspect(&mut self, folder: &Node, at: &mut Path, depth: usize, report: &mut Request) {
        let result = self.home.each(folder, &mut |home, entry| {
            if !at.push(entry.name) {
                return Ok(true);
            }
            if !entry.node.folder {
                if home.verify(&entry.node).is_err() {
                    note(report, at);
                }
            } else if depth < DEPTH {
                Tree { system: &mut Nothing, home }.inspect(&entry.node, at, depth.wrapping_add(1), report);
            }
            at.pop();
            Ok(true)
        });
        if result.is_err() {
            note(report, at);
        }
    }
}

fn note(report: &mut Request, at: &Path) {
    if report.count == 0 {
        report.other = *at;
    }
    report.count = report.count.wrapping_add(1);
}

/// Stands in where a walk only touches the home volume.
struct Nothing;
impl System for Nothing {
    fn each(&self, _: bool, _: &mut dyn FnMut(&[u8], &[u8])) {}
    fn change(&mut self, _: usize, _: usize, _: &[u8; 256]) -> usize {
        abi::DENIED
    }
}

/// Search a file block by block. A match may lie across two of them.
fn holds_inside<D: Device>(home: &mut Volume<D>, entry: &Entry, query: &[u8]) -> bool {
    let Some(mut search) = Search::new(query, false).filter(|_| !entry.node.folder) else { return false };
    let Some(mut block) = Page::new() else { return false };
    let mut at = 0u64;
    while at < entry.node.size {
        let Ok(used) = home.read(&entry.node, at, &mut block[..]) else { return false };
        if block.iter().take(used).any(|&byte| search.feed(byte)) {
            return true;
        }
        at = at.wrapping_add(BLOCK as u64);
    }
    false
}

fn describe(request: &mut Request, item: &Item) {
    (request.size, request.total) = (item.size, item.size);
    (request.modified, request.tag, request.count, request.kind) = (item.modified, item.tag, item.count, item.kind);
}

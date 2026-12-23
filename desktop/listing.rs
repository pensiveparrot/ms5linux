//! The items of one folder or search, packed as the kernel returns them and
//! sorted through a table of offsets.
use crate::{
    abi::{self, Item},
    path::Path,
    sys,
    typeface::text_of,
};
use core::cmp::Ordering;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Column {
    Name,
    Size,
    Changed,
}

#[derive(Clone, Copy)]
pub struct Row<'a> {
    pub item: Item,
    /// Name, or the path below the start of a search.
    pub name: &'a str,
    /// Original place of an item in the trash.
    pub note: &'a str,
}

impl Row<'_> {
    pub fn folder(&self) -> bool {
        self.item.kind == abi::DIRECTORY
    }

    /// The trash numbers its items. People know them by their old names.
    pub fn title(&self) -> &str {
        if self.note.is_empty() { self.name } else { last_part(self.note) }
    }
}

pub fn last_part(path: &str) -> &str {
    let start = path.bytes().rposition(|b| b == b'/').map_or(0, |i| i + 1);
    path.get(start..).unwrap_or_default()
}

pub struct Listing {
    pub bytes: &'static mut [u8],
    pub order: &'static mut [u32],
    pub count: usize,
    /// The folder holds more items than fit.
    pub more: bool,
}

impl Listing {
    pub const fn new() -> Self {
        Self { bytes: &mut [], order: &mut [], count: 0, more: false }
    }

    /// Fetch a folder, or everything below it that matches a query.
    pub fn load(&mut self, folder: &Path, query: Option<&str>, contents: bool, keep: &dyn Fn(&Row) -> bool) -> usize {
        let mut request = abi::Request { path: *folder, ..abi::NO_REQUEST };
        let mut op = abi::LIST;
        if let Some(query) = query {
            op = if contents { abi::FIND | abi::CONTENTS } else { abi::FIND };
            request.other.push(query.as_bytes());
        }
        self.count = 0;
        self.more = false;
        let result = sys::tree(op, &mut request, self.bytes);
        if result != abi::OK {
            return result;
        }
        self.more = request.flags != 0;
        let used = (request.size as usize).min(self.bytes.len());
        let mut at = 0;
        let mut count = 0;
        while at < used {
            let Some((row, size)) = record(self.bytes, at) else { break };
            if keep(&row) {
                let Some(slot) = self.order.get_mut(count) else {
                    self.more = true;
                    break;
                };
                *slot = at as u32;
                count += 1;
            }
            at += size;
        }
        self.count = count;
        abi::OK
    }

    pub fn get(&self, index: usize) -> Option<Row<'_>> {
        let at = *self.order.get(..self.count)?.get(index)?;
        Some(record(self.bytes, at as usize)?.0)
    }

    pub fn find(&self, name: &str) -> Option<usize> {
        (0..self.count).find(|&i| self.get(i).is_some_and(|row| row.name == name))
    }

    /// Folders come first in either direction, as people expect.
    pub fn sort(&mut self, column: Column, reverse: bool) {
        let bytes = &*self.bytes;
        let after = |a: u32, b: u32| {
            let (Some((a, _)), Some((b, _))) = (record(bytes, a as usize), record(bytes, b as usize)) else { return false };
            if a.folder() != b.folder() {
                return b.folder();
            }
            let order = match column {
                Column::Name => Ordering::Equal,
                Column::Size => a.item.size.cmp(&b.item.size),
                Column::Changed => a.item.modified.cmp(&b.item.modified),
            };
            let order = order.then_with(|| natural(a.title(), b.title()));
            if reverse { order.is_lt() } else { order.is_gt() }
        };
        heap_sort(self.order.get_mut(..self.count).unwrap_or_default(), after);
    }
}

/// One record and its size.
fn record(bytes: &[u8], at: usize) -> Option<(Row<'_>, usize)> {
    let data = bytes.get(at..)?;
    let (item, name, note, rest) = Item::unpack(data)?;
    Some((Row { item, name: text_of(name), note: text_of(note) }, data.len() - rest.len()))
}

/// Case-insensitive order with numbers compared by value.
pub fn natural(a: &str, b: &str) -> Ordering {
    let (mut left, mut right) = (a.as_bytes(), b.as_bytes());
    loop {
        let (Some(&x), Some(&y)) = (left.first(), right.first()) else {
            return left.len().cmp(&right.len()).then_with(|| a.cmp(b));
        };
        if x.is_ascii_digit() && y.is_ascii_digit() {
            let digits = |text: &[u8]| {
                let zeros = text.iter().take_while(|&&c| c == b'0').count();
                let used = text.iter().take_while(|c| c.is_ascii_digit()).count();
                (zeros.min(used), used)
            };
            let ((za, na), (zb, nb)) = (digits(left), digits(right));
            let (va, vb) = (left.get(za..na).unwrap_or_default(), right.get(zb..nb).unwrap_or_default());
            let order = va.len().cmp(&vb.len()).then_with(|| va.cmp(vb));
            if order.is_ne() {
                return order;
            }
            left = left.get(na..).unwrap_or_default();
            right = right.get(nb..).unwrap_or_default();
            continue;
        }
        let order = x.to_ascii_lowercase().cmp(&y.to_ascii_lowercase());
        if order.is_ne() {
            return order;
        }
        left = left.get(1..).unwrap_or_default();
        right = right.get(1..).unwrap_or_default();
    }
}

fn heap_sort(order: &mut [u32], after: impl Fn(u32, u32) -> bool) {
    let sift = |order: &mut [u32], mut root: usize, end: usize| loop {
        let mut child = root * 2 + 1;
        if child >= end {
            return;
        }
        let at = |i: usize| order.get(i).copied().unwrap_or(0);
        if child + 1 < end && after(at(child + 1), at(child)) {
            child += 1;
        }
        if !after(at(child), at(root)) {
            return;
        }
        exchange(order, root, child);
        root = child;
    };
    let count = order.len();
    for root in (0..count / 2).rev() {
        sift(order, root, count);
    }
    for end in (1..count).rev() {
        exchange(order, 0, end);
        sift(order, 0, end);
    }
}

fn exchange(order: &mut [u32], a: usize, b: usize) {
    let (x, y) = (order.get(a).copied().unwrap_or(0), order.get(b).copied().unwrap_or(0));
    if let Some(slot) = order.get_mut(a) {
        *slot = y;
    }
    if let Some(slot) = order.get_mut(b) {
        *slot = x;
    }
}

/// A list of paths in one buffer, one per line. Names never hold line breaks.
pub struct Paths {
    pub bytes: &'static mut [u8],
    used: usize,
    pub count: usize,
}

impl Paths {
    pub const fn new() -> Self {
        Self { bytes: &mut [], used: 0, count: 0 }
    }

    pub fn clear(&mut self) {
        (self.used, self.count) = (0, 0);
    }

    /// A path and an optional second one after a tab.
    pub fn add(&mut self, path: &[u8], other: &[u8]) -> bool {
        let size = path.len() + other.len() + 2;
        let Some(room) = self.bytes.get_mut(self.used..self.used + size) else { return false };
        for (slot, byte) in room.iter_mut().zip(path.iter().chain(b"\t").chain(other).chain(b"\n")) {
            *slot = *byte;
        }
        self.used += size;
        self.count += 1;
        true
    }

    /// Entry at a byte position, which moves on to the next one.
    pub fn next(&self, at: &mut usize) -> Option<(Path, Path)> {
        let rest = self.bytes.get(*at..self.used)?;
        let line = rest.get(..rest.iter().position(|&b| b == b'\n')?)?;
        *at += line.len() + 1;
        let mut parts = line.splitn(2, |&b| b == b'\t');
        let first = Path::from(parts.next()?);
        Some((first, Path::from(parts.next().unwrap_or_default())))
    }

    pub fn has(&self, path: &Path) -> bool {
        let mut at = 0;
        while let Some((found, _)) = self.next(&mut at) {
            if found == *path {
                return true;
            }
        }
        false
    }
}

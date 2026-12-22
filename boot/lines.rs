//! Bounded filters over a mounted file table, with optional single-record output.
use super::{number, print, unpack, valid_name, Root, TEXT_BYTES};

const USAGE: &[u8] = b"usage: ls | sort [-r|-u|-ru] | head|tail [-n COUNT]\r\n";

// Move only references. Equal lines keep their original relative order.
fn sort(rows: &mut [&[u8]], reverse: bool, unique: bool) -> Option<usize> {
    for i in 1..rows.len() {
        let mut end = i.checked_add(1)?;
        while end > 1 {
            let [a, b] = rows.get_mut(..end)?.last_chunk_mut::<2>()?;
            let ordered = if reverse { *a >= *b } else { *a <= *b };
            if ordered {
                break;
            }
            core::mem::swap(a, b);
            end = end.checked_sub(1)?;
        }
    }
    if !unique {
        return Some(rows.len());
    }
    let mut count = 0usize;
    let mut last = None;
    for i in 0..rows.len() {
        let row = *rows.get(i)?;
        if last != Some(row) {
            *rows.get_mut(count)? = row;
            count = count.checked_add(1)?;
            last = Some(row);
        }
    }
    Some(count)
}

fn filter<'a, 'b>(rows: &'a mut [&'b [u8]], stage: &[u8]) -> Option<&'a mut [&'b [u8]]> {
    let mut words = stage.splitn(2, |&c| c == b' ');
    let op = words.next()?;
    let args = words.next();
    let len = rows.len();
    match op {
        b"sort" => {
            let (reverse, unique) = match args {
                None => (false, false),
                Some(b"-r") => (true, false),
                Some(b"-u") => (false, true),
                Some(b"-ru" | b"-ur") => (true, true),
                _ => return None,
            };
            let n = sort(rows, reverse, unique)?;
            rows.get_mut(..n)
        }
        b"head" | b"tail" => {
            let n = match args {
                None => 10,
                Some(arg) => number(arg.strip_prefix(b"-n ")?)?,
            };
            if op == b"head" {
                rows.get_mut(..n.min(len))
            } else {
                rows.get_mut(len.saturating_sub(n)..)
            }
        }
        _ => None,
    }
}

// Materialize before committing. The input may borrow the destination itself
// or the previous snapshot, which commit replaces.
fn render<'a>(
    buffer: &'a mut [u8],
    prefix: &[u8],
    rows: &[&[u8]],
    separator: Option<u8>,
) -> Option<&'a [u8]> {
    let mut out = buffer.iter_mut();
    for &byte in prefix {
        *out.next()? = byte;
    }
    for (i, row) in rows.iter().enumerate() {
        if i != 0 {
            *out.next()? = separator?;
        }
        for &byte in *row {
            *out.next()? = byte;
        }
    }
    let remaining = out.len();
    buffer.get(..buffer.len().checked_sub(remaining)?)
}

pub(super) fn run(root: &mut Root, history: bool, line: &[u8]) {
    let source = if history {
        &*root.previous
    } else {
        &*root.current
    };
    let mut parts = line.splitn(2, |&c| c == b'>');
    let line = parts.next().unwrap_or_default();
    let destination = if let Some(tail) = parts.next() {
        let append = tail.starts_with(b">");
        let name = tail.strip_prefix(b">").unwrap_or(tail).trim_ascii();
        if !valid_name(name) {
            return print(b"usage: > NAME or >> NAME\r\n");
        }
        Some((name, append))
    } else {
        None
    };
    let mut stages = line.split(|&c| c == b'|').map(<[u8]>::trim_ascii);
    let mut words = stages.next().unwrap_or_default().split(|&c| c == b' ');
    let op = words.next().unwrap_or_default();
    let mut storage: [&[u8]; 32] = [&[]; 32];
    let capacity = storage.len();
    let mut slots = storage.iter_mut();
    if op == b"ls" || (op == b"previous" && words.clone().next().is_none()) {
        if words.next().is_some() {
            return print(USAGE);
        }
        for (file, out) in source
            .files
            .iter()
            .filter(|f| f.name[0] != 0)
            .zip(slots.by_ref())
        {
            *out = unpack(&file.name);
        }
    } else {
        for name in words {
            if !valid_name(name) {
                return print(b"error: invalid name\r\n");
            }
            let Some(file) = source.files.iter().find(|f| unpack(&f.name) == name) else {
                return print(b"error: absent\r\n");
            };
            let Some(out) = slots.next() else {
                return print(b"error: too many files\r\n");
            };
            *out = unpack(&file.text);
        }
        if slots.len() == capacity {
            return print(b"usage: cat|sort NAME [NAME ...]\r\n");
        }
    }
    let n = capacity.saturating_sub(slots.len());
    let Some(mut rows) = storage.get_mut(..n) else {
        return;
    };
    // Validate the whole pipeline before emitting even the first record.
    let initial = (op == b"sort").then_some(&b"sort"[..]);
    let mut separator = None;
    for stage in initial.into_iter().chain(stages) {
        if separator.is_some() {
            return print(b"error: paste must be last\r\n");
        }
        if stage == b"paste -s" {
            separator = Some(b' ');
            continue;
        }
        if let Some([d]) = stage.strip_prefix(b"paste -s -d ") {
            if d.is_ascii_graphic() {
                separator = Some(*d);
                continue;
            }
        }
        let Some(result) = filter(rows, stage) else {
            return print(USAGE);
        };
        rows = result;
    }
    if destination.is_none() && separator.is_none() {
        for row in rows {
            print(row);
            print(b"\r\n");
        }
        return;
    }
    if rows.is_empty() {
        if destination.is_some() {
            print(b"error: empty output\r\n");
        }
        return;
    }
    if rows.len() > 1 && separator.is_none() {
        return print(b"error: multiple rows, use paste -s\r\n");
    }
    let files = &root.current.files;
    let found =
        destination.and_then(|(name, _)| files.iter().position(|f| unpack(&f.name) == name));
    let old = found
        .and_then(|i| files.get(i))
        .map(|f| unpack(&f.text))
        .unwrap_or_default();
    let prefix = if matches!(destination, Some((_, true))) {
        old
    } else {
        b""
    };
    let mut buffer = [0u8; TEXT_BYTES];
    let Some(value) = render(&mut buffer, prefix, rows, separator) else {
        return print(b"error: too long\r\n");
    };
    if let Some((name, _)) = destination {
        if value == old {
            return print(b"file unchanged\r\n");
        }
        let target = found.or_else(|| files.iter().position(|f| f.name[0] == 0));
        root.commit(target, name, value);
    } else {
        print(value);
        print(b"\r\n");
    }
}

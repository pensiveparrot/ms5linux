//! Bounded, read-only filters over one mounted file table.
use super::{number, print, unpack, valid_name, Snapshot};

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

pub(super) fn run(source: &Snapshot, line: &[u8]) {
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
    for stage in initial.into_iter().chain(stages) {
        let Some(result) = filter(rows, stage) else {
            return print(USAGE);
        };
        rows = result;
    }
    for row in rows {
        print(row);
        print(b"\r\n");
    }
}

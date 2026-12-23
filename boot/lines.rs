//! Filters over rows of text. Settings files hold one row each. Files under
//! /home bring their own memory and any number of rows.
use crate::search::Search;
use super::{number, print, unpack, valid_name, Cut, Root, Snapshot, Substitution, TEXT_BYTES};

#[path = "awk.rs"]
mod awk;

const USAGE: &[u8] = b"usage: ls | sort [-nru] | uniq [-c|-d|-u] | head|tail [-n COUNT]\r\nFilters: grep [-v|-x|--] TEXT, cut -c RANGE or -f RANGE [-d CHAR], wc -l|-w|-c|-m\r\n";

fn grep(rows: &mut [&[u8]], args: &[u8]) -> Option<usize> {
    let mut words = args.splitn(2, |&b| b == b' ');
    let (pattern, invert, exact) = match words.next()? {
        b"-v" => (words.next()?, true, false),
        b"-x" => (words.next()?, false, true),
        b"--" => (words.next()?, false, false),
        flag if flag.starts_with(b"-") => return None,
        _ => (args, false, false),
    };
    if pattern.is_empty() {
        return None;
    }
    let mut search = Search::new(pattern, true)?;
    let mut kept = 0usize;
    for i in 0..rows.len() {
        let row = *rows.get(i)?;
        let matches = if exact { row == pattern } else { search.within(row) };
        if matches != invert {
            *rows.get_mut(kept)? = row;
            kept = kept.checked_add(1)?;
        }
    }
    Some(kept)
}

// Count one logical LF per row, independent of the console's CRLF encoding.
fn count<'a>(rows: &[&[u8]], mode: &[u8], digits: &'a mut [u8; 20]) -> Option<&'a [u8]> {
    if !matches!(mode, b"-l" | b"-w" | b"-m" | b"-c") {
        return None;
    }
    let mut n = if mode == b"-w" { 0usize } else { rows.len() };
    for &row in rows {
        match mode {
            b"-l" => break,
            b"-c" => n = n.checked_add(row.len())?,
            b"-m" => {
                for &byte in row {
                    if byte & 0xc0 != 0x80 {
                        n = n.checked_add(1)?;
                    }
                }
            }
            _ => {
                let mut space = true;
                for &byte in row {
                    if space && byte != b' ' {
                        n = n.checked_add(1)?;
                    }
                    space = byte == b' ';
                }
            }
        }
    }
    decimal(n, digits)
}

fn decimal(mut n: usize, digits: &mut [u8]) -> Option<&[u8]> {
    let mut start = digits.len();
    loop {
        start = start.checked_sub(1)?;
        *digits.get_mut(start)? = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            return digits.get(start..);
        }
    }
}

// Compare signed decimal prefixes without floating point or a machine-word limit.
fn numeric(row: &[u8]) -> (bool, &[u8], &[u8]) {
    let row = row.trim_ascii_start();
    let negative = row.starts_with(b"-");
    let row = row
        .strip_prefix(b"-")
        .or_else(|| row.strip_prefix(b"+"))
        .unwrap_or(row);
    let digits = row.iter().take_while(|c| c.is_ascii_digit()).count();
    let (mut whole, rest) = row.split_at_checked(digits).unwrap_or_default();
    while let Some(tail) = whole.strip_prefix(b"0") {
        whole = tail;
    }
    let rest = rest.strip_prefix(b".").unwrap_or_default();
    let mut fraction = rest
        .split(|c| !c.is_ascii_digit())
        .next()
        .unwrap_or_default();
    while let Some(head) = fraction.strip_suffix(b"0") {
        fraction = head;
    }
    (
        negative && !(whole.is_empty() && fraction.is_empty()),
        whole,
        fraction,
    )
}

fn compare(a: &[u8], b: &[u8], numbers: bool) -> core::cmp::Ordering {
    if !numbers {
        return a.cmp(b);
    }
    let (neg, x, xf) = numeric(a);
    let (other, y, yf) = numeric(b);
    if neg != other {
        return other.cmp(&neg);
    }
    let order = (x.len(), x, xf).cmp(&(y.len(), y, yf));
    if neg {
        order.reverse()
    } else {
        order
    }
}

// Merge neighboring runs of doubling width. Equal keys keep their order.
pub(crate) fn merge<'b>(rows: &mut [&'b [u8]], spare: &mut [&'b [u8]], after: impl Fn(&[u8], &[u8]) -> bool) {
    let count = rows.len().min(spare.len());
    let mut width = 1usize;
    while width < count {
        let mut start = 0;
        while start < count {
            let middle = start.wrapping_add(width).min(count);
            let end = middle.wrapping_add(width).min(count);
            let (mut left, mut right) = (start, middle);
            for slot in spare.get_mut(start..end).unwrap_or_default() {
                let (a, b) = (rows.get(left).filter(|_| left < middle), rows.get(right).filter(|_| right < end));
                let from = match (a, b) {
                    (Some(a), Some(b)) if after(a, b) => &mut right,
                    (Some(_), _) => &mut left,
                    _ => &mut right,
                };
                *slot = rows.get(*from).copied().unwrap_or_default();
                *from = from.wrapping_add(1);
            }
            start = end;
        }
        for (row, sorted) in rows.iter_mut().zip(&*spare).take(count) {
            *row = sorted;
        }
        width = width.wrapping_mul(2);
    }
}

// Move only references. Equal keys keep their original relative order.
fn sort<'b>(rows: &mut [&'b [u8]], spare: &mut [&'b [u8]], args: Option<&[u8]>) -> Option<usize> {
    let mut reverse = false;
    let mut unique = false;
    let mut numbers = false;
    if let Some(args) = args {
        let flags = args.strip_prefix(b"-")?;
        if flags.is_empty() {
            return None;
        }
        for flag in flags {
            match flag {
                b'r' if !reverse => reverse = true,
                b'u' if !unique => unique = true,
                b'n' if !numbers => numbers = true,
                _ => return None,
            }
        }
    }
    merge(rows, spare, |a, b| {
        let order = compare(a, b, numbers);
        if reverse { order.is_lt() } else { order.is_gt() }
    });
    if !unique {
        return Some(rows.len());
    }
    let mut count = 0usize;
    let mut last = None;
    for i in 0..rows.len() {
        let row = *rows.get(i)?;
        if last.is_none_or(|prev| !compare(prev, row, numbers).is_eq()) {
            *rows.get_mut(count)? = row;
            count = count.checked_add(1)?;
            last = Some(row);
        }
    }
    Some(count)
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

fn contents<'a>(source: &'a Snapshot, name: &[u8]) -> Result<&'a [u8], &'static [u8]> {
    if !valid_name(name) {
        return Err(b"error: invalid name\r\n");
    }
    let Some(file) = source.files.iter().find(|f| unpack(&f.name) == name) else {
        return Err(b"error: absent\r\n");
    };
    Ok(unpack(&file.text))
}

fn save_row<'a>(free: &mut &'a mut [u8], value: &[u8]) -> Result<&'a [u8], &'static [u8]> {
    let Some((saved, rest)) = core::mem::take(free).split_at_mut_checked(value.len()) else {
        return Err(b"error: pipeline storage full\r\n");
    };
    for (out, &byte) in saved.iter_mut().zip(value) {
        *out = byte;
    }
    *free = rest;
    Ok(saved)
}

// Compact adjacent runs in place. Counted rows share the pipeline scratch budget.
fn uniq<'a>(
    rows: &mut [&'a [u8]],
    stage: &[u8],
    free: &mut &'a mut [u8],
    buffer: &mut [u8],
) -> Result<usize, &'static [u8]> {
    if !matches!(stage, b"uniq" | b"uniq -d" | b"uniq -u" | b"uniq -c") {
        return Err(USAGE);
    }
    let mut kept = 0;
    let mut start = 0usize;
    while let Some(&row) = rows.get(start) {
        let rest = rows.get(start..).ok_or(USAGE)?;
        let n = rest.iter().take_while(|&&value| value == row).count();
        start = start.checked_add(n).ok_or(USAGE)?;
        if (stage == b"uniq -d" && n == 1) || (stage == b"uniq -u" && n != 1) {
            continue;
        }
        let value = if stage == b"uniq -c" {
            let mut digits = [0; 20];
            let count = decimal(n, &mut digits).ok_or(USAGE)?;
            let room = buffer.len();
            let mut bytes = buffer.iter_mut();
            for &byte in count.iter().chain(b" ").chain(row) {
                *bytes.next().ok_or(&b"error: too long\r\n"[..])? = byte;
            }
            let len = room.saturating_sub(bytes.len());
            save_row(free, buffer.get(..len).ok_or(USAGE)?)?
        } else {
            row
        };
        *rows.get_mut(kept).ok_or(USAGE)? = value;
        kept += 1;
    }
    Ok(kept)
}

// File names are data. Never dispatch the expanded text as a shell command.
fn expand<'a>(
    source: &'a Snapshot,
    rows: &[&[u8]],
    command: &[u8],
    output: &mut [&'a [u8]],
    free: &mut &'a mut [u8],
) -> Result<usize, &'static [u8]> {
    if !matches!(command, b"xargs cat" | b"xargs sort" | b"xargs du") {
        return Err(b"usage: xargs cat|sort|du\r\n");
    }
    let mut slots = output.iter_mut();
    for row in rows {
        for name in row.split(|&b| b == b' ').filter(|n| !n.is_empty()) {
            let Some(slot) = slots.next() else {
                return Err(b"error: too many files\r\n");
            };
            let text = contents(source, name)?;
            *slot = if command == b"xargs du" {
                let mut digits = [0; 4];
                let mut buffer = [0; 20]; // 3 digits, space and a 16-byte name.
                let size = decimal(text.len(), &mut digits).unwrap_or_default();
                let Some(line) = render(&mut buffer, b"", &[size, name], Some(b' ')) else {
                    return Err(b"error: too long\r\n");
                };
                save_row(free, line)?
            } else {
                text
            };
        }
    }
    let remaining = slots.len();
    Ok(output.len().saturating_sub(remaining))
}

/// Rows on their way through a pipeline. Filters move references. Rows that
/// need new text take it from the free part of the workspace.
pub(crate) struct Work<'a, 'b> {
    pub rows: &'a mut [&'b [u8]],
    pub count: usize,
    pub spare: &'a mut [&'b [u8]],
    pub free: &'b mut [u8],
    /// Its size limits the rows that a filter can build.
    pub scratch: &'a mut [u8],
    pub separator: Option<u8>,
    pub counted: bool,
}

impl<'b> Work<'_, 'b> {
    pub fn apply(&mut self, stage: &[u8]) -> Result<(), &'static [u8]> {
        if self.separator.is_some() {
            return Err(b"error: paste must be last\r\n");
        }
        if self.counted {
            return Err(b"error: wc must be last\r\n");
        }
        let Self { count, spare, free, scratch, .. } = self;
        let rows = self.rows.get_mut(..*count).unwrap_or_default();
        let mut words = stage.splitn(2, |&c| c == b' ');
        let op = words.next().unwrap_or_default();
        let args = words.next();
        match (op, args) {
            (b"uniq", _) => *count = uniq(rows, stage, free, scratch)?,
            (b"awk", Some(args)) => {
                if let Some(total) = awk::apply(args, rows, free, scratch)? {
                    *self.rows.first_mut().ok_or(USAGE)? = total;
                    *count = 1;
                }
            }
            (b"sed", Some(expression)) => {
                let body = expression.strip_prefix(b"s").unwrap_or_default();
                let (body, global) = match body.strip_suffix(b"g") {
                    Some(body) => (body, true),
                    None => (body, false),
                };
                let edit = Substitution::parse(body, global).ok_or(&b"usage: sed s/old/new/[g]\r\n"[..])?;
                // Only changed rows need backing storage. Earlier slices stay
                // valid while later filters reorder or narrow them.
                for row in rows {
                    let Some(n) = edit.apply(row, scratch)? else { continue };
                    let value = scratch.get(..n).unwrap_or_default();
                    if value != *row {
                        *row = save_row(free, value)?;
                    }
                }
            }
            (b"wc", Some(mode)) => {
                let mut digits = [0; 20];
                let value = save_row(free, super::lines::count(rows, mode, &mut digits).ok_or(USAGE)?)?;
                *self.rows.first_mut().ok_or(USAGE)? = value;
                (*count, self.counted) = (1, true);
            }
            (b"paste", Some(b"-s")) => self.separator = Some(b' '),
            (b"paste", Some([b'-', b's', b' ', b'-', b'd', b' ', d])) if d.is_ascii_graphic() => self.separator = Some(*d),
            (b"grep", Some(args)) => *count = grep(rows, args).ok_or(USAGE)?,
            (b"cut", Some(args)) => {
                let cut = Cut::parse(args).ok_or(USAGE)?;
                for row in rows {
                    *row = cut.select(row).ok_or(USAGE)?;
                }
            }
            (b"sort", args) => *count = sort(rows, spare, args).ok_or(USAGE)?,
            (b"head" | b"tail", args) => {
                let n = match args {
                    None => 10,
                    Some(arg) => number(arg.strip_prefix(b"-n ").ok_or(USAGE)?).ok_or(USAGE)?,
                }
                .min(*count);
                if op == b"tail" {
                    let skipped = count.saturating_sub(n);
                    for i in 0..n {
                        let row = rows.get(skipped.wrapping_add(i)).copied().unwrap_or_default();
                        if let Some(slot) = rows.get_mut(i) {
                            *slot = row;
                        }
                    }
                }
                *count = n;
            }
            _ => return Err(USAGE),
        }
        Ok(())
    }

    /// Replace names with the contents of settings files.
    fn expand(&mut self, source: &'b Snapshot, stage: &[u8]) -> Result<(), &'static [u8]> {
        if self.separator.is_some() || self.counted {
            return self.apply(stage);
        }
        let rows = self.rows.get(..self.count).unwrap_or_default();
        self.count = expand(source, rows, stage, self.spare, &mut self.free)?;
        core::mem::swap(&mut self.rows, &mut self.spare);
        if stage == b"xargs sort" { self.apply(b"sort") } else { Ok(()) }
    }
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
            let text = match contents(source, name) {
                Ok(text) => text,
                Err(message) => return print(message),
            };
            let Some(out) = slots.next() else {
                return print(b"error: too many files\r\n");
            };
            *out = text;
        }
        if slots.len() == capacity {
            return print(b"usage: cat|sort NAME [NAME ...]\r\n");
        }
    }
    let count = capacity.saturating_sub(slots.len());
    let mut spare: [&[u8]; 32] = [&[]; 32];
    let mut work = Work {
        rows: &mut storage,
        count,
        spare: &mut spare,
        free: &mut *root.pipeline,
        scratch: &mut [0; TEXT_BYTES],
        separator: None,
        counted: false,
    };
    // Run the whole pipeline before printing even the first record.
    for stage in (op == b"sort").then_some(&b"sort"[..]).into_iter().chain(stages) {
        let result = if stage == b"xargs" || stage.starts_with(b"xargs ") {
            work.expand(source, stage)
        } else {
            work.apply(stage)
        };
        if let Err(message) = result {
            return print(message);
        }
    }
    let separator = work.separator;
    let rows = work.rows.get(..work.count).unwrap_or_default();
    if destination.is_none() && separator.is_none() {
        for row in rows {
            print(row);
            print(b"\r\n");
        }
        return;
    }
    if rows.is_empty() || (destination.is_some() && matches!(rows, [row] if row.is_empty())) {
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

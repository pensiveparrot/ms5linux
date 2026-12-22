//! Bounded filters over a mounted file table, with optional single-record output.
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
    let mut kept = 0usize;
    for i in 0..rows.len() {
        let row = *rows.get(i)?;
        let matches = if exact {
            row == pattern
        } else {
            row.windows(pattern.len()).any(|w| w == pattern)
        };
        if matches != invert {
            *rows.get_mut(kept)? = row;
            kept = kept.checked_add(1)?;
        }
    }
    Some(kept)
}

// Count one logical LF per row, independent of the console's CRLF encoding.
fn count<'a>(rows: &[&[u8]], mode: &[u8], digits: &'a mut [u8; 4]) -> Option<&'a [u8]> {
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
    // At most 32 * (240 + 1) bytes.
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

// Move only references. Equal keys keep their original relative order.
fn sort(rows: &mut [&[u8]], args: Option<&[u8]>) -> Option<usize> {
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
    for i in 1..rows.len() {
        let mut end = i.checked_add(1)?;
        while end > 1 {
            let [a, b] = rows.get_mut(..end)?.last_chunk_mut::<2>()?;
            let order = compare(a, b, numbers);
            let ordered = if reverse {
                !order.is_lt()
            } else {
                !order.is_gt()
            };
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
        if last.is_none_or(|prev| !compare(prev, row, numbers).is_eq()) {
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
        b"grep" => {
            let n = grep(rows, args?)?;
            rows.get_mut(..n)
        }
        b"cut" => {
            let cut = Cut::parse(args?)?;
            for row in rows.iter_mut() {
                *row = cut.select(row)?;
            }
            Some(rows)
        }
        b"sort" => {
            let n = sort(rows, args)?;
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
            let mut digits = [0; 2];
            let count = decimal(n, &mut digits).ok_or(USAGE)?;
            let mut buffer = [0; TEXT_BYTES];
            let mut bytes = buffer.iter_mut();
            for &byte in count.iter().chain(b" ").chain(row) {
                *bytes.next().ok_or(&b"error: too long\r\n"[..])? = byte;
            }
            let len = TEXT_BYTES.saturating_sub(bytes.len());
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
    let mut free = &mut *root.pipeline;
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
    let n = capacity.saturating_sub(slots.len());
    let Some(mut rows) = storage.get_mut(..n) else {
        return;
    };
    // Validate the whole pipeline before emitting even the first record.
    let initial = (op == b"sort").then_some(&b"sort"[..]);
    let mut separator = None;
    let mut digits = [0; 4];
    let mut counted;
    let mut pipeline = initial.into_iter().chain(stages);
    while let Some(stage) = pipeline.next() {
        if separator.is_some() {
            return print(b"error: paste must be last\r\n");
        }
        if stage == b"uniq" || stage.starts_with(b"uniq ") {
            let n = match uniq(rows, stage, &mut free) {
                Ok(n) => n,
                Err(message) => return print(message),
            };
            let Some(result) = rows.get_mut(..n) else {
                return;
            };
            rows = result;
            continue;
        }
        if let Some(args) = stage.strip_prefix(b"awk ") {
            match awk::apply(args, rows, &mut free) {
                Ok(Some(value)) => {
                    storage[0] = value;
                    rows = &mut storage[..1];
                }
                Ok(None) => {}
                Err(message) => return print(message),
            }
            continue;
        }
        if stage == b"xargs" || stage.starts_with(b"xargs ") {
            // A single input row can expand into several output rows.
            let mut expanded: [&[u8]; 32] = [&[]; 32];
            let n = match expand(source, rows, stage, &mut expanded, &mut free) {
                Ok(n) => n,
                Err(message) => return print(message),
            };
            storage = expanded;
            let Some(result) = storage.get_mut(..n) else {
                return;
            };
            rows = result;
            if stage == b"xargs sort" && sort(rows, None).is_none() {
                return print(USAGE);
            }
            continue;
        }
        if let Some(expr) = stage.strip_prefix(b"sed s") {
            let (body, global) = match expr.strip_suffix(b"g") {
                Some(body) => (body, true),
                None => (expr, false),
            };
            let Some(edit) = Substitution::parse(body, global) else {
                return print(b"usage: sed s/old/new/[g]\r\n");
            };
            // Only changed rows need backing storage. Preserve earlier slices
            // while later filters reorder or narrow them.
            let mut buffer = [0u8; TEXT_BYTES];
            for row in rows.iter_mut() {
                let n = match edit.apply(row, &mut buffer) {
                    Ok(Some(n)) => n,
                    Ok(None) => continue,
                    Err(message) => return print(message),
                };
                let Some(value) = buffer.get(..n) else { return };
                if value == *row {
                    continue;
                }
                *row = match save_row(&mut free, value) {
                    Ok(saved) => saved,
                    Err(message) => return print(message),
                };
            }
            continue;
        }
        if let Some(mode) = stage.strip_prefix(b"wc ") {
            if pipeline.next().is_some() {
                return print(b"error: wc must be last\r\n");
            }
            let Some(value) = count(rows, mode, &mut digits) else {
                return print(USAGE);
            };
            counted = [value];
            rows = &mut counted;
            break;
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

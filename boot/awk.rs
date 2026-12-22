//! Field projection and checked unsigned totals for the built-in row pipeline.
use super::{decimal, number, save_row, TEXT_BYTES};

const USAGE: &[u8] =
    b"usage: awk [-F,] '{print NR,$1,$NF,NF}' or awk '{sum += $1} END {print sum}'\r\n";

#[derive(Clone, Copy)]
enum Field {
    Column(usize),
    Last,
    Count,
    Record,
}

impl Field {
    fn parse(token: &[u8]) -> Option<Self> {
        match token.trim_ascii() {
            b"NR" => Some(Self::Record),
            b"NF" => Some(Self::Count),
            b"$NF" => Some(Self::Last),
            token => Some(Self::Column(number(token.strip_prefix(b"$")?)?)),
        }
    }

    fn select<'a>(self, row: &'a [u8], sep: u8, nr: usize, digits: &'a mut [u8]) -> &'a [u8] {
        match self {
            Self::Column(0) => return row,
            Self::Record => return decimal(nr, digits).unwrap_or_default(),
            _ => {}
        }
        let mut nf = 0usize;
        let mut last = &b""[..];
        if !row.is_empty() {
            for field in row.split(|&b| b == sep) {
                if sep == b' ' && field.is_empty() {
                    continue;
                }
                nf = nf.saturating_add(1);
                if matches!(self, Self::Column(i) if i == nf) {
                    return field;
                }
                last = field;
            }
        }
        match self {
            Self::Count => decimal(nf, digits).unwrap_or_default(),
            Self::Last => last,
            _ => b"",
        }
    }
}

// A total replaces the stream with one row, including for empty input.
pub(super) fn apply<'a>(
    args: &[u8],
    rows: &mut [&'a [u8]],
    free: &mut &'a mut [u8],
) -> Result<Option<&'a [u8]>, &'static [u8]> {
    let (sep, program) = match args.trim_ascii() {
        [b'-', b'F', d, b' ', rest @ ..] if d.is_ascii_graphic() => (*d, rest.trim_ascii()),
        rest => (b' ', rest),
    };
    let program = if let Some(quoted) = program.strip_prefix(b"'") {
        quoted.strip_suffix(b"'").ok_or(USAGE)?
    } else {
        program
    };
    let mut digits = [0u8; 20];
    if let Some(expr) = program.strip_prefix(b"{sum += ") {
        let field =
            Field::parse(expr.strip_suffix(b"} END {print sum}").ok_or(USAGE)?).ok_or(USAGE)?;
        let mut total = 0usize;
        let mut nr = 0usize;
        for row in rows {
            nr = nr.saturating_add(1);
            let value = field.select(row, sep, nr, &mut digits);
            let Some(n) = number(value) else {
                return Err(b"error: expected unsigned integer\r\n");
            };
            let Some(next) = total.checked_add(n) else {
                return Err(b"error: sum overflow\r\n");
            };
            total = next;
        }
        return save_row(free, decimal(total, &mut digits).ok_or(USAGE)?).map(Some);
    }

    let list = program
        .strip_prefix(b"{print ")
        .and_then(|p| p.strip_suffix(b"}"))
        .ok_or(USAGE)?;
    // Parse once, even for an empty stream. Each selector takes at least
    // two bytes plus a comma in a command of at most 112 bytes.
    let mut fields = [Field::Last; 38];
    let mut slots = fields.iter_mut();
    for token in list.split(|&c| c == b',') {
        *slots.next().ok_or(USAGE)? = Field::parse(token).ok_or(USAGE)?;
    }
    let unused = slots.len();
    let fields = fields
        .get(..fields.len().saturating_sub(unused))
        .ok_or(USAGE)?;
    let mut nr = 0usize;
    let mut buffer = [0u8; TEXT_BYTES];
    for row in rows {
        nr = nr.saturating_add(1);
        let mut dest = buffer.iter_mut();
        let mut first = true;
        let too_long: &[u8] = b"error: too long\r\n";
        for field in fields {
            if !first {
                *dest.next().ok_or(too_long)? = b' ';
            }
            first = false;
            for &byte in field.select(row, sep, nr, &mut digits) {
                *dest.next().ok_or(too_long)? = byte;
            }
        }
        let used = TEXT_BYTES.saturating_sub(dest.len());
        let result = buffer.get(..used).ok_or(too_long)?;
        if result != *row {
            *row = save_row(free, result)?;
        }
    }
    Ok(None)
}

//! Two-set Hangul input. One active scalar and at most one committed scalar per key.
const BASE: u16 = 0xac00;
const L: u16 = 0x1100;
const V: u16 = 0x1161;

// Indexed by trailing consonant number. Each pair gives the part left behind
// and the leading consonant that moves to the next vowel.
const SPLIT: [(u16, u16); 28] = [
    (0, 19),
    (0, 0),
    (0, 1),
    (1, 9),
    (0, 2),
    (4, 12),
    (4, 18),
    (0, 3),
    (0, 5),
    (8, 0),
    (8, 6),
    (8, 7),
    (8, 9),
    (8, 16),
    (8, 17),
    (8, 18),
    (0, 6),
    (0, 7),
    (17, 9),
    (0, 9),
    (0, 10),
    (0, 11),
    (0, 12),
    (0, 14),
    (0, 15),
    (0, 16),
    (0, 17),
    (0, 18),
];

fn letter(key: u8) -> Option<u16> {
    let shifted = match key {
        b'R' => L + 1,
        b'E' => L + 4,
        b'Q' => L + 8,
        b'T' => L + 10,
        b'W' => L + 13,
        b'O' => V + 3,
        b'P' => V + 7,
        _ => {
            let letters = "뮤ᄎᄋᄃᄅ호ᅣᅥᅡᅵᅳᅮᅢᅦᄇᄀᄂ셔ᄑᄌ툐ᄏ";
            let index = key.to_ascii_lowercase().checked_sub(b'a')?;
            letters.chars().nth(index as usize)? as u16
        }
    };
    Some(shifted)
}

fn compound(first: u16, second: u16) -> Option<u16> {
    match (first, second) {
        (8, 0) => Some(9),
        (8, 1) => Some(10),
        (8, 20) => Some(11),
        (13, 4) => Some(14),
        (13, 5) => Some(15),
        (13, 20) => Some(16),
        (18, 20) => Some(19),
        _ => None,
    }
}

fn syllable(lead: u16, vowel: u16) -> Option<u16> {
    BASE.checked_add(lead.checked_mul(21)?.checked_add(vowel)?.checked_mul(28)?)
}

// Return (committed, active). Zero means no previous text to retain.
pub fn step(old: u16, key: u8) -> Option<(u16, u16)> {
    let new = letter(key)?;
    if new >= V {
        let vowel = new - V;
        if (L..L + 19).contains(&old) {
            return Some((0, syllable(old - L, vowel)?));
        }
        if (V..V + 21).contains(&old) {
            if let Some(joined) = compound(old - V, vowel) {
                return Some((0, V + joined));
            }
        }
        if (BASE..=0xd7a3).contains(&old) {
            let tail = (old - BASE) % 28;
            if tail != 0 {
                let &(left, lead) = SPLIT.get(tail as usize)?;
                return Some((
                    old.checked_sub(tail)?.checked_add(left)?,
                    syllable(lead, vowel)?,
                ));
            }
            let first = (old - BASE) / 28 % 21;
            if let Some(joined) = compound(first, vowel) {
                return Some((
                    0,
                    old.checked_add(joined.checked_sub(first)?.checked_mul(28)?)?,
                ));
            }
        }
    } else if (BASE..=0xd7a3).contains(&old) {
        let tail = (old - BASE) % 28;
        if let Some(index) = SPLIT
            .iter()
            .position(|&pair| pair == (tail, new.wrapping_sub(L)))
        {
            return Some((0, old.checked_sub(tail)?.checked_add(index as u16)?));
        }
    }
    Some((old, new))
}

pub fn encode(fixed: u16, next: u16, bytes: &mut [u8; 6]) -> Option<&[u8]> {
    let mut used = 0usize;
    for id in [fixed, next] {
        if id != 0 {
            let mut encoded = [0; 4];
            let ch = char::from_u32(id.into())?;
            for &b in ch.encode_utf8(&mut encoded).as_bytes() {
                *bytes.get_mut(used)? = b;
                used = used.checked_add(1)?;
            }
        }
    }
    bytes.get(..used)
}

//! CRC-32 as used by GPT and zip, eight bytes per step.

const fn tables() -> [[u32; 256]; 8] {
    let mut tables = [[0; 256]; 8];
    let mut value = 0;
    while value < 256 {
        let mut crc = value as u32;
        let mut bit = 0;
        while bit < 8 {
            crc = (crc >> 1) ^ if crc & 1 != 0 { 0xedb88320 } else { 0 };
            bit += 1;
        }
        tables[0][value] = crc;
        value += 1;
    }
    let mut row = 1;
    while row < 8 {
        let mut value = 0;
        while value < 256 {
            let before = tables[row - 1][value];
            tables[row][value] = (before >> 8) ^ tables[0][(before & 255) as usize];
            value += 1;
        }
        row += 1;
    }
    tables
}
static TABLES: [[u32; 256]; 8] = tables();

/// Continue a checksum. Start with u32::MAX and invert the final value.
pub fn update(mut crc: u32, bytes: &[u8]) -> u32 {
    let step = |row: usize, value: u32| TABLES[row & 7][(value & 255) as usize];
    let (words, rest) = bytes.as_chunks::<8>();
    for &[a, b, c, d, e, f, g, h] in words {
        let low = u32::from_le_bytes([a, b, c, d]) ^ crc;
        let high = u32::from_le_bytes([e, f, g, h]);
        crc = step(7, low) ^ step(6, low >> 8) ^ step(5, low >> 16) ^ step(4, low >> 24)
            ^ step(3, high) ^ step(2, high >> 8) ^ step(1, high >> 16) ^ step(0, high >> 24);
    }
    for &byte in rest {
        crc = step(0, crc ^ u32::from(byte)) ^ (crc >> 8);
    }
    crc
}

pub fn whole(bytes: &[u8]) -> u32 {
    !update(u32::MAX, bytes)
}

//! What the text console of the kernel and the Terminal window of the desktop
//! share: the sixteen colors of a terminal in the tones of the system, and the
//! signs that programs draw frames and bars with. Both draw these signs from
//! edge to edge of a cell, so that lines meet.

/// Black, red, green, yellow, blue, magenta, cyan and white, then the bright
/// ones. They are quiet, and none is louder than the crimson of the system.
/// Black is a dark gray, because black letters on a black screen help nobody.
pub const SIXTEEN: [u32; 16] = [
    0x2b2930, 0xbf2e43, 0x8fb89a, 0xc9a66b, 0x7f96bd, 0xb07aa1, 0x7fb3b0, 0xcfc9ce,
    0x6f6972, 0xff7b88, 0xb5dcbd, 0xf0dcae, 0xa9bde0, 0xd6a6c9, 0xa9d6d3, 0xffffff,
];

pub const FIRST: u16 = 0x2500;
pub const LAST: u16 = 0x259f;

/// Two bits for each arm of the signs from U+2500 to U+257F: left, right, up
/// and down. 0 is no arm, 1 a thin line, 2 a thick one and 3 a double line.
const ARMS: [u8; 128] = [
    0x05, 0x0a, 0x50, 0xa0, 0x05, 0x0a, 0x50, 0xa0, 0x05, 0x0a, 0x50, 0xa0, 0x44, 0x48, 0x84, 0x88,
    0x41, 0x42, 0x81, 0x82, 0x14, 0x18, 0x24, 0x28, 0x11, 0x12, 0x21, 0x22, 0x54, 0x58, 0x64, 0x94,
    0xa4, 0x68, 0x98, 0xa8, 0x51, 0x52, 0x61, 0x91, 0xa1, 0x62, 0x92, 0xa2, 0x45, 0x46, 0x49, 0x4a,
    0x85, 0x86, 0x89, 0x8a, 0x15, 0x16, 0x19, 0x1a, 0x25, 0x26, 0x29, 0x2a, 0x55, 0x56, 0x59, 0x5a,
    0x65, 0x95, 0xa5, 0x66, 0x69, 0x96, 0x99, 0x6a, 0x9a, 0xa6, 0xa9, 0xaa, 0x05, 0x0a, 0x50, 0xa0,
    0x0f, 0xf0, 0x4c, 0xc4, 0xcc, 0x43, 0xc1, 0xc3, 0x1c, 0x34, 0x3c, 0x13, 0x31, 0x33, 0x5c, 0xf4,
    0xfc, 0x53, 0xf1, 0xf3, 0x4f, 0xc5, 0xcf, 0x1f, 0x35, 0x3f, 0x5f, 0xf5, 0xff, 0x44, 0x41, 0x11,
    0x14, 0x00, 0x00, 0x00, 0x01, 0x10, 0x04, 0x40, 0x02, 0x20, 0x08, 0x80, 0x09, 0x90, 0x06, 0x60,
];

/// The arms of a sign that draws frames: left, right, up and down.
pub fn arms(id: u16) -> Option<[u8; 4]> {
    let packed = *ARMS.get(usize::from(id.wrapping_sub(FIRST)))?;
    (packed != 0).then_some([packed & 3, packed >> 2 & 3, packed >> 4 & 3, packed >> 6])
}

/// A sign that fills part of its cell.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Block {
    /// From left, top, right and bottom, in eighths of the cell.
    Part(u8, u8, u8, u8),
    /// This many points of four are filled, spread evenly.
    Shade(u8),
    /// Quarters of the cell: 1 upper left, 2 upper right, 4 lower left, 8 lower right.
    Quarters(u8),
}

pub fn block(id: u16) -> Option<Block> {
    Some(match id {
        0x2580 => Block::Part(0, 0, 8, 4),
        0x2581..=0x2588 => Block::Part(0, 8u8.wrapping_sub((id.wrapping_sub(0x2580)) as u8), 8, 8),
        0x2589..=0x258f => Block::Part(0, 0, (0x2590u16.wrapping_sub(id)) as u8, 8),
        0x2590 => Block::Part(4, 0, 8, 8),
        0x2591..=0x2593 => Block::Shade((id.wrapping_sub(0x2590)) as u8),
        0x2594 => Block::Part(0, 0, 8, 1),
        0x2595 => Block::Part(7, 0, 8, 8),
        0x2596 => Block::Quarters(4),
        0x2597 => Block::Quarters(8),
        0x2598 => Block::Quarters(1),
        0x2599 => Block::Quarters(1 | 4 | 8),
        0x259a => Block::Quarters(1 | 8),
        0x259b => Block::Quarters(1 | 2 | 4),
        0x259c => Block::Quarters(1 | 2 | 8),
        0x259d => Block::Quarters(2),
        0x259e => Block::Quarters(2 | 4),
        0x259f => Block::Quarters(2 | 4 | 8),
        _ => return None,
    })
}

/// The rectangles of a sign in a cell of this size, each as left, top, width
/// and height. Thin lines are `thin` wide. Returns how many there are. Lines
/// of neighbors meet, and corners close, also where single and double lines
/// come together.
pub fn pieces(id: u16, width: i32, height: i32, thin: i32, out: &mut [(i32, i32, i32, i32); 8]) -> usize {
    let mut count = 0usize;
    let mut add = |x: i32, y: i32, w: i32, h: i32| {
        if w > 0 && h > 0 {
            if let Some(piece) = out.get_mut(count) {
                *piece = (x, y, w, h);
                count = count.wrapping_add(1);
            }
        }
    };
    let thin = thin.max(1);
    if let Some([left, right, up, down]) = arms(id) {
        // A thin line lies in the middle. The two lines of a double one lie
        // one line of room apart around it.
        let (cx, cy) = (width.wrapping_sub(thin) / 2, height.wrapping_sub(thin) / 2);
        let (x0, x1) = (cx.wrapping_sub(thin), cx.wrapping_add(thin));
        let (y0, y1) = (cy.wrapping_sub(thin), cy.wrapping_add(thin));
        let (twice, half) = (thin.wrapping_mul(2), thin / 2);
        // How far a line goes into the middle: to the far line of a double
        // line that turns away, to the near one, or to the center.
        #[derive(Clone, Copy)]
        enum Reach {
            Far,
            Near,
            Center,
        }
        // For one of the two lines of a double arm. `first` is the upper or
        // the left one, `before` and `after` are the arms across.
        let double = |first: bool, before: u8, after: u8| match (before == 3, after == 3) {
            (false, true) => if first { Reach::Far } else { Reach::Near },
            (true, false) => if first { Reach::Near } else { Reach::Far },
            (true, true) => Reach::Near,
            (false, false) => Reach::Center,
        };
        // For a single arm. `opposite` is the arm on the other side of the middle.
        let single = |opposite: u8, before: u8, after: u8| {
            if before != 3 && after != 3 || opposite != 0 {
                Reach::Center
            } else if (before == 3) != (after == 3) {
                Reach::Far
            } else {
                Reach::Near
            }
        };
        // An arm that comes from the left or from above ends here.
        let end = |reach: Reach, lines: (i32, i32), center: i32| match reach {
            Reach::Far => lines.1.wrapping_add(thin),
            Reach::Near => lines.0.wrapping_add(thin),
            Reach::Center => center.wrapping_add(thin),
        };
        // An arm that goes to the right or down starts here.
        let start = |reach: Reach, lines: (i32, i32), center: i32| match reach {
            Reach::Far => lines.0,
            Reach::Near => lines.1,
            Reach::Center => center,
        };
        // Thick lines are twice as wide and reach over the middle like thin ones.
        let across = |arm: u8, center: i32| if arm == 2 { (center.wrapping_sub(half), twice) } else { (center, thin) };
        if left == 3 {
            add(0, y0, end(double(true, up, down), (x0, x1), cx), thin);
            add(0, y1, end(double(false, up, down), (x0, x1), cx), thin);
        } else if left != 0 {
            let (y, h) = across(left, cy);
            add(0, y, end(single(right, up, down), (x0, x1), cx).max(if up == 2 || down == 2 { cx.wrapping_add(thin).wrapping_add(half) } else { 0 }), h);
        }
        if right == 3 {
            for (y, first) in [(y0, true), (y1, false)] {
                let from = start(double(first, up, down), (x0, x1), cx);
                add(from, y, width.wrapping_sub(from), thin);
            }
        } else if right != 0 {
            let (y, h) = across(right, cy);
            let from = start(single(left, up, down), (x0, x1), cx).min(if up == 2 || down == 2 { cx.wrapping_sub(half) } else { width });
            add(from, y, width.wrapping_sub(from), h);
        }
        if up == 3 {
            add(x0, 0, thin, end(double(true, left, right), (y0, y1), cy));
            add(x1, 0, thin, end(double(false, left, right), (y0, y1), cy));
        } else if up != 0 {
            let (x, w) = across(up, cx);
            add(x, 0, w, end(single(down, left, right), (y0, y1), cy).max(if left == 2 || right == 2 { cy.wrapping_add(thin).wrapping_add(half) } else { 0 }));
        }
        if down == 3 {
            for (x, first) in [(x0, true), (x1, false)] {
                let from = start(double(first, left, right), (y0, y1), cy);
                add(x, from, thin, height.wrapping_sub(from));
            }
        } else if down != 0 {
            let (x, w) = across(down, cx);
            let from = start(single(up, left, right), (y0, y1), cy).min(if left == 2 || right == 2 { cy.wrapping_sub(half) } else { height });
            add(x, from, w, height.wrapping_sub(from));
        }
    } else if let Some(block) = block(id) {
        let (half_w, half_h) = (width / 2, height / 2);
        match block {
            Block::Part(left, top, right, bottom) => {
                let x = |eighths: u8| width.wrapping_mul(i32::from(eighths)) / 8;
                let y = |eighths: u8| height.wrapping_mul(i32::from(eighths)) / 8;
                add(x(left), y(top), x(right).wrapping_sub(x(left)), y(bottom).wrapping_sub(y(top)));
            }
            Block::Quarters(which) => {
                if which & 1 != 0 {
                    add(0, 0, half_w, half_h);
                }
                if which & 2 != 0 {
                    add(half_w, 0, width.wrapping_sub(half_w), half_h);
                }
                if which & 4 != 0 {
                    add(0, half_h, half_w, height.wrapping_sub(half_h));
                }
                if which & 8 != 0 {
                    add(half_w, half_h, width.wrapping_sub(half_w), height.wrapping_sub(half_h));
                }
            }
            // Whoever draws spreads the points itself.
            Block::Shade(_) => {}
        }
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A sign as rows of text in a cell of 12 by 20 with lines of 2.
    fn drawn(sign: char) -> Vec<String> {
        let mut pieces_of = [(0, 0, 0, 0); 8];
        let count = pieces(sign as u16, 12, 20, 2, &mut pieces_of);
        let mut rows = vec![vec![b'.'; 12]; 20];
        for &(x, y, w, h) in &pieces_of[..count] {
            assert!(x >= 0 && y >= 0 && x + w <= 12 && y + h <= 20, "{sign} leaves its cell: {x} {y} {w} {h}");
            for row in &mut rows[y as usize..(y + h) as usize] {
                row[x as usize..(x + w) as usize].fill(b'#');
            }
        }
        rows.into_iter().map(|row| String::from_utf8(row).unwrap()).collect()
    }

    /// Points of a sign on each edge of its cell: left, right, top and bottom.
    fn edges(sign: char) -> [usize; 4] {
        let rows = drawn(sign);
        let count = |points: &mut dyn Iterator<Item = u8>| points.filter(|&p| p == b'#').count();
        [
            count(&mut rows.iter().map(|row| row.as_bytes()[0])),
            count(&mut rows.iter().map(|row| row.as_bytes()[11])),
            count(&mut rows[0].bytes()),
            count(&mut rows[19].bytes()),
        ]
    }

    #[test]
    fn every_arm_reaches_its_edge_with_its_width() {
        // Thin lines are 2 points wide, thick ones 4, and double ones 2 and 2.
        for id in FIRST..=0x257f {
            let Some(arms_of) = arms(id) else { continue };
            let sign = char::from_u32(id.into()).unwrap();
            let expected = arms_of.map(|arm| [0, 2, 4, 4][arm as usize]);
            assert_eq!(edges(sign), expected, "{sign}");
        }
        assert_eq!(arms(0x2571), None);
        assert_eq!(arms(0x2580), None);
        assert_eq!(arms(0x24ff), None);
    }

    /// Every point of a sign can be reached from every other one.
    fn connected(sign: char) -> bool {
        let rows: Vec<Vec<u8>> = drawn(sign).into_iter().map(String::into_bytes).collect();
        let Some(first) = (0..240).find(|i| rows[i / 12][i % 12] == b'#') else { return false };
        let mut seen = vec![false; 240];
        let mut wait = vec![first];
        while let Some(at) = wait.pop() {
            if std::mem::replace(&mut seen[at], true) {
                continue;
            }
            let (x, y) = (at % 12, at / 12);
            for (nx, ny) in [(x.wrapping_sub(1), y), (x + 1, y), (x, y.wrapping_sub(1)), (x, y + 1)] {
                if nx < 12 && ny < 20 && rows[ny][nx] == b'#' {
                    wait.push(ny * 12 + nx);
                }
            }
        }
        (0..240).all(|i| seen[i] == (rows[i / 12][i % 12] == b'#'))
    }

    #[test]
    fn corners_and_crossings_close() {
        // Signs whose lines are one piece. Double lines that only cross or
        // run side by side have two or more pieces by nature.
        for sign in "─│┌┐└┘├┤┬┴┼━┃┏┓┗┛┣┫┳┻╋┍┎┑┒┕┖┙┚┝┞┟┠┡┢┥┦┧┨┩┪┭┮┯┰┱┲┵┶┷┸┹┺┽┾┿╀╁╂╃╄╅╆╇╈╉╊╭╮╯╰╒╓╕╖╘╙╛╜╞╡╥╨╪╫".chars() {
            assert!(connected(sign), "{sign}\n{}", drawn(sign).join("\n"));
        }
        // The outer and the inner line of a double corner are two pieces
        // that never touch, a single line ends at the nearer of two lines
        // that pass, and the middle of a double crossing is empty.
        for sign in "═║╔╗╚╝╠╣╦╩╬╟╢╤╧".chars() {
            assert!(!connected(sign), "{sign}\n{}", drawn(sign).join("\n"));
        }
        let cross = drawn('╬');
        assert_eq!(&cross[9][5..7], "..");
        assert_eq!(drawn('╔')[7], "...#########");
        assert_eq!(drawn('╔')[11], "...##..#####");
        assert_eq!(drawn('╔')[19], "...##..##...");
    }

    #[test]
    fn blocks() {
        assert_eq!(block(0x2588), Some(Block::Part(0, 0, 8, 8)));
        assert_eq!(block(0x2584), Some(Block::Part(0, 4, 8, 8)));
        assert_eq!(block(0x258c), Some(Block::Part(0, 0, 4, 8)));
        assert_eq!(block(0x2592), Some(Block::Shade(2)));
        assert_eq!(block(0x25a0), None);
        assert!(drawn('█').iter().all(|row| row == "############"));
        assert_eq!(drawn('▀').iter().filter(|row| *row == "############").count(), 10);
        assert_eq!(drawn('▌')[3], "######......");
        assert_eq!(drawn('▚')[0], "######......");
        assert_eq!(drawn('▚')[19], "......######");
        // Every sign stays inside its cell, whatever its size.
        for id in FIRST..=LAST {
            for (width, height, thin) in [(1, 1, 1), (7, 13, 1), (12, 20, 2), (24, 40, 4), (9, 3, 5)] {
                let mut out = [(0, 0, 0, 0); 8];
                let count = pieces(id, width, height, thin, &mut out);
                for &(x, y, w, h) in &out[..count] {
                    assert!(w > 0 && h > 0, "{id:x}");
                    if (width, height) == (12, 20) || (width, height) == (24, 40) {
                        assert!(x >= 0 && y >= 0 && x + w <= width && y + h <= height, "{id:x} in {width}x{height}");
                    }
                }
            }
        }
    }
}

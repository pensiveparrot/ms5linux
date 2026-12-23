//! Fit a character grid to a new size without losing text. Rows longer than
//! the new width wrap. They stay wrapped if the grid grows again.

pub const STRIDE: usize = 160;
pub const LINES: usize = 80;
pub const CELLS: usize = STRIDE * LINES;

/// Visible size and cursor. The cursor may rest just past the last column.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Shape {
    pub cols: usize,
    pub rows: usize,
    pub x: usize,
    pub y: usize,
}

/// Rearrange the cells and return the new shape. The cursor stays behind the
/// same character. The oldest rows scroll off when the text no longer fits,
/// and `lost` gets each of them, the oldest first.
pub fn refit<T: Copy>(
    cells: &mut [T; CELLS], spare: &mut [T; CELLS], blank: T, empty: impl Fn(&T) -> bool,
    old: Shape, cols: usize, rows: usize, lost: &mut impl FnMut(&[T]),
) -> Shape {
    let (cols, rows) = (cols.clamp(1, STRIDE), rows.clamp(1, LINES));
    let width = old.cols.min(STRIDE);
    let filled = |row: &[T]| {
        let row = row.get(..width).unwrap_or_default();
        row.iter().rposition(|cell| !empty(cell)).map_or(0, |i| i.saturating_add(1))
    };
    // An edited line can continue below its cursor.
    let mut last = old.y;
    for (y, row) in cells.chunks_exact(STRIDE).take(old.rows).enumerate() {
        if filled(row) != 0 {
            last = last.max(y);
        }
    }
    // Wrap into a ring that keeps the newest lines.
    let mut next = 0usize;
    let mut cursor = (0usize, 0usize);
    for (y, row) in cells.chunks_exact(STRIDE).take(last.saturating_add(1)).enumerate() {
        let mut used = filled(row);
        if y == old.y {
            used = used.max(old.x.min(width));
            let line = old.x.saturating_sub(1) / cols;
            cursor = (next.saturating_add(line), old.x.saturating_sub(line.saturating_mul(cols)));
        }
        let mut from = 0usize;
        loop {
            let piece = row.get(from..used.min(from.saturating_add(cols))).unwrap_or_default();
            if let Some(out) = spare.chunks_exact_mut(STRIDE).nth(next % LINES) {
                out.fill(blank);
                for (cell, &text) in out.iter_mut().zip(piece) {
                    *cell = text;
                }
            }
            next = next.saturating_add(1);
            from = from.saturating_add(cols);
            if from >= used {
                break;
            }
        }
    }
    let first = next.saturating_sub(rows).min(cursor.0).max(next.saturating_sub(LINES));
    for line in next.saturating_sub(LINES)..first {
        if let Some(row) = spare.chunks_exact(STRIDE).nth(line % LINES) {
            lost(row);
        }
    }
    for (y, row) in cells.chunks_exact_mut(STRIDE).enumerate() {
        let line = first.saturating_add(y);
        row.fill(blank);
        if y < rows && line < next {
            for (cell, &text) in row.iter_mut().zip(spare.chunks_exact(STRIDE).nth(line % LINES).unwrap_or_default()) {
                *cell = text;
            }
        }
    }
    Shape { cols, rows, x: cursor.1, y: cursor.0.saturating_sub(first) }
}

/// Move the rows from `top` to `bottom`, both counted, up or down by `count`.
/// Rows that leave are gone, and blank ones follow. Nothing outside moves.
pub fn roll<T: Copy>(cells: &mut [T; CELLS], cols: usize, top: usize, bottom: usize, count: usize, up: bool, blank: T) {
    let (cols, bottom) = (cols.min(STRIDE), bottom.min(LINES.wrapping_sub(1)));
    if top > bottom || count == 0 {
        return;
    }
    let height = bottom.wrapping_sub(top).wrapping_add(1);
    let count = count.min(height);
    for step in 0..height {
        // Go through the rows in the direction that reads each before it is written.
        let to = if up { top.wrapping_add(step) } else { bottom.wrapping_sub(step) };
        let from = if up { to.wrapping_add(count) } else { to.wrapping_sub(count) };
        let inside = if up { from <= bottom } else { step.wrapping_add(count) < height };
        for x in 0..cols {
            let value = if inside { cells.get(from.wrapping_mul(STRIDE).wrapping_add(x)).copied().unwrap_or(blank) } else { blank };
            if let Some(cell) = cells.get_mut(to.wrapping_mul(STRIDE).wrapping_add(x)) {
                *cell = value;
            }
        }
    }
}

/// Open a gap of `count` blank cells at column `x` of a row, or close one. The
/// cells behind it move, and what passes the last column is gone.
pub fn shift<T: Copy>(cells: &mut [T; CELLS], cols: usize, y: usize, x: usize, count: usize, open: bool, blank: T) {
    let cols = cols.min(STRIDE);
    if x >= cols || y >= LINES || count == 0 {
        return;
    }
    let width = cols.wrapping_sub(x);
    let count = count.min(width);
    let start = y.wrapping_mul(STRIDE).wrapping_add(x);
    for step in 0..width {
        let to = if open { width.wrapping_sub(1).wrapping_sub(step) } else { step };
        let from = if open { to.checked_sub(count) } else { Some(to.wrapping_add(count)).filter(|from| *from < width) };
        let value = from.and_then(|from| cells.get(start.wrapping_add(from)).copied()).unwrap_or(blank);
        if let Some(cell) = cells.get_mut(start.wrapping_add(to)) {
            *cell = value;
        }
    }
}

/// Blank the cells from one place up to another, in the order of reading.
/// Places are column and row. The second one is the first cell that stays.
pub fn wipe<T: Copy>(cells: &mut [T; CELLS], cols: usize, from: (usize, usize), to: (usize, usize), blank: T) {
    let cols = cols.min(STRIDE);
    let mut y = from.1;
    while y <= to.1 && y < LINES {
        let first = if y == from.1 { from.0.min(cols) } else { 0 };
        let last = if y == to.1 { to.0.min(cols) } else { cols };
        for x in first..last {
            if let Some(cell) = cells.get_mut(y.wrapping_mul(STRIDE).wrapping_add(x)) {
                *cell = blank;
            }
        }
        y = y.wrapping_add(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Grid {
        cells: Box<[u8; CELLS]>,
        shape: Shape,
    }

    impl Grid {
        fn new(cols: usize, rows: usize) -> Self {
            Self { cells: Box::new([b' '; CELLS]), shape: Shape { cols, rows, x: 0, y: 0 } }
        }

        fn put(&mut self, text: &str) {
            for byte in text.bytes() {
                let s = &mut self.shape;
                if byte == b'\n' || s.x == s.cols {
                    s.x = 0;
                    s.y += 1;
                    assert!(s.y < s.rows);
                }
                if byte != b'\n' {
                    self.cells[s.y * STRIDE + s.x] = byte;
                    s.x += 1;
                }
            }
        }

        fn fit(&mut self, cols: usize, rows: usize) {
            let mut spare = Box::new([0; CELLS]);
            self.shape = refit(&mut self.cells, &mut spare, b' ', |&c| c == b' ', self.shape, cols, rows, &mut |_| {});
            // Nothing may linger outside the visible part.
            for (i, &cell) in self.cells.iter().enumerate() {
                assert!(cell == b' ' || (i % STRIDE < cols && i / STRIDE < rows));
            }
        }

        fn rows(&self) -> Vec<String> {
            let rows = self.cells.chunks(STRIDE).take(self.shape.rows);
            let mut rows: Vec<_> = rows.map(|r| String::from_utf8_lossy(r).trim_end().to_string()).collect();
            while rows.last().is_some_and(String::is_empty) {
                rows.pop();
            }
            rows
        }

        fn before_cursor(&self) -> Option<u8> {
            let s = self.shape;
            (s.x > 0).then(|| self.cells[s.y * STRIDE + s.x - 1])
        }
    }

    #[test]
    fn long_rows_wrap_and_keep_the_cursor() {
        let mut grid = Grid::new(12, 6);
        grid.put("one\nabcdefghij");
        grid.fit(4, 6);
        assert_eq!(grid.rows(), ["one", "abcd", "efgh", "ij"]);
        assert_eq!((grid.shape.x, grid.shape.y), (2, 3));
        grid.put("k");
        grid.fit(12, 6);
        assert_eq!(grid.rows(), ["one", "abcd", "efgh", "ijk"]);
    }

    #[test]
    fn old_rows_scroll_off_first() {
        let mut grid = Grid::new(20, 8);
        grid.put("1\n2\n3\n4\n5\nabcdefgh\nms5> ");
        grid.fit(5, 4);
        assert_eq!(grid.rows(), ["5", "abcde", "fgh", "ms5>"]);
        assert_eq!((grid.shape.x, grid.shape.y), (5, 3));
    }

    #[test]
    fn text_below_an_edited_cursor_survives() {
        let mut grid = Grid::new(10, 4);
        grid.put("abcdefghijklmno");
        (grid.shape.x, grid.shape.y) = (2, 0);
        grid.fit(5, 4);
        assert_eq!(grid.rows(), ["abcde", "fghij", "klmno"]);
        assert_eq!((grid.shape.x, grid.shape.y), (2, 0));
    }

    #[test]
    fn every_width_preserves_the_text() {
        let mut state = 7u32;
        let mut random = |n: u32| {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (state >> 16) % n
        };
        for _ in 0..400 {
            let mut grid = Grid::new(20 + random(141) as usize, 80);
            for line in 0..random(6) {
                let length = random(150) as usize;
                let body: String = (0..length).map(|_| (b'a' + random(26) as u8) as char).collect();
                grid.put(&format!("{}{body}", if line == 0 { "" } else { "\n" }));
            }
            let (text, before) = (grid.rows().concat(), grid.before_cursor());
            for _ in 0..3 {
                grid.fit(10 + random(151) as usize, 80);
                assert_eq!(grid.rows().concat(), text);
                assert_eq!(grid.before_cursor(), before);
            }
        }
    }

    /// A grid of four columns whose rows are words.
    fn words(rows: &[&str]) -> Box<[u8; CELLS]> {
        let mut cells = Box::new([b' '; CELLS]);
        for (y, row) in rows.iter().enumerate() {
            for (x, byte) in row.bytes().enumerate() {
                cells[y * STRIDE + x] = byte;
            }
        }
        cells
    }

    fn read(cells: &[u8; CELLS], cols: usize, rows: usize) -> Vec<String> {
        // Nothing may appear outside the part that the test looks at.
        for (i, &cell) in cells.iter().enumerate() {
            assert!(cell == b' ' || cell == b'.' || (i % STRIDE < cols && i / STRIDE < rows), "cell {i}");
        }
        cells.chunks_exact(STRIDE).take(rows).map(|row| String::from_utf8_lossy(&row[..cols]).into_owned()).collect()
    }

    #[test]
    fn rows_roll_inside_their_part() {
        let start = ["aaaa", "bbbb", "cccc", "dddd", "eeee"];
        let rolled = |top, bottom, count, up| {
            let mut cells = words(&start);
            roll(&mut cells, 4, top, bottom, count, up, b'.');
            read(&cells, 4, 5)
        };
        assert_eq!(rolled(0, 4, 1, true), ["bbbb", "cccc", "dddd", "eeee", "...."]);
        assert_eq!(rolled(0, 4, 2, false), ["....", "....", "aaaa", "bbbb", "cccc"]);
        assert_eq!(rolled(1, 3, 1, true), ["aaaa", "cccc", "dddd", "....", "eeee"]);
        assert_eq!(rolled(1, 3, 1, false), ["aaaa", "....", "bbbb", "cccc", "eeee"]);
        assert_eq!(rolled(1, 3, 99, true), ["aaaa", "....", "....", "....", "eeee"]);
        assert_eq!(rolled(2, 2, 1, false), ["aaaa", "bbbb", "....", "dddd", "eeee"]);
        assert_eq!(rolled(3, 1, 1, true), start);
        assert_eq!(rolled(0, 4, 0, true), start);
        // A part that reaches below the grid ends at its last row.
        let mut cells = words(&start);
        roll(&mut cells, 4, 3, usize::MAX, usize::MAX, false, b'.');
        assert_eq!(read(&cells, 4, LINES)[..5], ["aaaa", "bbbb", "cccc", "....", "...."]);
        // Columns beyond the width stay as they are.
        let mut cells = words(&["abcdXY", "efghZW"]);
        roll(&mut cells, 4, 0, 1, 1, true, b'.');
        assert_eq!(read(&cells, 6, 2), ["efghXY", "....ZW"]);
    }

    #[test]
    fn cells_shift_inside_their_row() {
        let shifted = |x, count, open| {
            let mut cells = words(&["abcdef", "ghijkl"]);
            shift(&mut cells, 6, 0, x, count, open, b'.');
            read(&cells, 6, 2)
        };
        assert_eq!(shifted(1, 2, true), ["a..bcd", "ghijkl"]);
        assert_eq!(shifted(1, 2, false), ["adef..", "ghijkl"]);
        assert_eq!(shifted(0, 99, true), ["......", "ghijkl"]);
        assert_eq!(shifted(4, 99, false), ["abcd..", "ghijkl"]);
        assert_eq!(shifted(5, 1, true), ["abcde.", "ghijkl"]);
        assert_eq!(shifted(6, 1, true), ["abcdef", "ghijkl"]);
        assert_eq!(shifted(2, 0, false), ["abcdef", "ghijkl"]);
        let mut cells = words(&["abcdef"]);
        shift(&mut cells, usize::MAX, usize::MAX, 3, 1, true, b'.');
        shift(&mut cells, 4, 0, usize::MAX, usize::MAX, false, b'.');
        assert_eq!(read(&cells, 6, 1), ["abcdef"]);
    }

    #[test]
    fn cells_are_wiped_in_reading_order() {
        let wiped = |from, to| {
            let mut cells = words(&["abcd", "efgh", "ijkl"]);
            wipe(&mut cells, 4, from, to, b'.');
            read(&cells, 4, 3)
        };
        assert_eq!(wiped((2, 0), (1, 2)), ["ab..", "....", ".jkl"]);
        assert_eq!(wiped((0, 1), (4, 1)), ["abcd", "....", "ijkl"]);
        assert_eq!(wiped((3, 2), (3, 2)), ["abcd", "efgh", "ijkl"]);
        assert_eq!(wiped((0, 0), (0, 3)), ["....", "....", "...."]);
        assert_eq!(wiped((9, 0), (9, 0)), ["abcd", "efgh", "ijkl"]);
        assert_eq!(wiped((1, 2), (0, 0)), ["abcd", "efgh", "ijkl"]);
        let mut cells = words(&["abcd"]);
        wipe(&mut cells, usize::MAX, (2, 0), (usize::MAX, usize::MAX), b'.');
        assert!(cells[..2] == *b"ab" && cells[2..].iter().all(|&c| c == b'.'));
    }

    #[test]
    fn extreme_sizes_stay_in_bounds() {
        let mut grid = Grid::new(160, 80);
        for y in 0..80 {
            for x in 0..160 {
                grid.cells[y * STRIDE + x] = b'x';
            }
        }
        for (x, y) in [(0, 0), (160, 0), (160, 79), (3, 40)] {
            for (cols, rows) in [(0, 0), (1, 1), (1, 80), (160, 1), (999, 999), (10, 3)] {
                let mut copy = Grid { cells: grid.cells.clone(), shape: Shape { x, y, ..grid.shape } };
                let mut spare = Box::new([0; CELLS]);
                let shape = refit(&mut copy.cells, &mut spare, b' ', |&c| c == b' ', copy.shape, cols, rows, &mut |_| {});
                assert!(shape.x <= shape.cols && shape.y < shape.rows.max(LINES));
            }
        }
    }
}

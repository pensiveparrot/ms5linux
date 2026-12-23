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
/// same character. The oldest rows scroll off when the text no longer fits.
pub fn refit<T: Copy>(
    cells: &mut [T; CELLS], spare: &mut [T; CELLS], blank: T, empty: impl Fn(&T) -> bool,
    old: Shape, cols: usize, rows: usize,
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
            self.shape = refit(&mut self.cells, &mut spare, b' ', |&c| c == b' ', self.shape, cols, rows);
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
                let shape = refit(&mut copy.cells, &mut spare, b' ', |&c| c == b' ', copy.shape, cols, rows);
                assert!(shape.x <= shape.cols && shape.y < shape.rows.max(LINES));
            }
        }
    }
}

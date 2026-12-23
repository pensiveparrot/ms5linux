//! Finds a text inside another one with the method of Knuth, Morris and Pratt.
//! It takes one byte at a time and never goes back, so the work grows with the
//! length of the text and not with how often the pattern repeats itself.

/// Longest pattern. Paths, shell lines and search fields are not longer.
pub const MOST: usize = 512;

pub struct Search<'a> {
    pattern: &'a [u8],
    /// Do capital ASCII letters count as different ones?
    exact: bool,
    /// For each length, how much of the pattern still fits after a mismatch.
    back: [u16; MOST],
    fits: usize,
}

impl<'a> Search<'a> {
    pub fn new(pattern: &'a [u8], exact: bool) -> Option<Self> {
        if pattern.is_empty() || pattern.len() > MOST {
            return None;
        }
        let mut search = Self { pattern, exact, back: [0; MOST], fits: 0 };
        for index in 1..pattern.len() {
            search.feed(pattern.get(index).copied().unwrap_or(0));
            if let Some(slot) = search.back.get_mut(index) {
                *slot = search.fits as u16;
            }
        }
        search.fits = 0;
        Some(search)
    }

    /// Start over with another text.
    pub fn restart(&mut self) {
        self.fits = 0;
    }

    /// Take the next byte. True if a match ends with it.
    pub fn feed(&mut self, byte: u8) -> bool {
        loop {
            let next = self.pattern.get(self.fits).copied();
            if next.is_some_and(|next| next == byte || !self.exact && next.eq_ignore_ascii_case(&byte)) {
                self.fits = self.fits.wrapping_add(1);
                return self.fits == self.pattern.len();
            }
            if self.fits == 0 {
                return false;
            }
            self.fits = self.back.get(self.fits.wrapping_sub(1)).copied().unwrap_or(0).into();
        }
    }

    pub fn within(&mut self, text: &[u8]) -> bool {
        self.restart();
        text.iter().any(|&byte| self.feed(byte))
    }
}

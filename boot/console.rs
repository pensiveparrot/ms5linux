//! UEFI supplies geometry only. After ExitBootServices we render into the
//! linear framebuffer directly, using the existing low 4 GiB identity map.
use crate::{
    font,
    grid::{self, Shape},
    text::Groups,
};
use core::ptr::{addr_of_mut, null_mut, write_volatile};

#[repr(C)]
pub struct Graphics {
    methods: [usize; 3],
    mode: *const Mode,
}
#[repr(C)]
struct Mode {
    max: u32,
    active: u32,
    info: *const Info,
    info_size: usize,
    base: u64,
    bytes: usize,
}
#[repr(C)]
struct Info {
    version: u32,
    width: u32,
    height: u32,
    format: u32,
    masks: [u32; 4],
    stride: u32,
}

pub type Locate = extern "efiapi" fn(*const u32, *mut u8, *mut *mut Graphics) -> usize;

// The colors of the desktop: neutral blacks, one crimson and ivory.
const BG: u32 = 0x0b0a0d;
const PANEL: u32 = 0x17161a;
const LINE: u32 = 0x2b2930;
const FG: u32 = 0xeae6e9;
const MARK: u32 = 0xbf2e43;
const GOLD: u32 = 0xd9c9b8;
const IVORY: u32 = 0xefe8e1;
const MUTED: u32 = 0xa39ca5;
/// High contrast keeps the colorway: white and a bright crimson on black.
const BRIGHT: u32 = 0xff5c75;
/// Failures and notices of the kernel, as the terminal of the desktop tints them.
const FAULT: u32 = 0xff7b88;
const NOTE: u32 = 0xa3978b;
const WIDTH: usize = 12;
const HEIGHT: usize = 20;

/// How a row is tinted. The rules are those of the terminal on the desktop,
/// so a prompt or a failure looks the same in both places.
#[derive(Clone, Copy, PartialEq)]
struct Tone {
    /// Cells of the current folder in front of a prompt.
    folder: usize,
    /// Cells from the left that carry the tint.
    cells: usize,
    tint: u32,
}
const PLAIN: Tone = Tone { folder: 0, cells: 0, tint: FG };

impl Tone {
    fn color(self, x: usize) -> u32 {
        if x < self.folder {
            GOLD
        } else if x < self.cells {
            self.tint
        } else {
            FG
        }
    }
}

struct Screen {
    base: *mut u32,
    stride: usize,
    rgb: bool,
    width: usize,
    height: usize,
    scale: usize,
    contrast: bool,
    /// The desktop owns the framebuffer. Keep updating the grid only.
    hidden: bool,
    cols: usize,
    rows: usize,
    x: usize,
    y: usize,
}
static mut SCREEN: Option<Screen> = None;
#[derive(Clone, Copy)]
struct Cell {
    glyph: u16,
    groups: Groups,
}
const BLANK: Cell = Cell {
    glyph: b' ' as u16,
    groups: Groups::Empty,
};
static mut CELLS: [Cell; 160 * 80] = [BLANK; 160 * 80];
// Workspace for reshape. All zero, so it adds nothing to the image.
static mut SPARE: [Cell; 160 * 80] = [Cell { glyph: 0, groups: Groups::Empty }; 160 * 80];

// Called once during EFI boot, before the final firmware memory map.
pub unsafe fn discover(locate: Locate) {
    let guid = [0x9042a9de, 0x4a3823dc, 0xde7afb96, 0x6a5180d0];
    let mut gop = null_mut();
    if locate(guid.as_ptr(), null_mut(), &mut gop) != 0 || gop.is_null() {
        return;
    }
    let Some(mode) = (*gop).mode.as_ref() else {
        return;
    };
    if mode.info_size < core::mem::size_of::<Info>() {
        return;
    }
    let Some(info) = mode.info.as_ref() else {
        return;
    };
    let (w, h, s) = (
        info.width as usize,
        info.height as usize,
        info.stride as usize,
    );
    if !(640..=4096).contains(&w)
        || !(400..=2160).contains(&h)
        || !(w..=8192).contains(&s)
        || info.format > 1
        || mode.base < 4096
        || mode.base & 3 != 0
        || mode.bytes < s * h * 4
        || mode.base.saturating_add(mode.bytes as u64) > 1 << 32
    {
        return;
    }
    SCREEN = Some(Screen {
        base: mode.base as *mut u32,
        stride: s,
        rgb: info.format == 0,
        width: w,
        height: h,
        scale: 1,
        contrast: false,
        hidden: false,
        cols: ((w - 48) / WIDTH).min(160),
        rows: ((h - 118) / HEIGHT).min(80),
        x: 0,
        y: 0,
    });
}

impl Screen {
    /// Largest grid that fits the whole display at the current text size.
    fn fit(&mut self) {
        self.cols = (self.width.saturating_sub(48) / WIDTH / self.scale.max(1)).min(160);
        self.rows = (self.height.saturating_sub(118) / HEIGHT / self.scale.max(1)).min(80);
    }

    /// Change the grid without losing text or the cursor.
    fn reshape(&mut self, cols: usize, rows: usize) {
        let (cells, spare) = unsafe { (&mut *addr_of_mut!(CELLS), &mut *addr_of_mut!(SPARE)) };
        let old = Shape { cols: self.cols, rows: self.rows, x: self.x, y: self.y };
        let new = grid::refit(cells, spare, BLANK, |cell| cell.glyph == BLANK.glyph, old, cols, rows);
        (self.cols, self.rows, self.x, self.y) = (new.cols, new.rows, new.x, new.y);
    }

    fn repaint(&self) {
        self.frame();
        for y in 0..self.rows {
            self.row(y, self.tone(y));
        }
    }

    /// The visible cells of one row.
    fn cells(&self, y: usize) -> &'static [Cell] {
        let cells = unsafe { &*addr_of_mut!(CELLS) };
        let from = y.wrapping_mul(160);
        cells.get(from..from.wrapping_add(self.cols.min(160))).unwrap_or_default()
    }

    /// Prompts, notices and failures are known by how their row begins. The
    /// current folder may stand in front of a prompt.
    fn tone(&self, y: usize) -> Tone {
        let row = self.cells(y);
        let same = |cells: &[Cell], text: &[u8]| {
            cells.len() >= text.len() && cells.iter().zip(text).all(|(cell, &byte)| cell.glyph == byte as u16)
        };
        if same(row, b"~") || same(row, b"/") {
            let mut at = 0usize;
            while at < row.len() {
                if same(row.get(at..).unwrap_or_default(), b" ms5> ") {
                    return Tone { folder: at.wrapping_add(1), cells: at.wrapping_add(6), tint: MARK };
                }
                at = at.wrapping_add(1);
            }
            return PLAIN;
        }
        if same(row, b"ms5> ") || same(row, b"edit> ") {
            Tone { folder: 0, cells: 5, tint: MARK }
        } else if same(row, b"error:") || same(row, b"FAIL") || same(row, b"usage:") {
            Tone { folder: 0, cells: usize::MAX, tint: FAULT }
        } else if same(row, b"MS5 ") {
            Tone { folder: 0, cells: usize::MAX, tint: NOTE }
        } else {
            PLAIN
        }
    }

    /// Paint what stands in a row again, after its tint changed.
    fn row(&self, y: usize, tone: Tone) {
        let mut x = 0usize;
        for cell in self.cells(y) {
            if cell.glyph != BLANK.glyph {
                self.paint(x, y, cell.glyph, tone);
            }
            x = x.wrapping_add(1);
        }
    }

    /// Keep a cell and show it. One character can complete the beginning that
    /// tints its row, or break it.
    fn put(&self, x: usize, y: usize, cell: Cell) {
        let place = unsafe { addr_of_mut!(CELLS).cast::<Cell>().add(y.wrapping_mul(160).wrapping_add(x)) };
        if self.hidden {
            // The desktop draws the grid itself.
            return unsafe { *place = cell };
        }
        let before = self.tone(y);
        unsafe { *place = cell };
        let tone = self.tone(y);
        if tone != before {
            self.row(y, tone);
        }
        self.paint(x, y, cell.glyph, tone);
    }

    fn rect(&self, x: usize, y: usize, w: usize, h: usize, color: u32) {
        let color = if self.contrast {
            match color {
                BG | PANEL => 0,
                MARK => BRIGHT,
                _ => 0xffffff,
            }
        } else {
            color
        };
        self.fill(x, y, w, h, color);
    }

    /// Fill a rectangle with exactly this color.
    fn fill(&self, x: usize, y: usize, w: usize, h: usize, color: u32) {
        if self.hidden || x.saturating_add(w) > self.width || y.saturating_add(h) > self.height {
            return;
        }
        let pixel = if self.rgb {
            color.swap_bytes() >> 8
        } else {
            color
        };
        for row in y..y.wrapping_add(h) {
            let first = row.wrapping_mul(self.stride).wrapping_add(x);
            for col in 0..w {
                unsafe {
                    write_volatile(self.base.add(first.wrapping_add(col)), pixel);
                }
            }
        }
    }

    /// The emblem of the system, as the desktop shows it.
    fn emblem(&self, x: usize, y: usize, side: usize) {
        let (panel, crimson, ivory) = if self.contrast { (0, BRIGHT, 0xffffff) } else { (PANEL, MARK, IVORY) };
        for row in 0..side {
            for column in 0..side {
                let (red, pale) = crate::emblem::pixel(column, row, side);
                let color = crate::emblem::over(crate::emblem::over(panel, crimson, red), ivory, pale);
                self.fill(x.wrapping_add(column), y.wrapping_add(row), 1, 1, color);
            }
        }
    }

    fn glyph(&self, x: usize, y: usize, ch: u16, color: u32, scale: usize) {
        if let Some(bitmap) = font::hangul::rows(ch) {
            for (row, bits) in bitmap.iter().enumerate() {
                for col in 0usize..10 {
                    if bits & (512 >> col) != 0 {
                        self.rect(
                            x.saturating_add(col.saturating_mul(scale)),
                            y.saturating_add(row.saturating_mul(scale)),
                            scale,
                            scale,
                            color,
                        );
                    }
                }
            }
            return;
        }
        let dot = scale.saturating_mul(2);
        for (row, bits) in (0usize..8).zip(font::rows(ch)) {
            for col in 0usize..5 {
                if bits & (16 >> col) != 0 {
                    self.rect(
                        x.saturating_add(col.saturating_mul(dot)),
                        y.saturating_add(row.saturating_mul(dot)),
                        dot,
                        dot,
                        color,
                    );
                }
            }
        }
    }

    fn label(&self, mut x: usize, y: usize, text: &[u8], color: u32) {
        for &ch in text {
            self.glyph(x, y, ch.into(), color, 1);
            x = x.saturating_add(WIDTH);
        }
    }

    fn frame(&self) {
        self.rect(0, 0, self.width, self.height, BG);
        self.rect(0, 0, self.width, 58, PANEL);
        self.rect(0, 57, self.width, 1, LINE);
        // The emblem with the mark of the running window below it, as on the taskbar.
        self.emblem(18, 8, 40);
        self.rect(24, 55, 28, 2, MARK);
        self.label(70, 21, b"ms5linux", FG);
        #[cfg(live)]
        {
            self.label(190, 21, b"LIVE", GOLD);
            self.label(250, 21, b"RAM files only", MUTED);
        }
        #[cfg(not(live))]
        self.label(190, 21, b"Console", MUTED);
        self.label(self.width.saturating_sub(156), 21, b"x86-64 UEFI", MUTED);
        let foot = self.height.saturating_sub(38);
        self.rect(0, foot, self.width, 38, PANEL);
        self.rect(0, foot, self.width, 1, LINE);
        self.label(
            24,
            foot.saturating_add(12),
            b"F6  Files    menu  Shortcuts    help  Commands",
            MUTED,
        );
        self.label(
            self.width.saturating_sub(168),
            foot.saturating_add(12),
            b"EXPERIMENTAL",
            GOLD,
        );
    }

    fn paint(&self, x: usize, y: usize, ch: u16, tone: Tone) {
        if self.hidden {
            return;
        }
        let width = WIDTH.saturating_mul(self.scale);
        let height = HEIGHT.saturating_mul(self.scale);
        let left = x.saturating_mul(width).saturating_add(24);
        let top = y.saturating_mul(height).saturating_add(72);
        self.rect(left, top, width, height, BG);
        self.glyph(left, top, ch, tone.color(x), self.scale);
    }

    fn newline(&mut self) {
        self.x = 0;
        if self.y.saturating_add(1) < self.rows {
            self.y = self.y.saturating_add(1);
            return;
        }
        // Retain characters rather than reading slow device memory on scroll.
        unsafe {
            let cells = addr_of_mut!(CELLS).cast::<Cell>();
            for y in 0..self.rows {
                // A row keeps its tint on the way up. The row below is still whole.
                let below = y.saturating_add(1) < self.rows;
                let (old, new) = if self.hidden {
                    (PLAIN, PLAIN)
                } else {
                    (self.tone(y), if below { self.tone(y.saturating_add(1)) } else { PLAIN })
                };
                for x in 0..self.cols {
                    let cell = cells.add(y.wrapping_mul(160).wrapping_add(x));
                    let next = if below { *cell.add(160) } else { BLANK };
                    let redraw = (*cell).glyph != next.glyph
                        || next.glyph != BLANK.glyph && old.color(x) != new.color(x);
                    *cell = next;
                    if redraw {
                        self.paint(x, y, next.glyph, new);
                    }
                }
            }
        }
    }

    fn output(&mut self, bytes: &[u8]) {
        self.cursor(BG);
        let mut decoder = crate::text::Decoder::EMPTY;
        for &byte in bytes {
            let scalar = match decoder.feed(byte) {
                Ok(Some(c)) => c,
                Ok(None) => continue,
                Err(()) => '\u{fffd}',
            };
            // Derive grouping from the visible predecessor so Backspace,
            // wrapping and scrolling cannot leave stale composition state.
            let cells = addr_of_mut!(CELLS).cast::<Cell>();
            let mut groups = Groups::Empty;
            if self.x > 0 {
                let x = self.x.saturating_sub(1);
                unsafe {
                    let cell = cells.add(self.y.wrapping_mul(160).wrapping_add(x));
                    groups = (*cell).groups;
                    if !groups.starts(scalar) {
                        self.put(x, self.y, Cell { glyph: font::combine((*cell).glyph, scalar), groups });
                        continue;
                    }
                }
            } else {
                groups.starts(scalar);
            }
            let ch = font::glyph_id(scalar);
            match ch {
                13 => self.x = 0,
                10 => self.newline(),
                8 => {
                    if self.x == 0 && self.y > 0 {
                        self.y = self.y.saturating_sub(1);
                        self.x = self.cols;
                    }
                    self.x = self.x.saturating_sub(1);
                    if self.x == 0 && self.y > 0 {
                        self.y = self.y.saturating_sub(1);
                        self.x = self.cols;
                    }
                }
                32..=126 | 128..=u16::MAX => {
                    // Delay wrapping until another printable character arrives.
                    if self.x == self.cols {
                        self.newline();
                    }
                    self.put(self.x, self.y, Cell { glyph: ch, groups });
                    self.x = self.x.saturating_add(1);
                }
                _ => {}
            }
        }
        self.cursor(MARK);
    }

    fn cursor(&self, color: u32) {
        self.rect(
            self.x
                .min(self.cols.saturating_sub(1))
                .saturating_mul(WIDTH)
                .saturating_mul(self.scale)
                .saturating_add(24),
            self.y
                .saturating_mul(HEIGHT)
                .saturating_add(16)
                .saturating_mul(self.scale)
                .saturating_add(72),
            10usize.saturating_mul(self.scale),
            2usize.saturating_mul(self.scale),
            color,
        );
    }
}

static mut ACTIVE: bool = false;
// Counts visible changes so the desktop can skip unchanged grids.
static mut CHANGES: u32 = 1;

pub fn changes() -> u32 {
    unsafe { CHANGES }
}

/// Pixel dimensions, once the framebuffer console has started.
pub unsafe fn size() -> Option<(usize, usize)> {
    let screen = (*addr_of_mut!(SCREEN)).as_ref().filter(|_| ACTIVE)?;
    Some((screen.width, screen.height))
}

/// Hand the display to the desktop or take it back. The grid survives both.
pub unsafe fn attach(hidden: bool) {
    if let Some(screen) = &mut *addr_of_mut!(SCREEN) {
        if screen.hidden == hidden {
            return;
        }
        screen.hidden = hidden;
        CHANGES = CHANGES.wrapping_add(1);
        if !hidden {
            let (cols, rows) = (screen.cols, screen.rows);
            screen.fit();
            let full = (screen.cols, screen.rows);
            (screen.cols, screen.rows) = (cols, rows);
            screen.reshape(full.0, full.1);
            screen.repaint();
            screen.cursor(MARK);
        }
    }
}

/// Copy a rectangle of the desktop's back buffer to the display. The caller's
/// address space maps width times height pixels at source.
pub unsafe fn present(source: *const u32, x: usize, y: usize, w: usize, h: usize) -> usize {
    let Some(screen) = (*addr_of_mut!(SCREEN)).as_ref().filter(|s| s.hidden) else {
        return usize::MAX;
    };
    if w == 0 || h == 0 || x.saturating_add(w) > screen.width || y.saturating_add(h) > screen.height {
        return usize::MAX;
    }
    for row in y..y.wrapping_add(h) {
        let from = source.add(row.wrapping_mul(screen.width).wrapping_add(x));
        let to = screen.base.add(row.wrapping_mul(screen.stride).wrapping_add(x));
        if screen.rgb {
            for column in 0..w {
                write_volatile(to.add(column), (*from.add(column)).swap_bytes() >> 8);
            }
        } else {
            core::ptr::copy_nonoverlapping(from, to, w);
        }
    }
    0
}

pub unsafe fn resize(cols: usize, rows: usize) {
    if let Some(screen) = (*addr_of_mut!(SCREEN)).as_mut().filter(|s| s.hidden) {
        screen.reshape(cols.clamp(10, 160), rows.clamp(3, 80));
        CHANGES = CHANGES.wrapping_add(1);
    }
}

pub unsafe fn copy(state: &mut crate::desktop::abi::Console, cells: &mut [u16; 160 * 80]) {
    let Some(screen) = &*addr_of_mut!(SCREEN) else {
        return;
    };
    *state = crate::desktop::abi::Console {
        cols: screen.cols as u32,
        rows: screen.rows as u32,
        x: screen.x.min(screen.cols.saturating_sub(1)) as u32,
        y: screen.y as u32,
        scale: screen.scale as u32,
        contrast: screen.contrast as u32,
        changes: CHANGES,
        reserved: 0,
    };
    let source = &*addr_of_mut!(CELLS);
    for (out, cell) in cells.iter_mut().zip(source).take(screen.rows.saturating_mul(160)) {
        *out = cell.glyph;
    }
}

// Only these four records are meaningful. Never interpret file bytes as commands.
const PRESETS: &[(&[u8], usize, bool)] = &[
    (b"MS5DISPLAY1 normal color", 1, false),
    (b"MS5DISPLAY1 normal contrast", 1, true),
    (b"MS5DISPLAY1 large color", 2, false),
    (b"MS5DISPLAY1 large contrast", 2, true),
];

pub fn current_record() -> Option<&'static [u8]> {
    let screen = unsafe { (*addr_of_mut!(SCREEN)).as_ref()? };
    PRESETS
        .iter()
        .find(|&&(_, size, contrast)| (size, contrast) == (screen.scale, screen.contrast))
        .map(|&(record, _, _)| record)
}

pub fn preset(record: &[u8]) -> Option<(usize, bool)> {
    PRESETS
        .iter()
        .find(|&&(value, _, _)| record == value)
        .map(|&(_, size, contrast)| (size, contrast))
}

pub fn configure(command: &[u8]) {
    let (size, palette) = match command {
        b"display" => (None, None),
        b"display large" => (Some(2), None),
        b"display normal" => (Some(1), None),
        b"display contrast" => (None, Some(true)),
        b"display color" => (None, Some(false)),
        _ => {
            return crate::serial::print(
                b"usage: display [normal|large|contrast|color|save|load]\r\n",
            )
        }
    };
    apply(size, palette);
}

pub fn restore(record: &[u8]) {
    let Some((size, contrast)) = preset(record) else {
        return crate::serial::print(b"error: invalid display.cfg\r\n");
    };
    apply(Some(size), Some(contrast));
}

fn apply(size: Option<usize>, palette: Option<bool>) {
    unsafe {
        if !ACTIVE {
            return;
        }
        ACTIVE = false;
        if let Some(s) = &mut *addr_of_mut!(SCREEN) {
            let changed = palette.is_some_and(|value| value != s.contrast);
            if let Some(contrast) = palette {
                s.contrast = contrast;
            }
            if let Some(scale) = size.filter(|&value| matches!(value, 1 | 2) && value != s.scale) {
                // No scrollback exists to reflow. Discard the old grid on resize.
                if s.hidden {
                    // The terminal window keeps its pixel size.
                    s.cols = (s.cols.saturating_mul(s.scale) / scale).clamp(10, 160);
                    s.rows = (s.rows.saturating_mul(s.scale) / scale).clamp(3, 80);
                    s.scale = scale;
                } else {
                    s.scale = scale;
                    s.fit();
                }
                (*addr_of_mut!(CELLS)).fill(BLANK);
                s.x = 0;
                s.y = 0;
                s.frame();
            } else if changed {
                s.repaint();
            }
        }
        CHANGES = CHANGES.wrapping_add(1);
        ACTIVE = true;
    }
    report();
}

fn report() {
    // Copy the dimensions before printing, since output borrows SCREEN mutably.
    let dimensions = unsafe {
        (*addr_of_mut!(SCREEN))
            .as_ref()
            .map(|s| ([s.width, s.height, s.cols, s.rows], s.scale, s.contrast))
    };
    let Some((values, scale, contrast)) = dimensions else {
        crate::serial::print(b"display: serial only\r\n");
        return;
    };
    crate::serial::print(if scale == 2 {
        b"text: large"
    } else {
        b"text: normal"
    });
    crate::serial::print(if contrast {
        b", contrast\r\n"
    } else {
        b", color\r\n"
    });
    for (prefix, mut value) in [b"display: ".as_slice(), b"x", b" pixels, ", b"x"]
        .into_iter()
        .zip(values)
    {
        crate::serial::print(prefix);
        let mut digits = [b'0'; 4];
        for digit in digits.iter_mut().rev() {
            *digit += (value % 10) as u8;
            value /= 10;
        }
        // All dimensions are positive and at most four decimal digits.
        let mut text = digits.as_slice();
        while let [b'0', rest @ ..] = text {
            text = rest;
        }
        crate::serial::print(text);
    }
    crate::serial::print(b" cells\r\n");
}

pub fn clear() {
    unsafe {
        if !ACTIVE {
            return;
        }
        ACTIVE = false;
        if let Some(screen) = &mut *addr_of_mut!(SCREEN) {
            (*addr_of_mut!(CELLS)).fill(BLANK);
            screen.x = 0;
            screen.y = 0;
            screen.frame();
        }
        CHANGES = CHANGES.wrapping_add(1);
        ACTIVE = true;
    }
}
pub fn init() -> bool {
    unsafe {
        let Some(screen) = &*addr_of_mut!(SCREEN) else {
            return false;
        };
        screen.frame();
        ACTIVE = true;
    }
    true
}

pub fn output(bytes: &[u8]) {
    // Nested diagnostics retain the serial sink, never reenter the renderer.
    unsafe {
        if !ACTIVE {
            return;
        }
        ACTIVE = false;
        if let Some(screen) = &mut *addr_of_mut!(SCREEN) {
            screen.output(bytes);
        }
        CHANGES = CHANGES.wrapping_add(1);
        ACTIVE = true;
    }
}

//! UEFI supplies geometry only. After ExitBootServices we render into the
//! linear framebuffer directly, using the existing low 4 GiB identity map.
//! What stands on the screen is a sheet of cells that programs change with
//! the sequences of a terminal. This file paints it.
use crate::{
    font,
    sheet::{Cell, Sheet, BLANK},
    term::{self, BOLD, COLOR, UNDERLINED},
    tty,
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

/// Inks besides the sixteen colors of a terminal: the usual text, the
/// background as ink where a program swapped the two, and the tints of rows.
const TEXT: u8 = 0;
const GROUND: u8 = term::SWAPPED;
const FOLDER: u8 = 18;
const PROMPT: u8 = 19;
const FAILURE: u8 = 20;
const NOTICE: u8 = 21;

/// How a row is tinted. The rules are those of the terminal on the desktop,
/// so a prompt or a failure looks the same in both places. Letters that a
/// program gave a color of their own keep it.
#[derive(Clone, Copy, PartialEq)]
struct Tone {
    /// Cells of the current folder in front of a prompt.
    folder: usize,
    /// Cells from the left that carry the tint.
    cells: usize,
    tint: u8,
}
const PLAIN: Tone = Tone { folder: 0, cells: 0, tint: TEXT };

impl Tone {
    fn ink(self, x: usize) -> u8 {
        if x < self.folder {
            FOLDER
        } else if x < self.cells {
            self.tint
        } else {
            TEXT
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
    /// The desktop owns the framebuffer. Keep updating the sheet only.
    hidden: bool,
    /// Where the cursor is drawn.
    cursor: Option<(usize, usize)>,
}
static mut SCREEN: Option<Screen> = None;
// All zero at the start, so it adds nothing to the image.
static mut SHEET: Sheet = Sheet::NEW;

fn sheet() -> &'static mut Sheet {
    unsafe { &mut *addr_of_mut!(SHEET) }
}

/// What a cell shows on the display at this moment. Only cells that differ
/// from it are painted, so a row that scrolls costs what changed in it.
#[derive(Clone, Copy, PartialEq)]
struct Shown {
    glyph: u16,
    ink: u8,
    paper: u8,
}
// The desktop reads the same bits out of the looks that it gets.
const _: () = {
    use crate::desktop::abi::{ARROW_DOWN, ARROW_UP, LOOK_BOLD, LOOK_COLOR, LOOK_SWAPPED, LOOK_UNDERLINED};
    assert!(LOOK_COLOR == COLOR as u16 && LOOK_BOLD == BOLD as u16 && LOOK_UNDERLINED == UNDERLINED as u16 && LOOK_SWAPPED == term::SWAPPED as u16);
    assert!(ARROW_UP == crate::input::OTHER | term::UP as u32 && ARROW_DOWN == crate::input::OTHER | term::DOWN as u32);
};
const EMPTY: Shown = Shown { glyph: b' ' as u16, ink: TEXT, paper: 0 };
const UNKNOWN: Shown = Shown { glyph: u16::MAX, ink: 0, paper: 0 };
static mut SHOWN: [Shown; 160 * 80] = [Shown { glyph: 0, ink: 0, paper: 0 }; 160 * 80];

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
    let screen = Screen {
        base: mode.base as *mut u32,
        stride: s,
        rgb: info.format == 0,
        width: w,
        height: h,
        scale: 1,
        contrast: false,
        hidden: false,
        cursor: None,
    };
    let (cols, rows) = screen.fit();
    sheet().start(cols, rows);
    SCREEN = Some(screen);
}

impl Screen {
    /// Largest grid that fits the whole display at the current text size.
    fn fit(&self) -> (usize, usize) {
        (
            (self.width.saturating_sub(48) / WIDTH / self.scale.max(1)).min(160),
            (self.height.saturating_sub(118) / HEIGHT / self.scale.max(1)).min(80),
        )
    }

    /// Paint everything again, after the display was someone else's or its
    /// colors changed.
    fn repaint(&mut self) {
        self.frame();
        self.forget();
        self.sync();
    }

    /// Nothing but the empty frame is on the display.
    fn forget(&mut self) {
        unsafe { (*addr_of_mut!(SHOWN)).fill(EMPTY) };
        self.cursor = None;
        sheet().dirty = u128::MAX;
    }

    /// Prompts, notices and failures are known by how their row begins. The
    /// current folder may stand in front of a prompt.
    fn tone(row: &[Cell]) -> Tone {
        let same = |cells: &[Cell], text: &[u8]| {
            cells.len() >= text.len() && cells.iter().zip(text).all(|(cell, &byte)| cell.glyph == byte as u16)
        };
        if same(row, b"~") || same(row, b"/") {
            let mut at = 0usize;
            while at < row.len() {
                if same(row.get(at..).unwrap_or_default(), b" ms5> ") {
                    return Tone { folder: at.wrapping_add(1), cells: at.wrapping_add(6), tint: PROMPT };
                }
                at = at.wrapping_add(1);
            }
            return PLAIN;
        }
        if same(row, b"ms5> ") || same(row, b"edit> ") {
            Tone { folder: 0, cells: 5, tint: PROMPT }
        } else if same(row, b"error:") || same(row, b"FAIL") || same(row, b"usage:") {
            Tone { folder: 0, cells: usize::MAX, tint: FAILURE }
        } else if same(row, b"MS5 ") {
            Tone { folder: 0, cells: usize::MAX, tint: NOTICE }
        } else {
            PLAIN
        }
    }

    /// The colors of the frame in high contrast: black, white and one crimson.
    fn mapped(&self, color: u32) -> u32 {
        if self.contrast {
            match color {
                BG | PANEL => 0,
                MARK => BRIGHT,
                _ => 0xffffff,
            }
        } else {
            color
        }
    }

    fn rect(&self, x: usize, y: usize, w: usize, h: usize, color: u32) {
        self.fill(x, y, w, h, self.mapped(color));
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

    /// A letter in exactly this color. Signs that draw frames and bars fill
    /// their cell from edge to edge, so that they meet their neighbors.
    fn glyph(&self, x: usize, y: usize, ch: u16, color: u32, scale: usize) {
        if (tty::FIRST..=tty::LAST).contains(&ch) {
            return self.sign(x, y, ch, color, scale);
        }
        if let Some(bitmap) = font::hangul::rows(ch) {
            for (row, bits) in bitmap.iter().enumerate() {
                for col in 0usize..10 {
                    if bits & (512 >> col) != 0 {
                        self.fill(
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
                    self.fill(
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

    /// Lines of frames, blocks and shades.
    fn sign(&self, x: usize, y: usize, ch: u16, color: u32, scale: usize) {
        let (width, height, thin) = (WIDTH.saturating_mul(scale), HEIGHT.saturating_mul(scale), scale.saturating_mul(2));
        if let Some(tty::Block::Shade(quarters)) = tty::block(ch) {
            // Points of the size of a thin line, spread evenly.
            let mut row = 0usize;
            while row.saturating_mul(thin) < height {
                let mut col = 0usize;
                while col.saturating_mul(thin) < width {
                    if (col.wrapping_add(row.wrapping_mul(2)) & 3) < usize::from(quarters) {
                        self.fill(x.saturating_add(col.saturating_mul(thin)), y.saturating_add(row.saturating_mul(thin)), thin, thin, color);
                    }
                    col = col.wrapping_add(1);
                }
                row = row.wrapping_add(1);
            }
            return;
        }
        let mut pieces = [(0i32, 0i32, 0i32, 0i32); 8];
        let count = tty::pieces(ch, width as i32, height as i32, thin as i32, &mut pieces);
        for &(left, top, wide, high) in pieces.iter().take(count) {
            // Pieces lie inside the cell, so none of these is negative.
            self.fill(x.saturating_add(left.max(0) as usize), y.saturating_add(top.max(0) as usize), wide.max(0) as usize, high.max(0) as usize, color);
        }
    }

    fn label(&self, mut x: usize, y: usize, text: &[u8], color: u32) {
        for &ch in text {
            self.glyph(x, y, ch.into(), self.mapped(color), 1);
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

    /// Ink and paper of a cell on the display.
    fn colors(&self, shown: Shown) -> (u32, u32) {
        let number = shown.ink & COLOR;
        if self.contrast {
            // White on black, black on white where a program colored the
            // cell, and the bright crimson for what is red.
            return if shown.paper != 0 {
                (0, 0xffffff)
            } else if matches!(number, 2 | 10 | PROMPT) {
                (BRIGHT, 0)
            } else {
                (0xffffff, 0)
            };
        }
        let sixteen = |number: u8, other: u32| tty::SIXTEEN.get(usize::from(number).wrapping_sub(1)).copied().unwrap_or(other);
        let ink = match number {
            TEXT => FG,
            GROUND => BG,
            FOLDER => GOLD,
            PROMPT => MARK,
            FAILURE => FAULT,
            NOTICE => NOTE,
            number => sixteen(number, FG),
        };
        let paper = match shown.paper {
            0 => BG,
            term::SWAPPED => FG,
            number => sixteen(number, BG),
        };
        (ink, paper)
    }

    fn paint(&self, x: usize, y: usize, shown: Shown) {
        let width = WIDTH.saturating_mul(self.scale);
        let height = HEIGHT.saturating_mul(self.scale);
        let left = x.saturating_mul(width).saturating_add(24);
        let top = y.saturating_mul(height).saturating_add(72);
        let (ink, paper) = self.colors(shown);
        self.fill(left, top, width, height, paper);
        if shown.glyph != BLANK.glyph {
            self.glyph(left, top, shown.glyph, ink, self.scale);
            if shown.ink & BOLD != 0 && !(tty::FIRST..=tty::LAST).contains(&shown.glyph) {
                // Bold letters are the same letters, one point wider.
                self.glyph(left.saturating_add(self.scale), top, shown.glyph, ink, self.scale);
            }
        }
        if shown.ink & UNDERLINED != 0 {
            self.fill(left, top.saturating_add(17usize.saturating_mul(self.scale)), width, self.scale, ink);
        }
    }

    /// Paint the cells of a row that do not show what they hold.
    fn bring(&self, y: usize) {
        let sheet = sheet();
        let row = sheet.seen(y);
        // A program that draws the whole screen colors it itself.
        let tone = if sheet.second { PLAIN } else { Self::tone(row) };
        let shown = unsafe { &mut *addr_of_mut!(SHOWN) };
        let mut x = 0usize;
        for cell in row {
            let empty = cell.glyph == 0 || cell.glyph == BLANK.glyph;
            let kind = cell.look.ink & !COLOR;
            let want = Shown {
                glyph: if empty { BLANK.glyph } else { cell.glyph },
                // An empty cell shows no ink, unless it is underlined.
                ink: if empty {
                    kind & UNDERLINED
                } else if cell.look.ink & COLOR == 0 {
                    tone.ink(x) | kind
                } else {
                    cell.look.ink
                },
                paper: cell.look.paper,
            };
            if let Some(now) = shown.get_mut(y.wrapping_mul(160).wrapping_add(x)) {
                if *now != want {
                    *now = want;
                    self.paint(x, y, want);
                }
            }
            x = x.wrapping_add(1);
        }
    }

    /// Bring the display up to date with the sheet and the cursor.
    fn sync(&mut self) {
        if self.hidden {
            return;
        }
        let sheet = sheet();
        let mut dirty = sheet.changed();
        if let Some((x, y)) = self.cursor.take() {
            // What lay under the cursor is painted again.
            if let Some(now) = unsafe { (*addr_of_mut!(SHOWN)).get_mut(y.wrapping_mul(160).wrapping_add(x)) } {
                *now = UNKNOWN;
            }
            if y < 128 {
                dirty |= 1u128.wrapping_shl(y as u32);
            }
        }
        while dirty != 0 {
            let y = dirty.trailing_zeros() as usize;
            dirty &= dirty.wrapping_sub(1);
            if y < sheet.rows {
                self.bring(y);
            }
        }
        if let Some((x, y)) = sheet.cursor() {
            self.rect(
                x.saturating_mul(WIDTH).saturating_mul(self.scale).saturating_add(24),
                y.saturating_mul(HEIGHT).saturating_add(16).saturating_mul(self.scale).saturating_add(72),
                10usize.saturating_mul(self.scale),
                2usize.saturating_mul(self.scale),
                MARK,
            );
            self.cursor = Some((x, y));
        }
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

/// Columns and rows of the terminal, and the points that they cover. Without
/// a display, programs get the size that terminals have always had.
pub unsafe fn extent() -> [usize; 4] {
    match &*addr_of_mut!(SCREEN) {
        Some(screen) => {
            let (cols, rows) = (sheet().cols, sheet().rows);
            [cols, rows, cols.saturating_mul(WIDTH).saturating_mul(screen.scale), rows.saturating_mul(HEIGHT).saturating_mul(screen.scale)]
        }
        None => [80, 25, 0, 0],
    }
}

/// Do the cursor keys send their second form, as programs ask for that draw
/// the whole screen?
pub fn arrows() -> bool {
    sheet().arrows
}

/// A command begins or has ended. Whatever a program left behind ends here:
/// the second screen, a hidden cursor, colors and a part that scrolls.
pub fn calm() {
    unsafe {
        if !ACTIVE {
            return;
        }
        ACTIVE = false;
        if sheet().calm() {
            if let Some(screen) = &mut *addr_of_mut!(SCREEN) {
                screen.sync();
            }
            CHANGES = CHANGES.wrapping_add(1);
        }
        ACTIVE = true;
    }
}

/// Hand the display to the desktop or take it back. The sheet survives both.
pub unsafe fn attach(hidden: bool) {
    if let Some(screen) = &mut *addr_of_mut!(SCREEN) {
        if screen.hidden == hidden {
            return;
        }
        screen.hidden = hidden;
        CHANGES = CHANGES.wrapping_add(1);
        if !hidden {
            let before = (sheet().cols, sheet().rows);
            let (cols, rows) = screen.fit();
            sheet().reshape(cols, rows);
            screen.repaint();
            if before != (sheet().cols, sheet().rows) {
                crate::schedule::resized();
            }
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
    if (*addr_of_mut!(SCREEN)).as_ref().is_some_and(|s| s.hidden) {
        let before = (sheet().cols, sheet().rows);
        sheet().reshape(cols.clamp(10, 160), rows.clamp(3, 80));
        CHANGES = CHANGES.wrapping_add(1);
        if before != (sheet().cols, sheet().rows) {
            // Programs that draw the whole screen draw it again in the new size.
            crate::schedule::resized();
        }
    }
}

/// The sheet for the terminal window of the desktop: the sign of every cell,
/// and its ink and paper in the low and the high byte.
pub unsafe fn copy(state: &mut crate::desktop::abi::Console, cells: &mut [u16; 160 * 80], looks: &mut [u16; 160 * 80]) {
    let Some(screen) = &*addr_of_mut!(SCREEN) else {
        return;
    };
    let sheet = sheet();
    // With the view moved back, the cursor may stand below the last row.
    let cursor = sheet.cursor();
    let (x, y) = cursor.unwrap_or((0, 0));
    *state = crate::desktop::abi::Console {
        cols: sheet.cols as u32,
        rows: sheet.rows as u32,
        x: x as u32,
        y: y as u32,
        scale: screen.scale as u32,
        contrast: screen.contrast as u32,
        changes: CHANGES,
        flags: if cursor.is_none() { crate::desktop::abi::CURSOR_HIDDEN } else { 0 }
            | if sheet.second { crate::desktop::abi::WHOLE_SCREEN } else { 0 },
        back: sheet.back() as u32,
        past: sheet.held() as u32,
    };
    for y in 0..sheet.rows {
        let from = y.wrapping_mul(160);
        let signs = cells.get_mut(from..from.wrapping_add(160)).unwrap_or_default();
        let inks = looks.get_mut(from..from.wrapping_add(160)).unwrap_or_default();
        // A row that scrolled away may be shorter than the sheet is wide now.
        let mut row = sheet.seen(y).iter();
        for (sign, look) in signs.iter_mut().zip(inks) {
            let cell = row.next().copied().unwrap_or(crate::sheet::BLANK);
            *sign = cell.glyph;
            *look = u16::from(cell.look.ink) | u16::from(cell.look.paper) << 8;
        }
    }
}

/// Show the rows that stand so many rows above the screen. Zero shows the
/// screen itself.
pub fn view(back: usize) {
    unsafe {
        if !ACTIVE {
            return;
        }
        ACTIVE = false;
        if sheet().view(back) {
            if let Some(screen) = &mut *addr_of_mut!(SCREEN) {
                screen.sync();
            }
            CHANGES = CHANGES.wrapping_add(1);
        }
        ACTIVE = true;
    }
}

/// A page towards older rows, or back towards the screen.
pub fn page(older: bool) {
    let step = sheet().rows.saturating_sub(1).max(1);
    let back = sheet().back();
    view(if older { back.saturating_add(step) } else { back.saturating_sub(step) });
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
                let (cols, rows) = if s.hidden {
                    // The terminal window keeps its pixel size.
                    let sheet = sheet();
                    ((sheet.cols.saturating_mul(s.scale) / scale).clamp(10, 160), (sheet.rows.saturating_mul(s.scale) / scale).clamp(3, 80))
                } else {
                    s.scale = scale;
                    s.fit()
                };
                s.scale = scale;
                sheet().start(cols, rows);
                s.repaint();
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
            .map(|s| ([s.width, s.height, sheet().cols, sheet().rows], s.scale, s.contrast))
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
            sheet().clear();
            screen.repaint();
        }
        CHANGES = CHANGES.wrapping_add(1);
        ACTIVE = true;
    }
}

pub fn init() -> bool {
    unsafe {
        let Some(screen) = &mut *addr_of_mut!(SCREEN) else {
            return false;
        };
        screen.frame();
        screen.forget();
        ACTIVE = true;
    }
    true
}

/// Text of the system itself.
pub fn output(bytes: &[u8]) {
    write(bytes, true, true);
}

/// Text of a program, with everything that it asks of a terminal. `returns`
/// says whether a line feed also goes back to the first column.
pub fn program(bytes: &[u8], returns: bool) {
    write(bytes, false, returns);
}

fn write(bytes: &[u8], own: bool, returns: bool) {
    // Nested diagnostics retain the serial sink, never reenter the renderer.
    unsafe {
        if !ACTIVE {
            return;
        }
        ACTIVE = false;
        if let Some(screen) = &mut *addr_of_mut!(SCREEN) {
            // Answers to the questions of a program arrive like typed keys.
            sheet().write(bytes, own, returns, &mut |answer| {
                for &byte in answer {
                    crate::input::inject(u32::from(byte));
                }
            });
            screen.sync();
        }
        CHANGES = CHANGES.wrapping_add(1);
        ACTIVE = true;
    }
}

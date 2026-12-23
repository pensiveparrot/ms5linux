//! Window onto the kernel console. The shell and the programs that it starts
//! run unchanged as other tasks. This side only draws their sheet of cells,
//! with the colors that programs chose, and forwards keys.
use crate::{
    abi::{self, Console, CELL_STRIDE},
    gfx::{blend, rect, rgb, Rect},
    keys::{Key, Press},
    rt::limit,
    shared::Shared,
    sys, tty,
    ui::{first_line, Input, Look, Ui},
};

pub struct Terminal {
    state: Console,
    cells: &'static [u16],
    /// Ink and paper of every cell.
    looks: &'static [u16],
}

const NONE: Console = Console { cols: 80, rows: 24, x: 0, y: 0, scale: 1, contrast: 0, changes: 0, flags: 0, back: 0, past: 0 };

fn cell(look: &Look, scale: u32) -> (i32, i32) {
    let face = if scale == 2 { &look.mono_large } else { &look.mono };
    (face.cell.max(1), face.height.max(1))
}

impl Terminal {
    pub const fn new() -> Self {
        Self { state: NONE, cells: &[], looks: &[] }
    }

    /// Fetch the grid. Returns true if the shell changed the text size.
    pub fn pull(&mut self) -> bool {
        let before = self.state.scale;
        (self.state, self.cells, self.looks) = sys::console();
        before != self.state.scale
    }

    /// Match the shell's grid to the window.
    pub fn resize(&mut self, look: &Look, area: Rect) {
        self.pull();
        let (w, h) = cell(look, self.state.scale);
        let cols = limit((area.w - look.u(20)) / w, 10, 160);
        let rows = limit((area.h - look.u(16)) / h, 3, 80);
        if (cols, rows) != (self.state.cols as i32, self.state.rows as i32) {
            sys::resize_console(cols, rows);
            self.pull();
        }
    }

    fn send(&self, press: Press, clip: &str) {
        if press.mods.ctrl && !press.mods.alt {
            if press.letter == b'v' {
                // Paste as typing. Line breaks become separate commands, so
                // send only the first line.
                for ch in first_line(clip).chars().take(240) {
                    let mut bytes = [0; 4];
                    ch.encode_utf8(&mut bytes);
                    sys::send_key(u32::from_le_bytes(bytes));
                }
            } else if press.letter.is_ascii_lowercase() {
                sys::send_key((press.letter & 31) as u32);
            }
            return;
        }
        let code = match press.key {
            Key::Menu => 0,
            _ => press.code,
        };
        if code != 0 && !press.mods.alt {
            sys::send_key(code);
        }
    }

    pub fn run(&mut self, ui: &mut Ui, _: &mut Shared, area: Rect) {
        let look = ui.look;
        // A program that draws the whole screen colors it itself.
        let whole = self.state.flags & abi::WHOLE_SCREEN != 0;
        let (w, h) = cell(look, self.state.scale);
        let (rows, past, back) = (self.state.rows as i32, self.state.past as i32, self.state.back as i32);
        if let Input::Key(press) = ui.input {
            // Every key belongs to the shell here, including Tab and Enter.
            ui.handled = true;
            if press.mods.shift && matches!(press.key, Key::PageUp | Key::PageDown) && !whole {
                // With Shift, the two keys show older rows a page at a time.
                let step = (rows - 1).max(1);
                let to = limit(back + if press.key == Key::PageUp { step } else { -step }, 0, past);
                if to != back {
                    sys::view_console(to as u32);
                }
                return;
            }
            return self.send(press, ui.clip.as_str());
        }
        let (left, top) = (area.x + look.u(10), area.y + look.u(8));
        if ui.painting() {
            self.paint(ui, area, (left, top), (w, h), whole);
        }
        if whole {
            // Such a program scrolls by itself. The wheel presses its arrow keys.
            if let Input::Wheel(amount) = ui.input {
                if ui.over(area) && !ui.handled {
                    for _ in 0..3 {
                        sys::send_key(if amount > 0 { abi::ARROW_UP } else { abi::ARROW_DOWN });
                    }
                    ui.handled = true;
                }
            }
            ui.skip(1);
        } else {
            // The rows that scrolled away stand above the screen. The wheel
            // and the bar lead to them.
            let next = ui.scroll(rect(area.x, top, area.w, rows * h), (past + rows) * h, (past - back) * h, h);
            let to = limit(past - (next + h / 2) / h, 0, past);
            if to != back {
                sys::view_console(to as u32);
            }
        }
    }

    fn paint(&self, ui: &mut Ui, area: Rect, (left, top): (i32, i32), (w, h): (i32, i32), whole: bool) {
        let look = ui.look;
        let c = look.c;
        // White on black, when the shell or the desktop asks for high contrast.
        // The mark of the prompt keeps its crimson, as in the text console.
        let plain = self.state.contrast != 0 || look.contrast;
        let paper = if plain { rgb(0) } else { rgb(0x0a090c) };
        let (mark, ink) = if plain { (crate::ui::CONTRAST.accent, crate::ui::CONTRAST.text) } else { (c.accent, c.text) };
        ui.g.fill(area, paper);
        let face = if self.state.scale == 2 { &look.mono_large } else { &look.mono };
        let sixteen = |number: u16, other: u32| tty::SIXTEEN.get((number as usize).wrapping_sub(1)).map_or(other, |&color| rgb(color));
        for y in 0..self.state.rows as i32 {
            let line_y = top + y * h;
            if line_y > ui.g.clip.bottom() || line_y + h < ui.g.clip.y {
                continue;
            }
            let from = y as usize * CELL_STRIDE;
            let row = self.cells.get(from..from + self.state.cols as usize).unwrap_or_default();
            let looks = self.looks.get(from..from + self.state.cols as usize).unwrap_or_default();
            let starts = |text: &[u8]| !whole && row.len() >= text.len() && row.iter().zip(text).all(|(&a, &b)| a == b as u16);
            // Tint prompts, notices and failures by their fixed prefixes. The
            // current folder may stand in front of a prompt.
            let prompt = if starts(b"~") || starts(b"/") {
                row.windows(6).position(|w| w.iter().zip(b" ms5> ").all(|(&a, &b)| a == b as u16))
            } else {
                None
            };
            let folder = prompt.map_or(0, |at| at + 1);
            let (tint, cells) = if folder != 0 {
                (mark, folder + 5)
            } else if starts(b"ms5> ") || starts(b"edit> ") {
                (mark, 5)
            } else if plain {
                (ink, 0)
            } else if starts(b"error:") || starts(b"FAIL") || starts(b"usage:") {
                (rgb(0xff7b88), row.len())
            } else if starts(b"MS5 ") {
                (blend(paper, c.gold, 190), row.len())
            } else {
                (ink, 0)
            };
            for (x, &id) in row.iter().enumerate() {
                let bits = looks.get(x).copied().unwrap_or(0);
                let (number, back) = (bits & abi::LOOK_COLOR, bits >> 8);
                let empty = id == b' ' as u16 || id == 0;
                if empty && back == 0 && bits & abi::LOOK_UNDERLINED == 0 {
                    continue;
                }
                let at = left + x as i32 * w;
                let tinted = if x < folder {
                    if plain { ink } else { c.gold }
                } else if x < cells {
                    tint
                } else {
                    ink
                };
                let (fore, ground) = if plain {
                    // White on black, black on white where a program colored
                    // the cell, and the crimson for what is red.
                    if back != 0 {
                        (rgb(0), rgb(0xffffff))
                    } else if matches!(number, 2 | 10) {
                        (mark, paper)
                    } else {
                        (if number == 0 { tinted } else { ink }, paper)
                    }
                } else {
                    (
                        match number {
                            0 => tinted,
                            abi::LOOK_SWAPPED => paper,
                            number => sixteen(number, ink),
                        },
                        match back {
                            0 => paper,
                            abi::LOOK_SWAPPED => ink,
                            number => sixteen(number, paper),
                        },
                    )
                };
                if back != 0 {
                    ui.g.fill(rect(at, line_y, w, h), ground);
                }
                if !empty {
                    face.glyph(ui.g, &look.ink, at, line_y, id, fore);
                    if bits & abi::LOOK_BOLD != 0 && !(tty::FIRST..=tty::LAST).contains(&id) {
                        // Bold letters are the same letters, one point wider.
                        face.glyph(ui.g, &look.ink, at + 1, line_y, id, fore);
                    }
                }
                if bits & abi::LOOK_UNDERLINED != 0 {
                    ui.g.fill(rect(at, line_y + h - look.u(2), w, look.u(1).max(1)), fore);
                }
            }
        }
        if self.state.flags & abi::CURSOR_HIDDEN == 0 {
            let caret = rect(left + self.state.x as i32 * w, top + self.state.y as i32 * h + h - look.u(4), w - 1, look.u(3).max(2));
            ui.g.fill(caret, if ui.front { mark } else { c.muted });
        }
    }
}

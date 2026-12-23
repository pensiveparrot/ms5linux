//! Theme and widgets. One function per window lays out, paints and handles
//! input: the same code runs once to paint and once per input event, so what
//! the user sees and what reacts can never disagree.
use crate::{
    edit::{Clip, Editor},
    gfx::{blend, rect, rgb, rgba, Canvas, Rect},
    icons::{self, Icon},
    keys::{Key, Mods, Press},
    rt::limit,
    typeface::{Align, Face, Ink},
};

pub struct Colors {
    pub base: u32,
    pub side: u32,
    pub raised: u32,
    pub hover: u32,
    pub press: u32,
    pub field: u32,
    pub line: u32,
    pub text: u32,
    pub muted: u32,
    pub accent: u32,
    pub deep: u32,
    pub on_accent: u32,
    pub select: u32,
    pub gold: u32,
    pub good: u32,
    pub glass: u32,
    pub glass_idle: u32,
    pub focus: u32,
}

/// Black lacquer with crimson edges. Gold marks the keyboard focus only.
const NIGHT: Colors = Colors {
    base: rgb(0x0f0e11),
    side: rgb(0x0b0a0d),
    raised: rgb(0x1b1a1f),
    hover: rgb(0x28262d),
    press: rgb(0x3b1a23),
    field: rgb(0x0a090c),
    line: rgb(0x2b2930),
    text: rgb(0xeae6e9),
    muted: rgb(0xa39ca5),
    accent: rgb(0xbf2e43),
    deep: rgb(0x7c1828),
    on_accent: rgb(0xffffff),
    select: rgb(0x451a25),
    gold: rgb(0xd9c9b8),
    good: rgb(0x9cc7a6),
    glass: rgba(0x18171b, 244),
    glass_idle: rgba(0x100f12, 244),
    focus: rgb(0xe8dccd),
};

/// High contrast keeps the colorway and leaves out everything in between: white
/// text and lines on pure black, and a crimson bright enough to read. Each pair
/// of text and background differs at least seven to one.
pub const CONTRAST: Colors = Colors {
    base: rgb(0x000000),
    side: rgb(0x000000),
    raised: rgb(0x000000),
    hover: rgb(0x4a0014),
    press: rgb(0x7a0020),
    field: rgb(0x000000),
    line: rgb(0xffffff),
    text: rgb(0xffffff),
    muted: rgb(0xffffff),
    accent: rgb(0xff5c75),
    deep: rgb(0x000000),
    on_accent: rgb(0x000000),
    select: rgb(0xa3001e),
    gold: rgb(0xffe6c4),
    good: rgb(0x8dffb5),
    glass: rgb(0x000000),
    glass_idle: rgb(0x000000),
    focus: rgb(0xff5c75),
};

/// Everything needed to draw: colors, type sizes and the interface scale.
pub struct Look {
    pub percent: i32,
    pub contrast: bool,
    pub c: &'static Colors,
    pub body: Face,
    pub bold: Face,
    pub small: Face,
    pub title: Face,
    pub big: Face,
    pub mono: Face,
    pub mono_large: Face,
    pub ink: Ink<'static>,
}

impl Look {
    pub const fn new() -> Self {
        Self {
            percent: 100,
            contrast: false,
            c: &NIGHT,
            body: Face::NONE,
            bold: Face::NONE,
            small: Face::NONE,
            title: Face::NONE,
            big: Face::NONE,
            mono: Face::NONE,
            mono_large: Face::NONE,
            ink: Ink { bytes: &mut [], used: 0 },
        }
    }

    pub fn build(&mut self, percent: i32, contrast: bool) {
        self.percent = percent;
        self.contrast = contrast;
        self.c = if contrast { &CONTRAST } else { &NIGHT };
        self.ink.used = 0;
        let s = percent as f32 / 100.0;
        let heavy = if contrast { 0.35 } else { 0.0 };
        self.body.build(&mut self.ink, s, 1.3 * s + heavy, 0);
        self.bold.build(&mut self.ink, s, 2.0 * s, 0);
        self.small.build(&mut self.ink, 0.88 * s, 1.18 * s + heavy, 0);
        self.title.build(&mut self.ink, 1.4 * s, 2.2 * s, 0);
        self.big.build(&mut self.ink, 2.3 * s, 2.5 * s, 0);
        // The console keeps its own size setting on top of the scale.
        let (cell, large) = (self.u(9), self.u(18));
        self.mono.build(&mut self.ink, s, 1.25 * s + heavy, cell);
        self.mono_large.build(&mut self.ink, 2.0 * s, 2.3 * s + heavy, large);
    }

    /// Scale a design length to pixels.
    pub fn u(&self, n: i32) -> i32 {
        (n * self.percent + 50) / 100
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Input {
    Paint,
    /// Count widgets without painting or reacting. Used behind dialogs.
    Idle,
    Move,
    Press { double: bool },
    Release,
    Context,
    Wheel(i32),
    Key(Press),
}

/// Interaction state that a window keeps between passes.
#[derive(Clone, Copy, Default)]
pub struct Memory {
    pub focus: u16,
    pub hot: u16,
    pub held: u16,
    /// Show the focus ring once the keyboard has been used.
    pub keys: bool,
    /// Something visible changed during the last input pass.
    pub changed: bool,
    /// Control to return to when an open dialog closes.
    pub back: Option<u16>,
    /// Control that Tab just reached and a scrolled page should show.
    pub reveal: Rect,
}

/// A dialog is open and its first control should take the focus.
const PENDING: u16 = u16::MAX;

#[derive(Clone, Copy, Default)]
pub struct Reply {
    pub hot: bool,
    pub held: bool,
    pub focused: bool,
    pub clicked: bool,
    pub double: bool,
    pub context: bool,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Plain,
    Primary,
    Danger,
}

pub struct Ui<'a, 'b> {
    pub g: &'a mut Canvas<'b>,
    pub look: &'a Look,
    pub mem: &'a mut Memory,
    pub clip: &'a mut Clip,
    pub input: Input,
    /// Modifier keys held during a pointer event.
    pub mods: Mods,
    pub x: i32,
    pub y: i32,
    pub front: bool,
    pub handled: bool,
    next: u16,
    hot: u16,
    stops: [(u16, Rect); 80],
    stop_count: usize,
    /// Widgets outside this area ignore the pointer.
    pub port: Rect,
    /// A dialog covers the widgets being drawn.
    frozen: bool,
}

impl<'a, 'b> Ui<'a, 'b> {
    pub fn new(g: &'a mut Canvas<'b>, look: &'a Look, mem: &'a mut Memory, clip: &'a mut Clip, input: Input, at: (i32, i32), front: bool) -> Self {
        let port = rect(-10_000, -10_000, 30_000, 30_000);
        Self {
            g, look, mem, clip, input, mods: Mods::default(), x: at.0, y: at.1, front, handled: false,
            next: 0, hot: 0, stops: [(0, Rect::EMPTY); 80], stop_count: 0, port, frozen: false,
        }
    }

    pub fn u(&self, n: i32) -> i32 {
        self.look.u(n)
    }

    pub fn painting(&self) -> bool {
        self.input == Input::Paint
    }

    /// Painting, and the area is tall enough to show a line of text.
    fn visible(&self, area: Rect) -> bool {
        self.painting() && area.h * 2 > self.look.body.height
    }

    /// Freeze the widgets that follow while a dialog covers them. Pass the
    /// result to thaw before running the dialog. The focus moves into the
    /// dialog and returns when it closes.
    pub fn freeze(&mut self, covered: bool) -> Input {
        match (covered, self.mem.back) {
            (true, None) => {
                self.mem.back = Some(self.mem.focus);
                self.mem.focus = PENDING;
            }
            (false, Some(focus)) => {
                self.mem.back = None;
                self.mem.focus = focus;
            }
            _ => {}
        }
        self.frozen = covered;
        let real = self.input;
        if covered && real != Input::Paint {
            self.input = Input::Idle;
        }
        real
    }

    pub fn thaw(&mut self, real: Input) {
        self.input = real;
        self.frozen = false;
        if self.mem.focus == PENDING {
            self.mem.focus = self.next + 1;
        }
    }

    pub fn touch(&mut self) {
        self.mem.changed = true;
    }

    /// The pointer is inside the area and nothing hides it.
    pub fn over(&self, area: Rect) -> bool {
        !self.frozen && area.and(self.port).has(self.x, self.y)
    }

    pub fn key(&self) -> Option<Press> {
        match self.input {
            Input::Key(press) if self.front && !self.handled => Some(press),
            _ => None,
        }
    }

    /// Give the next control the focus unless another one has it.
    pub fn prefer(&mut self) {
        if self.mem.focus == 0 {
            self.mem.focus = self.next + 1;
        }
    }

    /// Move the focus to the next control.
    pub fn focus_next(&mut self) {
        self.mem.focus = self.next + 1;
        self.mem.keys = true;
    }

    /// Like focus_next, without showing the keyboard ring.
    pub fn take_focus(&mut self) {
        self.mem.focus = self.next + 1;
    }

    /// Whether the control laid out last receives the keys.
    pub fn focused(&self) -> bool {
        self.front && self.mem.focus == self.next
    }

    /// Leave numbers unused where controls are absent or disabled. The focus
    /// then stays on the same control when they come back.
    pub fn skip(&mut self, count: u16) {
        self.next += count;
    }

    pub fn touchable(&mut self, area: Rect, stop: bool) -> Reply {
        let reply = self.typing(area, stop);
        if let (Some(press), true) = (self.key(), reply.focused) {
            let plain = !press.mods.ctrl && !press.mods.alt;
            if plain && matches!(press.key, Key::Enter | Key::Char(' ')) {
                self.handled = true;
                self.touch();
                return Reply { clicked: true, ..reply };
            }
        }
        reply
    }

    /// Like touchable, but Enter and Space stay with the caller.
    pub fn typing(&mut self, area: Rect, stop: bool) -> Reply {
        self.next += 1;
        let id = self.next;
        if stop && self.input != Input::Idle {
            if let Some(slot) = self.stops.get_mut(self.stop_count) {
                *slot = (id, area);
                self.stop_count += 1;
            }
        }
        let inside = self.over(area);
        let mut reply = Reply {
            hot: self.mem.hot == id,
            held: self.mem.held == id,
            focused: stop && self.front && self.mem.focus == id,
            ..Reply::default()
        };
        match self.input {
            Input::Move | Input::Idle if inside && !self.frozen => self.hot = id,
            Input::Press { double } if inside && !self.handled => {
                self.handled = true;
                self.mem.held = id;
                self.mem.keys = false;
                if stop {
                    self.mem.focus = id;
                }
                reply.double = double;
                reply.held = true;
                self.touch();
            }
            Input::Release if self.mem.held == id => {
                self.mem.held = 0;
                self.touch();
                reply.clicked = inside;
            }
            Input::Context if inside && !self.handled => {
                self.handled = true;
                reply.context = true;
                self.touch();
            }
            _ => {}
        }
        reply
    }

    /// Finish an input pass: update hover and move focus with Tab.
    pub fn finish(&mut self) {
        if matches!(self.input, Input::Move | Input::Idle) && self.mem.hot != self.hot {
            self.mem.hot = self.hot;
            self.touch();
        }
        if self.input == Input::Release {
            self.mem.held = 0;
        }
        if let Input::Key(press) = self.input {
            if !self.handled && self.front && press.key == Key::Tab && !press.mods.ctrl && !press.mods.alt && self.stop_count != 0 {
                let stops = self.stops.get(..self.stop_count).unwrap_or_default();
                let here = stops.iter().position(|stop| stop.0 == self.mem.focus);
                let count = stops.len().max(1);
                let next = match (here, press.mods.shift) {
                    (None, false) => 0,
                    (None, true) => count - 1,
                    (Some(i), false) => (i + 1) % count,
                    (Some(i), true) => (i + count - 1) % count,
                };
                (self.mem.focus, self.mem.reveal) = stops.get(next).copied().unwrap_or_default();
                self.handled = true;
            }
            self.mem.keys = true;
            self.touch();
        }
    }

    pub fn ring(&mut self, area: Rect, reply: Reply) {
        if self.painting() && reply.focused && self.mem.keys {
            let color = self.look.c.focus;
            let radius = self.u(6);
            self.g.outline(area.grow(2), radius + 2, color);
            self.g.outline(area.grow(1), radius + 1, color);
        }
    }

    // --- Drawing helpers -------------------------------------------------

    pub fn text(&mut self, area: Rect, text: &str, color: u32, align: Align) {
        if self.painting() {
            self.look.body.label(self.g, &self.look.ink, area, text, color, align);
        }
    }

    pub fn styled(&mut self, face: &Face, area: Rect, text: &str, color: u32, align: Align) {
        if self.painting() {
            face.label(self.g, &self.look.ink, area, text, color, align);
        }
    }

    pub fn strong(&mut self, area: Rect, text: &str, color: u32) {
        let look = self.look;
        self.styled(&look.bold, area, text, color, Align::Left);
    }

    pub fn note(&mut self, area: Rect, text: &str) {
        let look = self.look;
        self.styled(&look.small, area, text, look.c.muted, Align::Left);
    }

    /// Word-wrapped paragraph. Returns the height it used.
    pub fn paragraph(&mut self, area: Rect, text: &str, color: u32) -> i32 {
        let face = &self.look.body;
        let mut y = area.y;
        let mut rest = text.trim_ascii_start();
        if self.painting() {
            crate::sys::drawn(area, rest);
        }
        while !rest.is_empty() && y + face.height <= area.bottom().max(area.y + face.height) {
            let line = wrap(face, rest, area.w);
            if self.painting() {
                face.draw(self.g, &self.look.ink, area.x, y, line.trim_ascii_end(), color);
            }
            rest = rest.get(line.len()..).unwrap_or_default().trim_ascii_start();
            y += face.height;
        }
        y - area.y
    }

    pub fn box_fill(&mut self, area: Rect, color: u32) {
        if self.painting() {
            self.g.fill(area, color);
        }
    }

    pub fn card(&mut self, area: Rect, color: u32) {
        if self.painting() {
            let radius = self.u(8);
            self.g.plate(area, radius, color);
            self.g.outline(area, radius, self.look.c.line);
        }
    }

    pub fn icon(&mut self, icon: Icon, area: Rect, color: u32) {
        if self.painting() {
            icons::draw(self.g, icon, area, color);
        }
    }

    // --- Controls --------------------------------------------------------

    pub fn button(&mut self, area: Rect, icon: Option<Icon>, label: &str, kind: Kind, enabled: bool) -> bool {
        if !enabled {
            self.skip(1);
            if self.visible(area) {
                let c = self.look.c;
                let ink = blend(c.base, c.muted, 105);
                self.g.outline(area, self.u(6), blend(c.base, c.line, 170));
                self.face_of(area, icon, label, ink);
            }
            return false;
        }
        let reply = self.touchable(area, true);
        if self.visible(area) {
            let c = self.look.c;
            let radius = self.u(6);
            let down = reply.held && reply.hot;
            let (fill, edge, ink) = match kind {
                // Pressed, high contrast shows white on deep crimson.
                Kind::Primary if down && self.look.contrast => (c.select, c.accent, c.text),
                Kind::Primary => (if down { c.deep } else { c.accent }, c.accent, c.on_accent),
                Kind::Danger if reply.hot => (c.deep, c.accent, c.text),
                _ => (if down { c.press } else if reply.hot { c.hover } else { c.raised }, c.line, c.text),
            };
            let lit = kind == Kind::Primary && reply.hot && !down && !self.look.contrast;
            self.g.plate(area, radius, if lit { blend(fill, rgb(0xffffff), 26) } else { fill });
            self.g.outline(area, radius, edge);
            self.face_of(area, icon, label, ink);
        }
        self.ring(area, reply);
        reply.clicked
    }

    fn face_of(&mut self, area: Rect, icon: Option<Icon>, label: &str, ink: u32) {
        let look = self.look;
        let size = look.u(16);
        let wide = look.body.width(label).min(area.w - look.u(10));
        let gap = if icon.is_some() && !label.is_empty() { look.u(6) } else { 0 };
        let total = wide + gap + if icon.is_some() { size } else { 0 };
        let mut x = area.x + (area.w - total) / 2;
        if let Some(icon) = icon {
            icons::draw(self.g, icon, rect(x, area.y + (area.h - size) / 2, size, size), ink);
            x += size + gap;
        }
        look.body.label(self.g, &look.ink, rect(x, area.y, wide, area.h), label, ink, Align::Left);
    }

    /// Selectable row. The caller draws its contents afterwards.
    pub fn row(&mut self, area: Rect, selected: bool) -> Reply {
        let reply = self.touchable(area, false);
        if self.painting() {
            let c = self.look.c;
            let radius = self.u(5);
            if selected {
                self.g.plate(area, radius, c.select);
                if self.front && self.look.contrast {
                    self.g.outline(area, radius, c.accent);
                }
            } else if reply.hot {
                self.g.plate(area, radius, c.hover);
            }
        }
        reply
    }

    /// Exclusive choices side by side. Arrow keys move between them.
    pub fn segments(&mut self, area: Rect, labels: &[&str], chosen: usize) -> usize {
        let count = labels.len().max(1) as i32;
        let reply = self.touchable(area, true);
        let mut choice = chosen;
        // Act on the press alone. The choice may move the control itself.
        if matches!(self.input, Input::Press { .. }) && reply.held {
            choice = limit((self.x - area.x) * count / area.w.max(1), 0, count - 1) as usize;
        }
        if reply.focused {
            if let Some(press) = self.key() {
                match press.key {
                    Key::Left => choice = chosen.saturating_sub(1),
                    Key::Right => choice = (chosen + 1).min(labels.len().saturating_sub(1)),
                    _ => {}
                }
                self.handled |= matches!(press.key, Key::Left | Key::Right);
            }
        }
        if self.painting() {
            let c = self.look.c;
            let radius = self.u(6);
            self.g.plate(area, radius, c.field);
            for (i, label) in labels.iter().enumerate() {
                let left = area.x + area.w * i as i32 / count;
                let right = area.x + area.w * (i as i32 + 1) / count;
                let part = rect(left, area.y, right - left, area.h);
                if i == chosen {
                    self.g.plate(part.shrink(2), radius - 1, if self.look.contrast { c.accent } else { c.deep });
                    self.g.outline(part.shrink(2), radius - 1, c.accent);
                }
                let ink = if i == chosen { if self.look.contrast { c.on_accent } else { c.text } } else { c.muted };
                self.look.body.label(self.g, &self.look.ink, part.shrink(4), label, ink, Align::Center);
            }
            self.g.outline(area, radius, c.line);
        }
        self.ring(area, reply);
        choice
    }

    pub fn toggle(&mut self, area: Rect, label: &str, hint: &str, on: bool) -> bool {
        let reply = self.touchable(area, true);
        if self.visible(area) {
            let c = self.look.c;
            let (w, h) = (self.u(40), self.u(22));
            let track = rect(area.right() - w, area.y + (area.h - h) / 2, w, h);
            self.g.plate(track, h / 2, if on { c.accent } else { c.field });
            self.g.outline(track, h / 2, if on || reply.hot { c.accent } else { c.line });
            let x = if on { track.right() - h / 2 } else { track.x + h / 2 };
            let knob = if on { c.on_accent } else { c.muted };
            self.g.disc(x as f32, (track.y + h / 2) as f32, h as f32 * 0.32, knob);
            let room = rect(area.x, area.y, area.w - w - self.u(12), area.h);
            self.pair(room, label, hint);
        }
        self.ring(area, reply);
        on != reply.clicked
    }

    /// Setting name above a quieter explanation.
    pub fn pair(&mut self, area: Rect, label: &str, hint: &str) {
        let look = self.look;
        if hint.is_empty() {
            return self.text(area, label, look.c.text, Align::Left);
        }
        let top = area.y + (area.h - look.body.height - look.small.height) / 2;
        self.text(rect(area.x, top, area.w, look.body.height), label, look.c.text, Align::Left);
        self.note(rect(area.x, top + look.body.height, area.w, look.small.height), hint);
    }

    pub fn slider(&mut self, area: Rect, value: i32, low: i32, high: i32) -> i32 {
        let reply = self.touchable(area, true);
        let span = (high - low).max(1);
        let pad = self.u(10);
        let track = rect(area.x + pad, area.y + area.h / 2 - 2, area.w - 2 * pad, 4);
        let mut next = value;
        if reply.held && matches!(self.input, Input::Move | Input::Press { .. }) {
            next = low + ((self.x - track.x) * span + track.w / 2) / track.w.max(1);
        }
        if reply.focused {
            if let Some(press) = self.key() {
                match press.key {
                    Key::Left | Key::Down => next -= 1,
                    Key::Right | Key::Up => next += 1,
                    _ => {}
                }
                self.handled |= matches!(press.key, Key::Left | Key::Right | Key::Up | Key::Down);
            }
        }
        next = limit(next, low, high);
        if self.painting() {
            let c = self.look.c;
            let x = track.x + (value - low) * track.w / span;
            self.g.plate(track, 2, c.line);
            self.g.plate(rect(track.x, track.y, x - track.x, track.h), 2, c.accent);
            let r = self.u(7) as f32;
            self.g.disc(x as f32, area.y as f32 + area.h as f32 / 2.0, r + 1.5, c.base);
            self.g.disc(x as f32, area.y as f32 + area.h as f32 / 2.0, r, if reply.hot || reply.held { c.gold } else { c.accent });
        }
        self.ring(area, reply);
        if next != value {
            self.touch();
        }
        next
    }

    /// One-line text entry. Returns true when Enter confirms it.
    pub fn field(&mut self, area: Rect, editor: &mut Editor, hint: &str) -> bool {
        let reply = self.typing(area, true);
        let pad = self.u(9);
        let inner = rect(area.x + pad, area.y, area.w - 2 * pad, area.h);
        let mut done = false;
        let look = self.look;
        let face = &look.body;
        // Keep the caret visible in a long value.
        let until = |at: usize, editor: &Editor| face.width(editor.text.as_str().get(..at).unwrap_or_default());
        let shift = (until(editor.caret, editor) - inner.w + 2).max(0);
        if matches!(self.input, Input::Press { .. } | Input::Move) && reply.held {
            let prefix = face.fit(editor.text.as_str(), self.x - inner.x + shift + look.u(4)).len();
            editor.go(prefix, matches!(self.input, Input::Move));
            self.touch();
        }
        if reply.focused {
            if let Some(press) = self.key() {
                if press.key == Key::Enter {
                    done = true;
                    self.handled = true;
                } else if self.clip_key(editor, press) || edit_key(editor, press, false) {
                    self.handled = true;
                }
            }
        }
        if self.painting() {
            crate::sys::drawn(area, if editor.text.is_empty() { hint } else { editor.text.as_str() });
            let c = look.c;
            let radius = look.u(6);
            self.g.plate(area, radius, c.field);
            self.g.outline(area, radius, if reply.focused { c.accent } else { c.line });
            let saved = self.g.clip;
            self.g.clip = saved.and(inner);
            let y = area.y + (area.h - face.height) / 2;
            if editor.text.is_empty() {
                face.draw(self.g, &look.ink, inner.x, y, hint, blend(c.field, c.muted, 170));
            }
            let (from, to) = editor.selection();
            if from != to && reply.focused {
                let (a, b) = (until(from, editor), until(to, editor));
                self.g.fill(rect(inner.x + a - shift, y, b - a, face.height), c.select);
            }
            face.draw(self.g, &look.ink, inner.x - shift, y, editor.text.as_str(), c.text);
            if reply.focused {
                let x = inner.x + until(editor.caret, editor) - shift;
                self.g.fill(rect(x, y + 1, look.u(2).max(1), face.height - 2), c.accent);
            }
            self.g.clip = saved;
        }
        done && reply.focused
    }

    /// Copy, cut and paste in a text field. Only one line is pasted.
    fn clip_key(&mut self, editor: &mut Editor, press: Press) -> bool {
        if press.ctrl(b'c') || press.ctrl(b'x') {
            if !editor.selected().is_empty() {
                self.clip.set(editor.selected());
                if press.ctrl(b'x') {
                    editor.insert("");
                }
            }
        } else if press.ctrl(b'v') {
            let line = first_line(self.clip.as_str());
            editor.insert(line);
        } else {
            return false;
        }
        true
    }

    /// Scroll a page so the control that Tab reached becomes visible.
    pub fn follow(&mut self, view: Rect, offset: i32) -> i32 {
        let target = core::mem::take(&mut self.mem.reveal);
        let pad = self.u(12);
        if target.is_empty() || target.x < view.x || target.right() > view.right() {
            offset
        } else if target.y < view.y {
            offset - (view.y - target.y) - pad
        } else {
            offset + (target.bottom() - view.bottom() + pad).max(0)
        }
    }

    /// Vertical scroll position for tall content. Draws the bar when needed.
    pub fn scroll(&mut self, area: Rect, content: i32, offset: i32, step: i32) -> i32 {
        let most = (content - area.h).max(0);
        let mut next = limit(offset, 0, most);
        if let Input::Wheel(amount) = self.input {
            if self.over(area) && !self.handled && most > 0 {
                next = limit(offset - amount * step * 3, 0, most);
                self.handled = true;
                self.touch();
            }
        }
        if most == 0 {
            self.skip(1);
        } else {
            let w = self.u(12);
            let lane = rect(area.right() - w, area.y, w, area.h);
            let reply = self.touchable(lane, false);
            let size = (area.h as i64 * area.h as i64 / content.max(1) as i64).max(self.u(24) as i64) as i32;
            if reply.held && matches!(self.input, Input::Move | Input::Press { .. }) {
                next = limit((self.y - area.y - size / 2) * most / (area.h - size).max(1), 0, most);
                self.touch();
            }
            if self.painting() {
                let y = area.y + (area.h - size) * next / most;
                let color = if reply.hot || reply.held { self.look.c.accent } else { self.look.c.line };
                self.g.plate(rect(lane.x + w / 3, y + 2, w / 2, size - 4), w / 4, color);
            }
        }
        next
    }
}

pub fn first_line(text: &str) -> &str {
    let end = text.bytes().position(|b| b == b'\n').unwrap_or(text.len());
    text.get(..end).unwrap_or_default()
}

/// Longest run of whole words that fits. A single long word is split.
pub fn wrap<'t>(face: &Face, text: &'t str, room: i32) -> &'t str {
    let fit = face.fit(text, room);
    if let Some(end) = fit.as_bytes().iter().position(|&b| b == b'\n') {
        return text.get(..end + 1).unwrap_or(fit);
    }
    if fit.len() == text.len() {
        return fit;
    }
    match fit.as_bytes().iter().rposition(|&b| b == b' ') {
        Some(space) => text.get(..space + 1).unwrap_or(fit),
        None if fit.is_empty() => text.get(..text.chars().next().map_or(0, char::len_utf8)).unwrap_or(fit),
        None => fit,
    }
}

/// Shared editing keys. Returns true if the key belonged to the editor.
pub fn edit_key(editor: &mut Editor, press: Press, lines: bool) -> bool {
    let extend = press.mods.shift;
    match press.key {
        Key::Left => editor.left(extend),
        Key::Right => editor.right(extend),
        Key::Home if press.mods.ctrl => editor.go(0, extend),
        Key::End if press.mods.ctrl => editor.go(usize::MAX, extend),
        Key::Home => editor.home(extend),
        Key::End => editor.end(extend),
        Key::Backspace => {
            editor.erase(false);
        }
        Key::Delete => {
            editor.erase(true);
        }
        Key::Enter if lines => {
            editor.insert("\n");
        }
        Key::Jamo(key) if !press.mods.ctrl && !press.mods.alt => {
            editor.compose(key);
        }
        _ if press.ctrl(b'a') => editor.select_all(),
        _ => {
            let Some(ch) = press.typed() else {
                return false;
            };
            let mut bytes = [0; 4];
            editor.insert(ch.encode_utf8(&mut bytes));
        }
    }
    true
}

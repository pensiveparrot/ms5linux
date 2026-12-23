//! Plain text editor. Files hold up to 240 bytes, so the whole document stays
//! in memory together with its undo history.
use super::{question, status, Answer, Prompt};
use crate::{
    abi::{self, TEXT_BYTES},
    edit::{Editor, Text},
    gfx::{rect, Rect},
    icons::Icon,
    keys::{Key, Press},
    shared::{content, name_of, pack, text_bytes, App, Content, Name, Request, Shared, Tone},
    sys,
    typeface::Face,
    ui::{edit_key, wrap, Input, Kind, Ui},
};

#[derive(Clone, Copy, PartialEq)]
enum Next {
    Close,
    New,
    Load(Name),
}

#[derive(Clone, Copy)]
enum Dialog {
    None,
    SaveAs(Prompt, Option<Next>),
    Unsaved(Next),
    Open(i32),
}

const STATES: usize = 24;
const LINES: usize = 130;

pub struct Notes {
    editor: Editor,
    name: Text,
    saved: Text,
    dialog: Dialog,
    offset: i32,
    /// Preferred column while moving up and down.
    goal: Option<i32>,
    states: [(Text, usize); STATES],
    state: usize,
    known: usize,
    typing: bool,
}

/// Wrapped line boundaries as byte offsets.
struct Layout {
    starts: [usize; LINES],
    used: usize,
}

impl Layout {
    fn new(face: &Face, text: &str, room: i32) -> Self {
        let mut layout = Self { starts: [0; LINES], used: 1 };
        let mut at = 0;
        loop {
            let rest = text.get(at..).unwrap_or_default();
            let line = wrap(face, rest, room);
            at += line.len();
            let broken = line.ends_with('\n');
            if line.is_empty() || (at >= text.len() && !broken) {
                return layout;
            }
            if let Some(slot) = layout.starts.get_mut(layout.used) {
                *slot = at;
                layout.used += 1;
            } else {
                return layout;
            }
            if at >= text.len() {
                return layout;
            }
        }
    }

    fn line_of(&self, at: usize) -> usize {
        self.starts.iter().take(self.used).rposition(|&start| start <= at).unwrap_or(0)
    }

    fn range(&self, line: usize, length: usize) -> (usize, usize) {
        let start = self.starts.get(line).copied().unwrap_or(length);
        let end = if line + 1 < self.used { self.starts.get(line + 1).copied().unwrap_or(length) } else { length };
        (start, end)
    }
}

impl Notes {
    pub const fn new() -> Self {
        Self {
            editor: Editor::new(TEXT_BYTES),
            name: Text::EMPTY,
            saved: Text::EMPTY,
            dialog: Dialog::None,
            offset: 0,
            goal: None,
            states: [(Text::EMPTY, 0); STATES],
            state: 0,
            known: 1,
            typing: false,
        }
    }

    fn dirty(&self) -> bool {
        self.editor.text.as_bytes() != self.saved.as_bytes()
    }

    pub fn may_close(&mut self) -> bool {
        if self.dirty() {
            self.dialog = Dialog::Unsaved(Next::Close);
            return false;
        }
        self.reset("", Text::EMPTY);
        true
    }

    pub fn caption(&self, title: &mut Text) {
        let name = if self.name.is_empty() { "untitled" } else { self.name.as_str() };
        title.push("  -  ").push(name).push(if self.dirty() { " *" } else { "" });
    }

    fn reset(&mut self, name: &str, text: Text) {
        self.name = Text::from(name);
        self.saved = text;
        self.editor.set(text.as_str());
        self.offset = 0;
        self.goal = None;
        self.states[0] = (text, self.editor.caret);
        self.state = 0;
        self.known = 1;
        self.typing = false;
    }

    /// Open a file, or start a new one under that name.
    pub fn load(&mut self, name: &str, shared: &mut Shared) {
        if self.dirty() {
            self.dialog = Dialog::Unsaved(Next::Load(pack(name)));
            return;
        }
        let found = shared.find(name).map(|f| (Text::from_file(text_bytes(f)), content(text_bytes(f))));
        self.dialog = Dialog::None;
        match found {
            Some((_, Content::Disk)) => shared.toast(Tone::Bad, &["Disk archives open through vm media in the terminal."]),
            Some((text, _)) => self.reset(name, text),
            None => self.reset(name, Text::EMPTY),
        }
        sys::log(Text::from("edit ").push(name).as_str());
    }

    fn write(&mut self, shared: &mut Shared, name: &str, create: bool) -> bool {
        let text = self.editor.text.to_file();
        let result = if self.editor.text.is_empty() { abi::BAD_TEXT } else { sys::save(name, text.as_bytes(), create) };
        if !shared.outcome(result, "Saved", name) {
            return false;
        }
        self.saved = self.editor.text;
        self.name = Text::from(name);
        sys::log(Text::from("saved ").push(name).as_str());
        true
    }

    /// Save under the current name, or ask for one first.
    fn save(&mut self, shared: &mut Shared, then: Option<Next>) {
        if self.name.is_empty() {
            self.dialog = Dialog::SaveAs(Prompt::new("Save note", "Save", "note"), then);
        } else {
            let name = self.name;
            // A name typed in Files may not exist as a file yet.
            if self.write(shared, name.as_str(), false) {
                self.follow(shared, then);
            }
        }
    }

    fn follow(&mut self, shared: &mut Shared, then: Option<Next>) {
        self.dialog = Dialog::None;
        match then {
            Some(Next::Close) => shared.ask(Request::Close(App::Notes)),
            Some(Next::New) => self.reset("", Text::EMPTY),
            Some(Next::Load(name)) => self.load(name_of(&name), shared),
            None => {}
        }
    }

    fn remember(&mut self, typing: bool) {
        // Runs of typed characters undo together.
        if !(typing && self.typing && self.state + 1 == self.known) || self.state == 0 {
            if self.state + 1 == STATES {
                for i in 1..STATES {
                    if let Some(next) = self.states.get(i).copied() {
                        if let Some(slot) = self.states.get_mut(i - 1) {
                            *slot = next;
                        }
                    }
                }
            } else {
                self.state += 1;
            }
        }
        if let Some(slot) = self.states.get_mut(self.state) {
            *slot = (self.editor.text, self.editor.caret);
        }
        self.known = self.state + 1;
        self.typing = typing;
    }

    fn travel(&mut self, back: bool) {
        let next = if back { self.state.checked_sub(1) } else { Some(self.state + 1).filter(|&n| n < self.known) };
        if let Some((next, &(text, caret))) = next.and_then(|n| Some((n, self.states.get(n)?))) {
            self.state = next;
            self.editor.text = text;
            self.editor.go(caret, false);
            self.typing = false;
        }
    }

    pub fn run(&mut self, ui: &mut Ui, shared: &mut Shared, area: Rect) {
        let covered = !matches!(self.dialog, Dialog::None);
        let real = ui.freeze(covered);
        self.edit(ui, shared, area);
        ui.thaw(real);
        if !covered {
            return;
        }
        match self.dialog {
            Dialog::None => {}
            Dialog::SaveAs(mut prompt, then) => {
                let answer = prompt.run(ui, area);
                self.dialog = Dialog::SaveAs(prompt, then);
                if answer == Answer::Cancel {
                    self.dialog = Dialog::None;
                } else if answer == Answer::Confirm {
                    // Replacing the open file is fine. Another file is not.
                    let own = prompt.name() == self.name.as_str();
                    if self.write(shared, prompt.name(), !own) {
                        self.follow(shared, then);
                    }
                }
            }
            Dialog::Unsaved(next) => {
                let mut title = Text::from("Save changes to ");
                title.push(if self.name.is_empty() { "this note" } else { self.name.as_str() }).push("?");
                match question(ui, area, title.as_str(), "Your latest edits exist only in this window.", "Save", Some("Discard")) {
                    Some(0) => {
                        self.dialog = Dialog::None;
                        self.save(shared, Some(next));
                    }
                    Some(1) => {
                        self.editor.set(self.saved.as_str());
                        self.follow(shared, Some(next));
                    }
                    Some(_) => self.dialog = Dialog::None,
                    None => {}
                }
            }
            Dialog::Open(offset) => self.choose(ui, shared, area, offset),
        }
    }

    /// Pick one of the text files.
    fn choose(&mut self, ui: &mut Ui, shared: &mut Shared, area: Rect, offset: i32) {
        let mut inner = super::dialog(ui, area, 380, 320);
        let look = ui.look;
        ui.styled(&look.title, inner.cut_top(look.u(32)), "Open note", look.c.text, crate::typeface::Align::Left);
        let mut line = inner.cut_bottom(look.u(34));
        inner.cut_bottom(look.u(8));
        let cancel = ui.button(line.cut_right(look.u(92)), None, "Cancel", Kind::Plain, true) || super::escaped(ui);
        let row = look.u(34);
        let texts = |f: &&abi::File| f.name[0] != 0 && content(text_bytes(f)) == Content::Text;
        let total = shared.files.iter().filter(texts).count() as i32;
        let offset = ui.scroll(inner, total * row, offset, row / 2);
        self.dialog = Dialog::Open(offset);
        let port = core::mem::replace(&mut ui.port, inner);
        let clip = ui.g.clip;
        ui.g.clip = clip.and(inner);
        let mut picked = None;
        for (i, file) in shared.files.iter().filter(texts).enumerate() {
            let item = rect(inner.x, inner.y + i as i32 * row - offset, inner.w - look.u(14), row - 2);
            let reply = ui.touchable(item, true);
            if ui.painting() {
                if reply.hot || reply.focused {
                    ui.g.plate(item, look.u(5), look.c.hover);
                }
                let size = look.u(22);
                ui.icon(Icon::Document, rect(item.x + look.u(6), item.y + (item.h - size) / 2, size, size), look.c.text);
                ui.text(rect(item.x + look.u(36), item.y, item.w - look.u(40), item.h), name_of(&file.name), look.c.text, crate::typeface::Align::Left);
            }
            if reply.clicked {
                picked = Some(file.name);
            }
        }
        ui.g.clip = clip;
        ui.port = port;
        if total == 0 {
            ui.text(inner, "No text files yet", look.c.muted, crate::typeface::Align::Center);
        }
        if cancel {
            self.dialog = Dialog::None;
        } else if let Some(name) = picked {
            self.dialog = Dialog::None;
            self.load(name_of(&name), shared);
        }
    }

    fn command(&mut self, press: Press, shared: &mut Shared) -> bool {
        if press.ctrl(b's') && press.mods.shift {
            self.dialog = Dialog::SaveAs(Prompt::new("Save a copy as", "Save", self.name.as_str()), None);
        } else if press.ctrl(b's') {
            self.save(shared, None);
        } else if press.ctrl(b'n') {
            self.fresh();
        } else if press.ctrl(b'o') {
            self.dialog = Dialog::Open(0);
        } else if press.ctrl(b'z') && !press.mods.shift {
            self.travel(true);
        } else if press.ctrl(b'y') || press.ctrl(b'z') {
            self.travel(false);
        } else if press.ctrl(b'c') || press.ctrl(b'x') {
            if self.editor.caret != self.editor.anchor {
                shared.clip = Text::from(self.editor.selected());
                if press.ctrl(b'x') && self.editor.insert("") {
                    self.remember(false);
                }
            }
        } else if press.ctrl(b'v') {
            let clip = shared.clip;
            if self.editor.insert(clip.as_str()) {
                self.remember(false);
            } else {
                shared.toast(Tone::Bad, &["The clipboard text does not fit in 240 bytes."]);
            }
        } else {
            return false;
        }
        true
    }

    fn fresh(&mut self) {
        if self.dirty() {
            self.dialog = Dialog::Unsaved(Next::New);
        } else {
            self.reset("", Text::EMPTY);
        }
    }

    fn edit(&mut self, ui: &mut Ui, shared: &mut Shared, area: Rect) {
        let look = ui.look;
        let c = look.c;
        let mut area = area;
        let mut bar = area.cut_top(look.u(48));
        ui.box_fill(bar, c.side);
        ui.box_fill(rect(bar.x, bar.bottom() - 1, bar.w, 1), c.line);
        bar = bar.shrink(look.u(8));
        let foot = area.cut_bottom(look.u(26));
        for (label, icon, wide, enabled, action) in [
            ("New", Icon::Plus, 76, true, 0),
            ("Open", Icon::Search, 84, true, 1),
            ("Save", Icon::Save, 82, self.dirty() || self.name.is_empty(), 2),
            ("Save as", Icon::Copy, 102, true, 3),
            ("", Icon::Undo, 40, self.state != 0, 4),
        ] {
            let kind = if action == 2 { Kind::Primary } else { Kind::Plain };
            if ui.button(bar.cut_left(look.u(wide)), Some(icon), label, kind, enabled) {
                match action {
                    0 => self.fresh(),
                    1 => self.dialog = Dialog::Open(0),
                    2 => self.save(shared, None),
                    3 => self.dialog = Dialog::SaveAs(Prompt::new("Save a copy as", "Save", self.name.as_str()), None),
                    _ => self.travel(true),
                }
            }
            bar.cut_left(look.u(6));
        }

        let sheet = area;
        ui.box_fill(sheet, c.field);
        ui.prefer();
        let reply = ui.typing(rect(sheet.x, sheet.y, sheet.w - look.u(12), sheet.h), true);
        let page = rect(sheet.x + look.u(16), sheet.y + look.u(12), sheet.w - look.u(38), sheet.h - look.u(20));
        let face = &look.body;
        let line_h = face.height + look.u(4);
        let layout = Layout::new(face, self.editor.text.as_str(), page.w);
        let length = self.editor.text.as_bytes().len();
        let part = |editor: &Editor, from: usize, to: usize| face.width(editor.text.as_str().get(from..to).unwrap_or_default());
        let locate = |editor: &Editor, x: i32, line: usize| {
            let (start, end) = layout.range(line, length);
            let text = editor.text.as_str().get(start..end).unwrap_or_default().trim_end_matches('\n');
            start + face.fit(text, x + look.u(4)).len()
        };
        let before = self.editor.text;
        let place = self.editor.caret;

        if reply.held && matches!(ui.input, Input::Press { .. } | Input::Move) {
            let line = ((ui.y - page.y + self.offset).max(0) / line_h.max(1)) as usize;
            let at = locate(&self.editor, ui.x - page.x, line.min(layout.used - 1));
            let press = matches!(ui.input, Input::Press { .. });
            self.editor.go(at, !press);
            if reply.double {
                let bytes = before.as_bytes();
                let word = |b: Option<&u8>| b.is_some_and(|b| !b" \n.,;:()".iter().any(|end| end == b));
                let (mut from, mut to) = (at, at);
                while from > 0 && word(bytes.get(from - 1)) {
                    from -= 1;
                }
                while word(bytes.get(to)) {
                    to += 1;
                }
                self.editor.anchor = from;
                self.editor.caret = to;
            }
            self.goal = None;
            self.typing = false;
            ui.touch();
        }
        if let (Some(press), true) = (ui.key(), reply.focused) {
            if press.key != Key::Tab {
                ui.handled = true;
                ui.touch();
                let line = layout.line_of(self.editor.caret);
                let extend = press.mods.shift;
                match press.key {
                    Key::Up | Key::Down | Key::PageUp | Key::PageDown => {
                        let (start, _) = layout.range(line, length);
                        let x = self.goal.unwrap_or_else(|| part(&self.editor, start, self.editor.caret));
                        let step = if matches!(press.key, Key::PageUp | Key::PageDown) { 8 } else { 1 };
                        let up = matches!(press.key, Key::Up | Key::PageUp);
                        let target = if up { line.saturating_sub(step) } else { (line + step).min(layout.used - 1) };
                        let at = if target == line { if up { 0 } else { length } } else { locate(&self.editor, x - look.u(4), target) };
                        self.editor.go(at, extend);
                        self.goal = Some(x);
                    }
                    _ => {
                        self.goal = None;
                        if !self.command(press, shared) {
                            let typed = press.typed().is_some_and(|ch| ch != ' ') || matches!(press.key, Key::Jamo(_));
                            edit_key(&mut self.editor, press, true);
                            if self.editor.text.as_bytes() != before.as_bytes() {
                                self.remember(typed);
                            } else {
                                self.typing = false;
                                if typed {
                                    shared.toast(Tone::Bad, &["This note is full. Files hold up to 240 bytes."]);
                                }
                            }
                        }
                    }
                }
            }
        }
        // Shortcuts also work while the toolbar has the focus.
        if let Some(press) = ui.key() {
            if self.command(press, shared) {
                ui.handled = true;
                ui.touch();
            }
        }
        let layout = Layout::new(face, self.editor.text.as_str(), page.w);
        let length = self.editor.text.as_bytes().len();
        let line = layout.line_of(self.editor.caret);
        if place != self.editor.caret || before.as_bytes() != self.editor.text.as_bytes() {
            // Scroll just enough to keep the caret in view.
            let y = line as i32 * line_h;
            self.offset = self.offset.min(y).max(y + line_h - page.h);
        }
        self.offset = ui.scroll(sheet, layout.used as i32 * line_h + look.u(20), self.offset, line_h);

        if ui.painting() {
            let clip = ui.g.clip;
            ui.g.clip = clip.and(rect(sheet.x, page.y - 2, sheet.w, page.h + 4));
            let (from, to) = self.editor.selection();
            for i in 0..layout.used {
                let (start, end) = layout.range(i, length);
                let y = page.y + i as i32 * line_h - self.offset;
                if y > page.bottom() || y + line_h < page.y {
                    continue;
                }
                let text = self.editor.text.as_str().get(start..end).unwrap_or_default();
                if from < end && to > start && from != to {
                    let a = part(&self.editor, start, from.max(start));
                    let b = part(&self.editor, start, to.min(end));
                    let tail = if text.ends_with('\n') && to >= end { look.u(6) } else { 0 };
                    ui.g.fill(rect(page.x + a, y, (b - a).max(tail), line_h), c.select);
                }
                face.draw(ui.g, &look.ink, page.x, y + look.u(2), text.trim_end_matches('\n'), c.text);
                if i == line && ui.front && reply.focused {
                    let x = page.x + part(&self.editor, start, self.editor.caret);
                    ui.g.fill(rect(x, y + look.u(2), look.u(2).max(1), face.height), c.accent);
                }
            }
            if length == 0 {
                face.draw(ui.g, &look.ink, page.x, page.y + look.u(2), "  Start typing. Ctrl+S saves.", crate::gfx::blend(c.field, c.muted, 150));
            }
            ui.g.clip = clip;
        }

        let text = self.editor.text.as_str();
        let (caret, bytes) = (self.editor.caret, self.editor.text.as_bytes());
        let ahead = bytes.get(..caret).unwrap_or_default();
        let row = 1 + ahead.iter().filter(|&&b| b == b'\n').count();
        let start = ahead.iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1);
        let column = 1 + text.get(start..caret).unwrap_or_default().bytes().filter(|b| b & 0xc0 != 0x80).count();
        let mut left = Text::from("Line ");
        left.number(row as u64).push(", column ").number(column as u64);
        let mut right = Text::EMPTY;
        right.number(self.editor.text.stored() as u64).push(" of 240 bytes   UTF-8   ");
        right.push(if self.dirty() { "Unsaved" } else if self.name.is_empty() { "New" } else { "Saved" });
        status(ui, foot, left.as_str(), right.as_str());
    }
}

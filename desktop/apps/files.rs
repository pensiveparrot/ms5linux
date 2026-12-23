//! File browser over the shared 32-slot volume, with the previous snapshot
//! as a read-only second view for recovery.
use super::{question, status, Answer, Prompt};
use crate::{
    abi::{File, FILE_COUNT},
    desk::holds,
    edit::{Editor, Text},
    gfx::{rect, Rect},
    icons::Icon,
    keys::Key,
    shared::{content, name_of, pack, text_bytes, Content, Name, Request, Shared},
    sys,
    typeface::{text_of, Align},
    ui::{Input, Kind, Ui},
};

#[derive(Clone, Copy)]
enum Dialog {
    None,
    New(Prompt),
    Copy(Prompt),
    Rename(Prompt),
    Restore(Prompt),
    Delete,
}

pub struct Files {
    selected: Name,
    older: bool,
    query: Editor,
    offset: i32,
    dialog: Dialog,
}

/// Indices of matching files in name order. The volume keeps its own order.
fn listing(files: &[File; FILE_COUNT], query: &str) -> ([usize; FILE_COUNT], usize) {
    let mut order = [0; FILE_COUNT];
    let mut used = 0;
    for (i, file) in files.iter().enumerate() {
        let name = name_of(&file.name);
        if name.is_empty() || !(holds(name, query) || holds(text_of(text_bytes(file)), query)) {
            continue;
        }
        let mut at = used;
        while at > 0 {
            let Some(&before) = order.get(at - 1) else { break };
            if files.get(before).is_some_and(|f| f.name <= file.name) {
                break;
            }
            if let Some(slot) = order.get_mut(at) {
                *slot = before;
            }
            at -= 1;
        }
        if let Some(slot) = order.get_mut(at) {
            *slot = i;
        }
        used += 1;
    }
    (order, used)
}

impl Files {
    pub const fn new() -> Self {
        Self { selected: [0; 16], older: false, query: Editor::new(40), offset: 0, dialog: Dialog::None }
    }

    pub fn run(&mut self, ui: &mut Ui, shared: &mut Shared, area: Rect) {
        let covered = !matches!(self.dialog, Dialog::None);
        let real = ui.freeze(covered);
        self.browse(ui, shared, area);
        ui.thaw(real);
        if !covered {
            return;
        }
        let selected = self.selected;
        let name = name_of(&selected);
        let source = if self.older { &shared.previous } else { &shared.files };
        let text = source.iter().find(|f| f.name == selected).map(|f| Text::from(text_of(text_bytes(f)))).unwrap_or(Text::EMPTY);
        // Act on a copy so the dialog can close itself.
        let mut dialog = self.dialog;
        let mut target = None;
        let done = match &mut dialog {
            Dialog::New(prompt) | Dialog::Copy(prompt) | Dialog::Rename(prompt) | Dialog::Restore(prompt) => {
                let answer = prompt.run(ui, area);
                if answer == Answer::Confirm {
                    target = Some(pack(prompt.name()));
                }
                answer != Answer::Waiting
            }
            Dialog::Delete => {
                let detail = "You can restore it from Previous snapshot until the next change to any file.";
                let mut title = Text::from("Delete ");
                title.push(name).push("?");
                match question(ui, area, title.as_str(), detail, "Delete", None) {
                    Some(0) => {
                        shared.outcome(sys::delete(name), "Deleted", name);
                        sys::log(Text::from("deleted ").push(name).as_str());
                        true
                    }
                    Some(_) => true,
                    None => false,
                }
            }
            Dialog::None => true,
        };
        if let Some(target) = target {
            let next = name_of(&target);
            let (result, verb) = match dialog {
                Dialog::New(_) => {
                    if shared.find(next).is_some() {
                        (crate::abi::EXISTS, "Created")
                    } else {
                        shared.ask(Request::Edit(target));
                        self.dialog = Dialog::None;
                        return;
                    }
                }
                Dialog::Rename(_) => (sys::rename(name, next), "Renamed to"),
                Dialog::Restore(_) => (sys::save(next, text.as_bytes(), true), "Restored"),
                _ => (sys::save(next, text.as_bytes(), true), "Copied to"),
            };
            if !shared.outcome(result, verb, next) {
                // Keep the dialog open so the name can be corrected.
                self.dialog = dialog;
                return;
            }
            sys::log(Text::from(verb).push(" ").push(next).as_str());
            self.selected = target;
            self.older = false;
        }
        self.dialog = if done { Dialog::None } else { dialog };
    }

    fn browse(&mut self, ui: &mut Ui, shared: &mut Shared, area: Rect) {
        let look = ui.look;
        let c = look.c;
        let mut area = area;
        let mut bar = area.cut_top(look.u(48));
        ui.box_fill(bar, c.side);
        ui.box_fill(rect(bar.x, bar.bottom() - 1, bar.w, 1), c.line);
        let foot = area.cut_bottom(look.u(26));
        bar = bar.shrink(look.u(8));

        let files = if self.older { &shared.previous } else { &shared.files };
        let (order, used) = listing(files, self.query.text.as_str());
        let mut at = order.iter().take(used).position(|&i| files.get(i).is_some_and(|f| f.name == self.selected));
        if at.is_none() && used != 0 {
            at = Some(0);
        }
        let picked = at.and_then(|i| order.get(i)).and_then(|&i| files.get(i)).copied();
        if let Some(file) = &picked {
            self.selected = file.name;
        }
        let some = picked.is_some();
        let name = picked.map(|f| f.name).unwrap_or_default();
        let kind = picked.map_or(Content::Text, |f| content(text_bytes(&f)));

        // Toolbar.
        let mut open = false;
        let mut restore = false;
        let gap = look.u(6);
        if !self.older {
            for (label, icon, wide, enabled, action) in [
                ("New", Icon::Plus, 76, true, 0),
                ("Open", Icon::Pencil, 82, some, 1),
                ("Copy", Icon::Copy, 82, some, 2),
                ("Rename", Icon::Caret, 98, some, 3),
                ("Delete", Icon::Trash, 92, some, 4),
            ] {
                if ui.button(bar.cut_left(look.u(wide)), Some(icon), label, if action == 0 { Kind::Primary } else { Kind::Plain }, enabled) {
                    match action {
                        0 => self.dialog = Dialog::New(Prompt::new("New note", "Create", "")),
                        1 => open = true,
                        2 => self.dialog = Dialog::Copy(Prompt::new("Copy file", "Copy", name_of(&name))),
                        3 => self.dialog = Dialog::Rename(Prompt::new("Rename file", "Rename", name_of(&name))),
                        _ => self.dialog = Dialog::Delete,
                    }
                }
                bar.cut_left(gap);
            }
        } else {
            restore = ui.button(bar.cut_left(look.u(104)), Some(Icon::Undo), "Restore", Kind::Primary, some);
            ui.skip(4);
        }
        let search = bar.cut_right(look.u(190).min(bar.w));
        if search.w > look.u(70) {
            ui.field(search, &mut self.query, "Search names and text");
        }

        // List on the left, details on the right.
        let mut left = area.cut_left(area.w * 56 / 100);
        left = left.shrink(look.u(8));
        let tabs = left.cut_top(look.u(32));
        let view = ui.segments(tabs, &["Current files", "Previous snapshot"], self.older as usize) == 1;
        if view != self.older {
            self.older = view;
            self.offset = 0;
            ui.touch();
        }
        left.cut_top(look.u(8));
        let row = look.u(44);
        self.offset = ui.scroll(left, used as i32 * row, self.offset, row / 2);
        let list = ui.touchable(rect(left.x, left.y, left.w - look.u(12), left.h), true);
        ui.ring(left, list);
        let mut moved = None;
        if list.focused {
            if let (Some(press), Some(i)) = (ui.key(), at) {
                let last = used - 1;
                moved = match press.key {
                    Key::Up => Some(i.saturating_sub(1)),
                    Key::Down => Some((i + 1).min(last)),
                    Key::Home => Some(0),
                    Key::End => Some(last),
                    Key::PageUp => Some(i.saturating_sub(6)),
                    Key::PageDown => Some((i + 6).min(last)),
                    _ => None,
                };
                match press.key {
                    Key::Delete if !self.older => self.dialog = Dialog::Delete,
                    Key::F(2) if !self.older => self.dialog = Dialog::Rename(Prompt::new("Rename file", "Rename", name_of(&name))),
                    _ => {}
                }
                ui.handled |= moved.is_some();
            }
        }
        if list.clicked && matches!(ui.input, Input::Key(_)) && some {
            // Enter on the focused list acts on the selection.
            if self.older { restore = true } else { open = true }
        }
        let port = core::mem::replace(&mut ui.port, left);
        let clip = ui.g.clip;
        ui.g.clip = clip.and(left);
        for i in 0..used {
            let Some(file) = order.get(i).and_then(|&k| files.get(k)) else { break };
            let line = rect(left.x, left.y + i as i32 * row - self.offset, left.w - look.u(14), row - look.u(3));
            // Hit test before the list area takes the press.
            if matches!(ui.input, Input::Press { .. }) && ui.over(line) {
                moved = Some(i);
                if ui.input == (Input::Press { double: true }) {
                    if self.older { restore = true } else { open = true }
                }
            }
            if ui.painting() && !line.and(ui.g.clip).is_empty() {
                if at == Some(i) {
                    ui.g.plate(line, look.u(6), c.select);
                    ui.g.outline(line, look.u(6), if list.focused { c.accent } else { c.line });
                } else if ui.over(line) {
                    ui.g.plate(line, look.u(6), c.hover);
                }
                let (what, icon) = content(text_bytes(file)).describe();
                let size = look.u(30);
                ui.icon(icon, rect(line.x + look.u(8), line.y + (line.h - size) / 2, size, size), c.text);
                let room = rect(line.x + look.u(46), line.y, line.w - look.u(116), line.h);
                ui.pair(room, name_of(&file.name), what);
                let mut size = Text::EMPTY;
                size.number(text_bytes(file).len() as u64).push(" B");
                ui.styled(&look.small, rect(line.right() - look.u(70), line.y, look.u(60), line.h), size.as_str(), c.muted, Align::Right);
            }
        }
        ui.g.clip = clip;
        ui.port = port;
        if matches!(ui.input, Input::Move) && ui.over(left) {
            ui.touch(); // rows light up under the pointer
        }
        if let Some(file) = moved.and_then(|i| order.get(i)).and_then(|&i| files.get(i)) {
            self.selected = file.name;
            let top = moved.unwrap_or(0) as i32 * row;
            self.offset = self.offset.min(top).max(top + row - left.h);
            ui.touch();
        }
        if used == 0 {
            let message = if !self.query.text.is_empty() {
                "Nothing matches your search"
            } else if self.older && !shared.has_previous {
                "No earlier snapshot in this session yet"
            } else {
                "No files yet. Choose New to write one."
            };
            ui.text(rect(left.x, left.y, left.w, look.u(80)), message, c.muted, Align::Center);
        }

        // Details.
        ui.box_fill(rect(area.x, area.y, 1, area.h), c.line);
        let mut side = area.shrink(look.u(14));
        if let Some(file) = &picked {
            let (what, icon) = kind.describe();
            let head = side.cut_top(look.u(58));
            let size = look.u(48);
            ui.icon(icon, rect(head.x, head.y, size, size), c.text);
            let room = rect(head.x + size + look.u(12), head.y, head.w - size - look.u(12), size);
            ui.styled(&look.title, rect(room.x, room.y, room.w, look.u(28)), name_of(&file.name), c.text, Align::Left);
            ui.note(rect(room.x, room.y + look.u(28), room.w, look.u(18)), what);
            side.cut_top(look.u(4));
            let actions = side.cut_bottom(look.u(36));
            let body = text_bytes(file);
            let text = Text::from_file(body);
            let sheet = side;
            if ui.painting() {
                ui.g.plate(sheet, look.u(6), c.field);
                ui.g.outline(sheet, look.u(6), c.line);
            }
            let inner = sheet.shrink(look.u(10));
            let mut rest = text.as_str();
            let mut y = inner.y;
            while !rest.is_empty() && y + look.body.height <= inner.bottom() {
                let line = crate::ui::wrap(&look.body, rest, inner.w);
                if ui.painting() {
                    look.body.draw(ui.g, &look.ink, inner.x, y, line.trim_ascii_end(), c.text);
                }
                y += look.body.height;
                rest = rest.get(line.len()..).unwrap_or_default();
            }
            let line = rect(actions.x, actions.y + look.u(6), actions.w, actions.h - look.u(6));
            let current = shared.find(name_of(&file.name)).map(|f| text_bytes(f) == body);
            let note = if self.older {
                match current {
                    None => "Missing from current files",
                    Some(true) => "Same as the current file",
                    Some(false) => "Current file has different text",
                }
            } else {
                match kind {
                    Content::Text => "Double-click to edit",
                    Content::Plan => "Open in Virtual Machines",
                    Content::Disk => "Use vm media in the terminal",
                    Content::Config => "Restored at startup",
                }
            };
            ui.note(line, note);
        } else {
            ui.text(side, "Select a file to preview it", c.muted, Align::Center);
        }

        // Status.
        let (count, bytes) = shared.used();
        let mut summary = Text::EMPTY;
        summary.number(count as u64).push(" of 32 files   ").grouped(bytes as u64).push(" of 7,680 bytes");
        let mut place = Text::from(if shared.info.live != 0 { "Live RAM volume   generation " } else { "Disk volume   generation " });
        place.number(shared.generation as u64);
        status(ui, foot, summary.as_str(), place.as_str());

        // Shortcuts that work anywhere in the window.
        if let Some(press) = ui.key() {
            if press.ctrl(b'n') {
                self.dialog = Dialog::New(Prompt::new("New note", "Create", ""));
                ui.handled = true;
            } else if press.key == Key::F(5) {
                shared.refresh();
                ui.handled = true;
            }
        }
        if open {
            match kind {
                Content::Plan => shared.ask(Request::Plan(name)),
                _ => shared.ask(Request::Edit(name)),
            }
        }
        if restore {
            let missing = shared.find(name_of(&name)).is_none();
            let text = picked.map(|f| Text::from(text_of(text_bytes(&f)))).unwrap_or(Text::EMPTY);
            if missing {
                if shared.outcome(sys::save(name_of(&name), text.as_bytes(), true), "Restored", name_of(&name)) {
                    sys::log(Text::from("Restored ").push(name_of(&name)).as_str());
                    self.older = false;
                }
            } else {
                let mut start = Text::from(name_of(&name));
                if start.as_bytes().len() <= 12 {
                    start.push(".old");
                }
                self.dialog = Dialog::Restore(Prompt::new("Restore as a copy", "Restore", start.as_str()));
            }
        }
    }
}

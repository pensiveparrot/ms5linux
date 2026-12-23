//! Dialog that picks a file to open or a place to save one.
use super::{dialog, escaped};
use crate::{
    abi,
    edit::{Editor, Text},
    gfx::{rect, Rect},
    icons::Icon,
    keys::Key,
    listing::{Column, Listing},
    path::Path,
    shared::{allowed, sort_of, Shared},
    sys,
    typeface::{text_of, Align},
    ui::{Input, Kind, Ui},
};

pub struct Chooser {
    pub list: Listing,
    folder: Path,
    name: Editor,
    saving: bool,
    offset: i32,
    at: usize,
    /// Changes that the list shows.
    seen: u64,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Chosen {
    Waiting,
    Cancel,
    Path(Path),
}

impl Chooser {
    pub const fn new() -> Self {
        Self { list: Listing::new(), folder: Path::TOP, name: Editor::new(255), saving: false, offset: 0, at: usize::MAX, seen: 0 }
    }

    pub fn begin(&mut self, folder: Path, name: Option<&str>, shared: &mut Shared) {
        self.saving = name.is_some();
        self.name.set(name.unwrap_or_default());
        let dot = self.name.text.as_bytes().iter().rposition(|&b| b == b'.').filter(|&i| i != 0);
        self.name.anchor = 0;
        self.name.caret = dot.unwrap_or(self.name.caret);
        self.enter(folder, shared);
    }

    fn enter(&mut self, folder: Path, shared: &mut Shared) {
        let from = self.folder;
        let result = self.list.load(&folder, None, false, &|row| !row.name.starts_with('.'));
        if result != abi::OK {
            // Fall back to a place that always exists.
            shared.complain(result);
            if !folder.is_top() {
                self.enter(folder.parent(), shared);
            }
            return;
        }
        self.list.sort(Column::Name, false);
        (self.folder, self.offset, self.seen) = (folder, 0, shared.info.home);
        // Going up keeps the folder just left selected.
        self.at = if from.parent() == folder { self.list.find(text_of(from.name())).unwrap_or(usize::MAX) } else { usize::MAX };
    }

    /// Go to a folder, or return the path of a file.
    fn settle(&mut self, path: Path, shared: &mut Shared) -> Chosen {
        let mut request = abi::Request { path, ..abi::NO_REQUEST };
        let found = sys::tree(abi::STAT, &mut request, &mut []) == abi::OK;
        if found && request.kind == abi::DIRECTORY {
            self.enter(path, shared);
            if !self.saving {
                self.name.set("");
            }
            return Chosen::Waiting;
        }
        if !found && !self.saving {
            shared.complain(abi::ABSENT);
            return Chosen::Waiting;
        }
        Chosen::Path(path)
    }

    pub fn run(&mut self, ui: &mut Ui, shared: &mut Shared, area: Rect) -> Chosen {
        if self.seen != shared.info.home {
            let folder = self.folder;
            self.enter(folder, shared);
        }
        let mut inner = dialog(ui, area, 520, 420);
        let look = ui.look;
        let c = look.c;
        ui.styled(&look.title, inner.cut_top(look.u(32)), if self.saving { "Save as" } else { "Open" }, c.text, Align::Left);
        let mut chosen = Chosen::Waiting;

        // Name and buttons come first in the focus order.
        let mut foot = inner.cut_bottom(look.u(34));
        inner.cut_bottom(look.u(8));
        let field = inner.cut_bottom(look.u(34));
        inner.cut_bottom(look.u(8));
        let entered = ui.field(field, &mut self.name, if self.saving { "File name" } else { "File name or path" });
        let typed = self.name.text;
        let path = Path::resolve(&self.folder, typed.as_bytes());
        let good = !typed.is_empty() && path.is_some_and(|p| {
            let direct = !typed.as_bytes().iter().any(|&b| b == b'/' || b == b'~');
            !self.saving || !direct || allowed(&p.parent(), text_of(p.name()))
        });
        let action = if self.saving { "Save" } else { "Open" };
        let confirmed = ui.button(foot.cut_right(look.u(96)), Some(Icon::Check), action, Kind::Primary, good);
        foot.cut_right(look.u(8));
        let cancel = ui.button(foot.cut_right(look.u(88)), None, "Cancel", Kind::Plain, true) || escaped(ui);
        let home = Path::from(b"/home");
        let up = ui.button(foot.cut_left(look.u(34)), Some(Icon::Up), "", Kind::Plain, !self.folder.is_top());
        foot.cut_left(look.u(6));
        if ui.button(foot.cut_left(look.u(84)), Some(Icon::Home), "Home", Kind::Plain, shared.info.home != 0 && self.folder != home) {
            self.enter(home, shared);
        }
        if up {
            let parent = self.folder.parent();
            self.enter(parent, shared);
        }
        if (confirmed || entered) && good {
            if let Some(path) = path {
                chosen = self.settle(path, shared);
            }
        }

        let mut place = Text::from("In ");
        place.push(text_of(self.folder.as_bytes()));
        ui.note(inner.cut_top(look.u(20)), place.as_str());
        inner.cut_top(look.u(4));
        let row = look.u(28);
        if ui.painting() {
            ui.g.plate(inner, look.u(6), c.field);
            ui.g.outline(inner, look.u(6), c.line);
        }
        let view = inner.shrink(2);
        self.offset = ui.scroll(view, self.list.count as i32 * row, self.offset, row);
        let list = ui.typing(rect(view.x, view.y, view.w - look.u(12), view.h), true);
        ui.ring(inner, list);
        let mut open = None;
        let last = self.list.count.saturating_sub(1);
        if let (true, Some(press), true) = (list.focused, ui.key(), self.list.count != 0) {
            let next = match press.key {
                Key::Down => Some(if self.at > last { 0 } else { (self.at + 1).min(last) }),
                Key::Up => Some(self.at.saturating_sub(1).min(last)),
                Key::Home => Some(0),
                Key::End => Some(last),
                Key::PageDown => Some((self.at.min(last) + 8).min(last)),
                Key::PageUp => Some(self.at.min(last).saturating_sub(8)),
                _ => None,
            };
            if let Some(next) = next {
                self.at = next;
                let top = next as i32 * row;
                self.offset = self.offset.min(top).max(top + row - view.h);
                ui.handled = true;
            } else if press.key == Key::Enter {
                open = Some(self.at);
                ui.handled = true;
            }
        }
        if let (true, Input::Press { double }) = (list.held, ui.input) {
            let index = ((ui.y - view.y + self.offset).max(0) / row.max(1)) as usize;
            if index < self.list.count {
                self.at = index;
                if double {
                    open = Some(index);
                }
            }
        }
        if ui.input == Input::Move && ui.over(view) {
            ui.touch();
        }
        let clip = ui.g.clip;
        ui.g.clip = clip.and(view);
        let first = (self.offset / row.max(1)).max(0) as usize;
        let mut taken = None;
        for i in first..self.list.count.min(first + (view.h / row.max(1)) as usize + 2) {
            let Some(item) = self.list.get(i) else { break };
            let line = rect(view.x + 2, view.y + i as i32 * row - self.offset, view.w - look.u(16), row);
            if ui.painting() {
                if self.at == i {
                    ui.g.plate(line, look.u(5), c.select);
                } else if ui.over(line) {
                    ui.g.plate(line, look.u(5), c.hover);
                }
                let size = look.u(20);
                let (_, icon) = if item.item.kind == abi::SETTING { ("", Icon::Config) } else { sort_of(item.folder(), item.name) };
                ui.icon(icon, rect(line.x + look.u(6), line.y + (line.h - size) / 2, size, size), c.text);
                ui.text(rect(line.x + look.u(34), line.y, line.w - look.u(110), line.h), item.name, c.text, Align::Left);
                if !item.folder() {
                    let mut size = Text::EMPTY;
                    size.size(item.item.size);
                    ui.styled(&look.small, rect(line.right() - look.u(76), line.y, look.u(70), line.h), size.as_str(), c.muted, Align::Right);
                }
            }
            if self.at == i && !item.folder() && (list.held || open == Some(i) || ui.handled) {
                taken = Some(Text::from(item.name));
            }
        }
        ui.g.clip = clip;
        if self.list.count == 0 {
            ui.text(view, "This folder is empty", c.muted, Align::Center);
        }
        // Choosing a file fills in its name.
        if let Some(name) = taken.filter(|_| ui.input != Input::Paint) {
            self.name.set(name.as_str());
        }
        if let Some(path) = open.and_then(|i| self.list.get(i)).and_then(|item| self.folder.join(item.name.as_bytes())) {
            ui.touch();
            chosen = self.settle(path, shared);
        }
        if cancel { Chosen::Cancel } else { chosen }
    }
}

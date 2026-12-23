//! Plain text editor for files of any folder. Unsaved work is copied to a
//! draft every few seconds, so it survives a crash or a forced restart.
use super::{chooser::{Chooser, Chosen}, question, status, Popup};
use crate::{
    abi,
    desk::SECOND,
    document::{visible, Document, Format},
    edit::{Editor, Text},
    gfx::{blend, rect, Rect},
    icons::Icon,
    keys::{Key, Press},
    path::Path,
    shared::{content, App, Content, Request, Shared, Tone},
    sys,
    typeface::{text_of, Align, Face},
    ui::{Input, Kind, Look, Ui},
};

#[derive(Clone, Copy, PartialEq)]
enum Next {
    Close,
    /// Start a new note for this folder, or for the documents.
    New(Option<Path>),
    Load(Path),
}

#[derive(Clone, Copy, PartialEq)]
enum Dialog {
    None,
    Open,
    SaveAs(Option<Next>),
    /// Ask before replacing another file.
    Replace(Path, Option<Next>),
    Unsaved(Next),
    /// The file changed since it was opened.
    Changed(Option<Next>),
    Recover,
}

struct Finder {
    find: Editor,
    with: Editor,
    open: bool,
    replacing: bool,
    exact: bool,
    /// Matches, and the place of the current one, for a revision and caret.
    tally: (usize, usize),
    counted: (u64, usize, usize, bool),
}

const DRAFTS: &[u8] = b"/home/.drafts";
const DRAFT: &[u8] = b"/home/.drafts/notepad";
const DRAFT_TAG: &[u8] = b"MS5DRAFT1 ";

pub struct Notes {
    pub doc: Document,
    pub scratch: &'static mut [u8],
    pub chooser: Chooser,
    path: Option<Path>,
    /// Folder that the save dialog starts in.
    folder: Option<Path>,
    /// Identifies the file contents that the text started from.
    tag: u64,
    format: Format,
    dialog: Dialog,
    popup: Option<Popup>,
    finder: Finder,
    /// The next pass gives the focus to the search field or to the text.
    wanted: Option<bool>,
    /// Letters of different widths instead of columns.
    flowing: bool,
    /// Escape lets the next Tab leave the text instead of indenting.
    leaving: bool,
    offset: i32,
    /// Height of the page in the last pass.
    height: i32,
    goal: Option<i32>,
    /// Revision in the draft, zero without one, and when to write the next.
    drafted: u64,
    due: u64,
    seen: u64,
}

fn stat(path: &Path) -> Result<abi::Request, usize> {
    let mut request = abi::Request { path: *path, ..abi::NO_REQUEST };
    match sys::tree(abi::STAT, &mut request, &mut []) {
        abi::OK => Ok(request),
        error => Err(error),
    }
}

fn remove(path: &[u8]) {
    let mut request = abi::Request { path: Path::from(path), ..abi::NO_REQUEST };
    sys::tree(abi::REMOVE, &mut request, &mut []);
}

impl Notes {
    pub const fn new() -> Self {
        Self {
            doc: Document::new(),
            scratch: &mut [],
            chooser: Chooser::new(),
            path: None,
            folder: None,
            tag: 0,
            format: Format { crlf: false, mark: false },
            dialog: Dialog::None,
            popup: None,
            finder: Finder {
                find: Editor::new(200),
                with: Editor::new(200),
                open: false,
                replacing: false,
                exact: false,
                tally: (0, 0),
                counted: (0, 0, 0, false),
            },
            wanted: None,
            flowing: false,
            leaving: false,
            offset: 0,
            height: 0,
            goal: None,
            drafted: 0,
            due: 0,
            seen: 0,
        }
    }

    pub fn may_close(&mut self) -> bool {
        if self.doc.dirty() {
            self.dialog = Dialog::Unsaved(Next::Close);
            return false;
        }
        self.reset();
        true
    }

    fn name(&self) -> &str {
        self.path.as_ref().map_or("untitled", |path| text_of(path.name()))
    }

    pub fn caption(&self, title: &mut Text) {
        title.push("  -  ").push(self.name()).push(if self.doc.dirty() { " *" } else { "" });
    }

    fn reset(&mut self) {
        self.doc.set("");
        (self.path, self.tag, self.format) = (None, 0, Format::default());
        (self.offset, self.goal, self.dialog, self.popup) = (0, None, Dialog::None, None);
        self.finder.open = false;
        self.forget_draft();
    }

    // --- Files -----------------------------------------------------------

    /// Start a new note. The folder is where it will be saved.
    pub fn compose(&mut self, folder: Option<Path>) {
        if self.dialog == Dialog::Recover {
            return; // new text would replace the draft, so this comes first
        }
        if self.doc.dirty() {
            self.dialog = Dialog::Unsaved(Next::New(folder));
        } else {
            self.reset();
            self.folder = folder;
        }
    }

    pub fn load(&mut self, path: Path, shared: &mut Shared) {
        if self.dialog == Dialog::Recover {
            return;
        }
        if self.doc.dirty() {
            self.dialog = Dialog::Unsaved(Next::Load(path));
            return;
        }
        match self.fetch(&path, 0) {
            Ok(()) => {
                self.folder = Some(path.parent());
                sys::log(Text::from("edit ").push(text_of(path.as_bytes())).as_str());
            }
            Err(message) => shared.toast(Tone::Bad, &[message]),
        }
    }

    /// Read a file into the editor. On failure the editor becomes empty.
    fn fetch(&mut self, path: &Path, caret: usize) -> Result<(), &'static str> {
        let info = stat(path).map_err(crate::shared::problem)?;
        if info.kind == abi::DIRECTORY {
            return Err("That is a folder. Open it in Files.");
        }
        if info.size > self.doc.capacity() as u64 {
            return Err("Notepad opens files of up to 4 MB.");
        }
        self.reset();
        let mut request = abi::Request { path: *path, ..abi::NO_REQUEST };
        match sys::tree(abi::READ, &mut request, self.doc.room()) {
            abi::OK => {}
            error => return Err(crate::shared::problem(error)),
        }
        let settings = info.kind == abi::SETTING;
        let archive = settings && content(self.doc.room().get(..request.length as usize).unwrap_or_default()) == Content::Disk;
        let format = self.doc.adopt(request.length as usize, 0).filter(|_| !archive);
        let Some(format) = format else {
            self.doc.set("");
            return Err(if archive { "Disk archives open through vm media in the terminal." } else { "This is not a text file, so Notepad left it alone." });
        };
        self.doc.go(caret, false);
        // Hangul needs more room than a column offers.
        self.flowing |= self.doc.as_bytes().iter().any(|b| matches!(b, 0xea..=0xed));
        (self.path, self.tag, self.format) = (Some(*path), request.tag, format);
        Ok(())
    }

    /// Bytes to store: the text in the file's own line endings.
    fn encode(&mut self) -> Option<&mut [u8]> {
        if self.format == Format::default() {
            return Some(self.doc.with_header(b""));
        }
        let mut used = 0;
        let mark: &[u8] = if self.format.mark { "\u{feff}".as_bytes() } else { b"" };
        for &byte in mark.iter().chain(self.doc.as_bytes()) {
            if byte == b'\n' && self.format.crlf {
                *self.scratch.get_mut(used)? = b'\r';
                used += 1;
            }
            *self.scratch.get_mut(used)? = byte;
            used += 1;
        }
        self.scratch.get_mut(..used)
    }

    fn write(&mut self, shared: &mut Shared, path: &Path, how: usize) -> usize {
        let mut request = abi::Request { path: *path, tag: self.tag, ..abi::NO_REQUEST };
        let Some(data) = self.encode() else { return abi::TOO_LARGE };
        let result = sys::tree(abi::WRITE | how, &mut request, data);
        shared.refresh();
        if result != abi::OK {
            return result;
        }
        self.seen = shared.info.home;
        (self.path, self.tag, self.folder) = (Some(*path), request.tag, Some(path.parent()));
        self.doc.mark_saved();
        self.forget_draft();
        let kept = shared.kept();
        shared.toast(Tone::Good, &["Saved ", text_of(path.name()), ". ", kept, "."]);
        sys::log(Text::from("saved ").push(text_of(path.as_bytes())).as_str());
        abi::OK
    }

    /// Save under the current name, or ask for one first.
    fn save(&mut self, shared: &mut Shared, then: Option<Next>) {
        let Some(path) = self.path else { return self.save_as(shared, then) };
        match self.write(shared, &path, abi::MATCH) {
            abi::OK => self.follow(shared, then),
            abi::CHANGED => self.dialog = Dialog::Changed(then),
            abi::ABSENT => self.save_as(shared, then),
            error => {
                self.dialog = Dialog::None;
                shared.complain(error);
            }
        }
    }

    fn save_as(&mut self, shared: &mut Shared, then: Option<Next>) {
        let folder = self.folder.unwrap_or_else(|| shared.documents());
        let name = if self.path.is_some() { Text::from(self.name()) } else { Text::from("note.txt") };
        self.chooser.begin(folder, Some(name.as_str()), shared);
        self.dialog = Dialog::SaveAs(then);
    }

    fn follow(&mut self, shared: &mut Shared, then: Option<Next>) {
        self.dialog = Dialog::None;
        match then {
            Some(Next::Close) => shared.ask(Request::Close(App::Notes)),
            Some(Next::New(folder)) => self.compose(folder),
            Some(Next::Load(path)) => self.load(path, shared),
            None => {}
        }
    }

    // --- Drafts ----------------------------------------------------------

    fn forget_draft(&mut self) {
        if self.drafted != 0 {
            remove(DRAFT);
        }
        (self.drafted, self.due) = (0, 0);
    }

    fn write_draft(&mut self) {
        let mut request = abi::Request { path: Path::from(DRAFTS), ..abi::NO_REQUEST };
        sys::tree(abi::FOLDER, &mut request, &mut []);
        // Tag, line ending and mark, then the path. A new note has none.
        let mut head = [0; 640];
        let mut flags = Text::EMPTY;
        flags.number(self.tag).push(if self.format.crlf { " 1" } else { " 0" }).push(if self.format.mark { "1 " } else { "0 " });
        let path = self.path.unwrap_or(Path::TOP);
        let mut used = 0;
        for (slot, byte) in head.iter_mut().zip(DRAFT_TAG.iter().chain(flags.as_bytes()).chain(path.as_bytes()).chain(b"\n")) {
            *slot = *byte;
            used += 1;
        }
        request.path = Path::from(DRAFT);
        let revision = self.doc.revision;
        let data = self.doc.with_header(head.get(..used).unwrap_or_default());
        if sys::tree(abi::WRITE, &mut request, data) == abi::OK {
            self.drafted = revision;
        }
    }

    /// Offer the draft of an interrupted session.
    pub fn check_draft(&mut self) -> bool {
        let found = stat(&Path::from(DRAFT)).is_ok_and(|info| info.size != 0);
        if found {
            self.dialog = Dialog::Recover;
        }
        found
    }

    fn recover(&mut self, shared: &mut Shared) {
        let mut request = abi::Request { path: Path::from(DRAFT), ..abi::NO_REQUEST };
        if sys::tree(abi::READ, &mut request, self.doc.room()) != abi::OK {
            return shared.complain(abi::DAMAGED);
        }
        let data = self.doc.room().get(..request.length as usize).unwrap_or_default();
        let head = data.iter().position(|&b| b == b'\n').unwrap_or(data.len());
        let mut words = data.get(..head).and_then(|h| h.strip_prefix(DRAFT_TAG)).unwrap_or_default().splitn(3, |&b| b == b' ');
        let tag = words.next().unwrap_or_default().iter().fold(0u64, |n, &b| n.wrapping_mul(10).wrapping_add((b.wrapping_sub(b'0')) as u64));
        let flags = words.next().unwrap_or_default();
        let format = Format { crlf: flags.first() == Some(&b'1'), mark: flags.get(1) == Some(&b'1') };
        let path = Path::from(words.next().unwrap_or_default());
        if self.doc.adopt(request.length as usize, head + 1).is_none() {
            self.doc.set("");
            return shared.complain(abi::DAMAGED);
        }
        self.doc.mark_unsaved();
        self.path = Some(path).filter(|p| !p.is_top());
        (self.tag, self.format, self.folder) = (tag, format, self.path.map(|p| p.parent()));
        (self.drafted, self.due) = (self.doc.revision, 0);
        sys::log("recovered draft");
    }

    /// Runs several times per second. Returns true if the window changed.
    pub fn tick(&mut self, ticks: u64, shared: &mut Shared, open: bool) -> bool {
        if self.dialog == Dialog::Recover {
            return false;
        }
        if self.doc.dirty() && self.doc.revision != self.drafted && shared.info.home != 0 {
            if self.due == 0 {
                self.due = ticks + 3 * SECOND;
            } else if ticks >= self.due {
                self.due = 0;
                self.write_draft();
                shared.refresh();
                self.seen = shared.info.home;
            }
        } else if !self.doc.dirty() {
            if self.drafted != 0 {
                self.forget_draft();
            }
            // Show the new contents when another program saved the file.
            if let (Some(path), true, true) = (self.path, open, self.seen != shared.info.home) {
                self.seen = shared.info.home;
                if stat(&path).is_ok_and(|info| info.tag != self.tag) {
                    let (caret, offset) = (self.doc.caret, self.offset);
                    if let Err(message) = self.fetch(&path, caret) {
                        shared.toast(Tone::Bad, &[message]);
                    }
                    self.offset = offset;
                    return true;
                }
            }
        }
        false
    }

    // --- Window ----------------------------------------------------------

    pub fn run(&mut self, ui: &mut Ui, shared: &mut Shared, area: Rect) {
        let covered = self.dialog != Dialog::None || self.popup.is_some();
        let real = ui.freeze(covered);
        self.edit(ui, shared, area);
        ui.thaw(real);
        if !covered {
            return;
        }
        if let Some(mut popup) = self.popup {
            let some = !self.doc.selected().is_empty();
            let items = [
                ("Cut", Icon::Cut, "Ctrl+X", some),
                ("Copy", Icon::Copy, "Ctrl+C", some),
                ("Paste", Icon::Paste, "Ctrl+V", !ui.clip.as_str().is_empty()),
                ("Select all", Icon::Check, "Ctrl+A", self.doc.len() != 0),
                ("Undo", Icon::Undo, "Ctrl+Z", self.doc.can_undo()),
                ("Redo", Icon::Redo, "Ctrl+Y", self.doc.can_redo()),
            ];
            let picked = popup.run(ui, area, &items);
            self.popup = Some(popup);
            if let Some(picked) = picked {
                self.popup = None;
                match picked {
                    0 => self.cut(ui, shared),
                    1 => {
                        self.copy(ui, shared);
                    }
                    2 => self.paste(ui, shared),
                    3 => self.doc.select_all(),
                    4 => self.doc.undo(),
                    5 => self.doc.redo(),
                    _ => {}
                }
            }
            return;
        }
        match self.dialog {
            Dialog::None => {}
            Dialog::Open => match self.chooser.run(ui, shared, area) {
                Chosen::Waiting => {}
                Chosen::Cancel => self.dialog = Dialog::None,
                Chosen::Path(path) => {
                    self.dialog = Dialog::None;
                    self.load(path, shared);
                }
            },
            Dialog::SaveAs(then) => match self.chooser.run(ui, shared, area) {
                Chosen::Waiting => {}
                Chosen::Cancel => self.dialog = Dialog::None,
                Chosen::Path(path) => {
                    let result = self.write(shared, &path, if self.path == Some(path) { abi::MATCH } else { abi::CREATE });
                    match result {
                        abi::OK => self.follow(shared, then),
                        abi::EXISTS | abi::CHANGED => self.dialog = Dialog::Replace(path, then),
                        error => shared.complain(error),
                    }
                }
            },
            Dialog::Replace(path, then) => {
                let mut title = Text::from("Replace ");
                title.push(text_of(path.name())).push("?");
                match question(ui, area, title.as_str(), "A file with this name is already there. Its contents will be lost.", "Replace", None) {
                    Some(0) => match self.write(shared, &path, 0) {
                        abi::OK => self.follow(shared, then),
                        error => {
                            self.dialog = Dialog::SaveAs(then);
                            shared.complain(error);
                        }
                    },
                    Some(_) => self.dialog = Dialog::SaveAs(then),
                    None => {}
                }
            }
            Dialog::Unsaved(next) => {
                let mut title = Text::from("Save changes to ");
                title.push(if self.path.is_some() { self.name() } else { "this note" }).push("?");
                match question(ui, area, title.as_str(), "Your latest edits exist only in this window.", "Save", Some("Discard")) {
                    Some(0) => {
                        self.dialog = Dialog::None;
                        self.save(shared, Some(next));
                    }
                    Some(1) => {
                        self.reset();
                        self.follow(shared, Some(next));
                    }
                    Some(_) => self.dialog = Dialog::None,
                    None => {}
                }
            }
            Dialog::Changed(then) => {
                let mut title = Text::from(self.name());
                let gone = self.path.is_none_or(|path| stat(&path).is_err());
                title.push(if gone { " was moved or deleted" } else { " changed on disk" });
                let detail = if gone { "Save it here again, or choose another place." } else { "Another program saved this file after you opened it. Replacing it discards those changes." };
                match question(ui, area, title.as_str(), detail, if gone { "Save" } else { "Replace" }, Some("Save as")) {
                    Some(0) => {
                        self.dialog = Dialog::None;
                        if let Some(path) = self.path {
                            match self.write(shared, &path, 0) {
                                abi::OK => self.follow(shared, then),
                                error => shared.complain(error),
                            }
                        }
                    }
                    Some(1) => self.save_as(shared, then),
                    Some(_) => self.dialog = Dialog::None,
                    None => {}
                }
            }
            Dialog::Recover => {
                let detail = "Notepad stopped before you saved. The draft holds your text from a few seconds earlier.";
                match question(ui, area, "Recover unsaved text?", detail, "Recover", Some("Discard")) {
                    Some(0) => {
                        self.dialog = Dialog::None;
                        self.recover(shared);
                    }
                    Some(1) => {
                        self.dialog = Dialog::None;
                        self.drafted = 1;
                        self.forget_draft();
                    }
                    Some(_) => {
                        self.dialog = Dialog::None;
                        shared.toast(Tone::Good, &["The draft stays until you write something new."]);
                    }
                    None => {}
                }
            }
        }
    }

    fn face<'l>(&self, look: &'l Look) -> &'l Face {
        if self.flowing { &look.body } else { &look.mono }
    }

    fn copy(&mut self, ui: &mut Ui, shared: &mut Shared) -> bool {
        let text = self.doc.selected();
        let done = !text.is_empty() && ui.clip.set(text);
        if !text.is_empty() && !done {
            shared.toast(Tone::Bad, &["The selection is too large for the clipboard."]);
        }
        done
    }

    fn cut(&mut self, ui: &mut Ui, shared: &mut Shared) {
        if self.copy(ui, shared) {
            self.doc.insert("", false);
        }
    }

    fn paste(&mut self, ui: &mut Ui, shared: &mut Shared) {
        if !ui.clip.as_str().is_empty() && !self.doc.insert(ui.clip.as_str(), false) {
            shared.toast(Tone::Bad, &["The clipboard text does not fit. Notepad holds up to 4 MB."]);
        }
    }

    fn command(&mut self, ui: &mut Ui, press: Press, shared: &mut Shared) -> bool {
        let shift = press.mods.shift;
        if press.ctrl(b's') && shift {
            self.save_as(shared, None);
        } else if press.ctrl(b's') {
            self.save(shared, None);
        } else if press.ctrl(b'n') {
            self.compose(self.folder);
        } else if press.ctrl(b'o') {
            self.choose(shared);
        } else if press.ctrl(b'z') && !shift {
            self.doc.undo();
        } else if press.ctrl(b'y') || press.ctrl(b'z') {
            self.doc.redo();
        } else if press.ctrl(b'c') {
            self.copy(ui, shared);
        } else if press.ctrl(b'x') {
            self.cut(ui, shared);
        } else if press.ctrl(b'v') {
            self.paste(ui, shared);
        } else if press.ctrl(b'f') || press.ctrl(b'h') {
            self.search(press.ctrl(b'h'));
        } else if press.key == Key::F(3) && self.finder.open {
            self.jump(!shift, shared);
        } else {
            return false;
        }
        true
    }

    fn choose(&mut self, shared: &mut Shared) {
        let folder = self.folder.unwrap_or_else(|| shared.documents());
        self.chooser.begin(folder, None, shared);
        self.dialog = Dialog::Open;
    }

    fn search(&mut self, replacing: bool) {
        let chosen = self.doc.selected();
        if !chosen.is_empty() && chosen.len() < 100 && !chosen.bytes().any(|b| b < b' ') {
            let chosen = Text::from(chosen);
            self.finder.find.set(chosen.as_str());
        }
        self.finder.find.select_all();
        self.finder.open = true;
        self.finder.replacing |= replacing;
        self.wanted = Some(true);
    }

    fn jump(&mut self, forward: bool, shared: &mut Shared) {
        let query = self.finder.find.text;
        let (from, to) = self.doc.selection();
        match self.doc.find(if forward { to } else { from }, query.as_str(), self.finder.exact, forward) {
            Some(at) => {
                self.doc.go(at, false);
                self.doc.go(at + query.as_bytes().len(), true);
            }
            None if !query.is_empty() => shared.toast(Tone::Bad, &["Nothing matches ", query.as_str(), "."]),
            None => {}
        }
    }

    /// The selection is exactly one match.
    fn on_match(&self) -> bool {
        let (query, chosen) = (self.finder.find.text.as_bytes(), self.doc.selected().as_bytes());
        !query.is_empty() && if self.finder.exact { chosen == query } else { chosen.eq_ignore_ascii_case(query) }
    }

    fn find_bar(&mut self, ui: &mut Ui, shared: &mut Shared, area: &mut Rect) {
        const CONTROLS: u16 = 9;
        if !self.finder.open {
            return ui.skip(CONTROLS);
        }
        let look = ui.look;
        let c = look.c;
        let mut bar = area.cut_top(look.u(if self.finder.replacing { 78 } else { 42 }));
        ui.box_fill(bar, c.side);
        ui.box_fill(rect(bar.x, bar.bottom() - 1, bar.w, 1), c.line);
        bar = bar.shrink(look.u(6));
        let mut line = bar.cut_top(look.u(30));
        let gap = look.u(6);
        let close = line.cut_right(look.u(30));
        line.cut_right(gap);
        let next = line.cut_right(look.u(30));
        let previous = line.cut_right(look.u(34));
        line.cut_right(gap);
        let tally = line.cut_right(look.u(84));
        let exact = line.cut_right(look.u(40));
        line.cut_right(gap);
        let before = self.finder.find.text;
        let press = ui.key();
        if self.wanted == Some(true) {
            ui.focus_next();
            self.wanted = None;
        }
        if ui.field(line, &mut self.finder.find, "Find in this file") {
            self.jump(!press.is_some_and(|p| p.mods.shift), shared);
        }
        if ui.button(exact, None, "Aa", if self.finder.exact { Kind::Primary } else { Kind::Plain }, true) {
            self.finder.exact = !self.finder.exact;
        }
        if before.as_bytes() != self.finder.find.text.as_bytes() {
            // Follow the query as it is typed, from the current match on.
            let start = self.doc.selection().0;
            let query = self.finder.find.text;
            match self.doc.find(start, query.as_str(), self.finder.exact, true) {
                Some(at) => {
                    self.doc.go(at, false);
                    self.doc.go(at + query.as_bytes().len(), true);
                }
                None => self.doc.go(start, false),
            }
        }
        if ui.button(rect(previous.x, previous.y, look.u(30), previous.h), Some(Icon::Previous), "", Kind::Plain, true) {
            self.jump(false, shared);
        }
        if ui.button(next, Some(Icon::Next), "", Kind::Plain, true) {
            self.jump(true, shared);
        }
        let mut closing = ui.button(close, Some(Icon::Close), "", Kind::Plain, true);
        let query = self.finder.find.text;
        let state = (self.doc.revision, self.doc.selection().0, query.as_bytes().iter().fold(query.as_bytes().len(), |n, &b| n.wrapping_mul(31) + b as usize), self.finder.exact);
        if self.finder.counted != state {
            self.finder.counted = state;
            self.finder.tally = self.doc.count(query.as_str(), self.finder.exact, state.1);
        }
        let (all, here) = self.finder.tally;
        let mut text = Text::EMPTY;
        if query.is_empty() {
        } else if all == 0 {
            text.push("No match");
        } else if self.on_match() {
            text.grouped(here as u64).push(" of ").grouped(all as u64);
        } else {
            text.grouped(all as u64).push(" found");
        }
        ui.styled(&look.small, tally, text.as_str(), if all == 0 { c.gold } else { c.muted }, Align::Center);
        if self.finder.replacing {
            bar.cut_top(look.u(6));
            let mut line = bar.cut_top(look.u(30));
            let every = line.cut_right(look.u(100));
            line.cut_right(gap);
            let one = line.cut_right(look.u(84));
            line.cut_right(gap);
            let entered = ui.field(line, &mut self.finder.with, "Replace with");
            let some = !query.is_empty() && all != 0;
            if ui.button(one, None, "Replace", Kind::Plain, some) || (entered && some) {
                if self.on_match() {
                    let with = self.finder.with.text;
                    self.doc.insert(with.as_str(), false);
                }
                self.jump(true, shared);
            }
            if ui.button(every, None, "Replace all", Kind::Plain, some) {
                let with = self.finder.with.text;
                match self.doc.replace_all(query.as_str(), with.as_str(), self.finder.exact, self.scratch) {
                    Some(count) => {
                        let mut text = Text::from("Replaced ");
                        text.grouped(count as u64).push(if count == 1 { " match" } else { " matches" }).push(". Ctrl+Z undoes all of them.");
                        shared.toast(Tone::Good, &[text.as_str()]);
                    }
                    None => shared.complain(abi::TOO_LARGE),
                }
            }
        } else {
            ui.skip(3);
        }
        ui.skip(1);
        if let Some(press) = ui.key() {
            if press.key == Key::Escape {
                closing = true;
                ui.handled = true;
                ui.touch();
            }
        }
        if closing {
            self.finder.open = false;
            self.finder.replacing = false;
            self.wanted = Some(false);
        }
    }

    fn edit(&mut self, ui: &mut Ui, shared: &mut Shared, area: Rect) {
        let look = ui.look;
        let c = look.c;
        let mut area = area;
        let mut bar = area.cut_top(look.u(46));
        ui.box_fill(bar, c.side);
        ui.box_fill(rect(bar.x, bar.bottom() - 1, bar.w, 1), c.line);
        bar = bar.shrink(look.u(7));
        let foot = area.cut_bottom(look.u(26));
        let (revision, place) = (self.doc.revision, (self.doc.caret, self.doc.anchor));
        let dirty = self.doc.dirty();
        for (label, icon, wide, enabled, action) in [
            ("New", Icon::Plus, 74, true, 0),
            ("Open", Icon::Folder, 82, true, 1),
            ("Save", Icon::Save, 80, dirty || self.path.is_none(), 2),
            ("Save as", Icon::Copy, 98, true, 3),
            ("", Icon::Undo, 34, self.doc.can_undo(), 4),
            ("", Icon::Redo, 34, self.doc.can_redo(), 5),
            ("", Icon::Search, 34, true, 6),
        ] {
            let kind = if action == 2 { Kind::Primary } else { Kind::Plain };
            if ui.button(bar.cut_left(look.u(wide)), Some(icon), label, kind, enabled) {
                match action {
                    0 => self.compose(self.folder),
                    1 => self.choose(shared),
                    2 => self.save(shared, None),
                    3 => self.save_as(shared, None),
                    4 => self.doc.undo(),
                    5 => self.doc.redo(),
                    _ => self.search(false),
                }
            }
            bar.cut_left(look.u(5));
        }
        if ui.button(bar.cut_right(look.u(66)), None, if self.flowing { "Text" } else { "Fixed" }, Kind::Plain, true) {
            self.flowing = !self.flowing;
        }
        self.find_bar(ui, shared, &mut area);

        let sheet = area;
        ui.box_fill(sheet, c.field);
        if self.wanted == Some(false) {
            ui.focus_next();
            self.wanted = None;
        }
        ui.prefer();
        let reply = ui.typing(rect(sheet.x, sheet.y, sheet.w - look.u(12), sheet.h), true);
        let page = rect(sheet.x + look.u(16), sheet.y + look.u(10), sheet.w - look.u(38), sheet.h - look.u(16));
        let face = self.face(look);
        let line_h = face.height + look.u(3);
        self.doc.wrap(face, page.w);

        if reply.held && matches!(ui.input, Input::Press { .. } | Input::Move) {
            let last = self.doc.wrap(face, page.w) - 1;
            let row = (ui.y - page.y + self.offset).max(0) / line_h.max(1);
            let at = self.doc.at_x(face, (row as usize).min(last), ui.x - page.x);
            let press = matches!(ui.input, Input::Press { .. });
            self.doc.go(at, !press || ui.mods.shift);
            if reply.double {
                self.doc.select_word(at);
            }
            self.goal = None;
            ui.touch();
        }
        if reply.context {
            self.popup = Some(Popup::new(ui.x, ui.y));
        }
        if let (Some(press), true) = (ui.key(), reply.focused) {
            if press.key == Key::Menu {
                let row = self.doc.row_of(self.doc.caret);
                self.popup = Some(Popup::new(page.x + self.doc.x_of(face, row, self.doc.caret), page.y + row as i32 * line_h - self.offset + line_h));
                ui.handled = true;
                ui.touch();
            } else if press.key != Key::Tab || !(press.mods.shift || self.leaving) {
                self.leaving = press.key == Key::Escape;
                ui.handled = !press.mods.alt;
                ui.touch();
                self.key(ui, press, shared, page, line_h);
            }
        }
        // Shortcuts also work while the toolbar has the focus.
        if let Some(press) = ui.key() {
            if self.command(ui, press, shared) {
                ui.handled = true;
                ui.touch();
            }
        }
        let lines = self.doc.wrap(face, page.w);
        let row = self.doc.row_of(self.doc.caret);
        let y = row as i32 * line_h;
        let before = core::mem::replace(&mut self.height, page.h);
        let covered = page.h < before && y >= self.offset && y + line_h <= self.offset + before;
        if place != (self.doc.caret, self.doc.anchor) || revision != self.doc.revision || covered {
            // Scroll just enough to keep the caret in view.
            self.offset = self.offset.min(y).max(y + line_h - page.h);
        }
        self.offset = ui.scroll(sheet, lines as i32 * line_h + look.u(16), self.offset, line_h);

        if ui.painting() {
            let clip = ui.g.clip;
            ui.g.clip = clip.and(rect(sheet.x, page.y - 2, sheet.w - look.u(12), page.h + 4));
            let (from, to) = self.doc.selection();
            for i in visible(page, ui.g.clip, self.offset, line_h, lines) {
                let y = page.y + i as i32 * line_h - self.offset;
                if let Some((x, w)) = self.doc.mark(face, i, from, to, look.u(6)) {
                    ui.g.fill(rect(page.x + x, y, w, line_h), c.select);
                }
                self.doc.draw_row(ui.g, face, &look.ink, i, page.x, y + look.u(1), c.text);
                if i == row && ui.front && reply.focused {
                    let x = page.x + self.doc.x_of(face, i, self.doc.caret);
                    ui.g.fill(rect(x, y + look.u(1), look.u(2).max(1), face.height), c.accent);
                }
            }
            if self.doc.len() == 0 {
                face.draw(ui.g, &look.ink, page.x, page.y + look.u(1), "  Start typing. Ctrl+S saves.", blend(c.field, c.muted, 150));
            }
            ui.g.clip = clip;
            // The page is ready for host checks to read.
            sys::drawn(page, if self.doc.len() < 4096 { self.doc.as_str() } else { "" });
        }

        let (line, column) = if ui.painting() { self.doc.position() } else { (0, 0) };
        let mut left = Text::from("Line ");
        left.grouped(line as u64).push(", column ").grouped(column as u64);
        let (from, to) = self.doc.selection();
        if from != to {
            left.push("   ").grouped((to - from) as u64).push(" bytes selected");
        }
        let mut right = Text::EMPTY;
        right.grouped(self.doc.len() as u64).push(if self.doc.len() == 1 { " byte" } else { " bytes" });
        right.push(if self.format.crlf { "   CRLF" } else { "" }).push("   UTF-8   ");
        right.push(if self.doc.dirty() { if self.drafted == self.doc.revision { "Draft kept" } else { "Unsaved" } } else if self.path.is_none() { "New" } else { "Saved" });
        status(ui, foot, left.as_str(), right.as_str());
    }

    fn key(&mut self, ui: &mut Ui, press: Press, shared: &mut Shared, page: Rect, line_h: i32) {
        let face = self.face(ui.look);
        let (extend, word) = (press.mods.shift, press.mods.ctrl);
        let lines = self.doc.wrap(face, page.w);
        if matches!(press.key, Key::Up | Key::Down | Key::PageUp | Key::PageDown) && !press.mods.alt {
            let row = self.doc.row_of(self.doc.caret);
            let x = self.goal.unwrap_or_else(|| self.doc.x_of(face, row, self.doc.caret));
            let step = if matches!(press.key, Key::PageUp | Key::PageDown) { (page.h / line_h.max(1) - 1).max(1) as usize } else { 1 };
            let up = matches!(press.key, Key::Up | Key::PageUp);
            let target = if up { row.saturating_sub(step) } else { (row + step).min(lines - 1) };
            let at = if target == row { if up { 0 } else { self.doc.len() } } else { self.doc.at_x(face, target, x) };
            self.doc.go(at, extend);
            self.goal = Some(x);
            return;
        }
        self.goal = None;
        let row = self.doc.row_of(self.doc.caret);
        match press.key {
            Key::Left if !press.mods.alt => self.doc.left(extend, word),
            Key::Right if !press.mods.alt => self.doc.right(extend, word),
            Key::Home if word => self.doc.go(0, extend),
            Key::End if word => self.doc.go(usize::MAX, extend),
            Key::Home => {
                // The displayed line first, then the paragraph.
                let start = self.doc.range(row).0;
                if self.doc.caret == start { self.doc.home(extend) } else { self.doc.go(start, extend) }
            }
            Key::End => {
                let at = self.doc.at_x(face, row, i32::MAX / 2);
                if self.doc.caret == at { self.doc.end(extend) } else { self.doc.go(at, extend) }
            }
            Key::Backspace => self.doc.erase(false, word),
            Key::Delete => self.doc.erase(true, word),
            Key::Enter => {
                self.typed(shared, "\n", false);
            }
            Key::Tab => self.typed(shared, "\t", false),
            Key::Jamo(key) if !word && !press.mods.alt => {
                self.doc.compose(key);
            }
            _ if press.ctrl(b'a') => self.doc.select_all(),
            _ => {
                if self.command(ui, press, shared) {
                    return;
                }
                let Some(ch) = press.typed() else {
                    ui.handled = false;
                    return;
                };
                let mut bytes = [0; 4];
                self.typed(shared, ch.encode_utf8(&mut bytes), ch != ' ');
            }
        }
    }

    fn typed(&mut self, shared: &mut Shared, text: &str, run: bool) {
        if !self.doc.insert(text, run) {
            shared.toast(Tone::Bad, &["This file is full. Notepad holds up to 4 MB."]);
        }
    }
}

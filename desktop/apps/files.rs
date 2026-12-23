//! File manager over the whole tree: folders under /home, the trash and the
//! settings files with their last saved state.
use super::{escaped, question, status, Answer, Popup, Prompt};
use crate::{
    abi,
    document::plain,
    edit::{whole, Editor, Text},
    gfx::{rect, rgb, rgba, Rect},
    icons::Icon,
    keys::{Key, Press},
    listing::{last_part, Column, Listing, Paths, Row},
    path::Path,
    shared::{content, name_of, pack, problem, sort_of, text_bytes, Content, Request, Shared, Tone},
    sys,
    typeface::{text_of, Align},
    ui::{wrap, Input, Kind, Ui},
};

const HOME: &[u8] = b"/home";
const TRASH: &[u8] = b"/home/.trash";
const EARLIER: &[u8] = b"/.previous";
const STEPS: usize = 24;
/// Rows that can be selected together.
const MARKS: usize = 1024;
/// Parts of the deepest path. The path bar always uses as many controls, so
/// the ones after it keep their numbers and with them the focus.
const MOST: usize = 34;

#[derive(Clone, Copy, PartialEq)]
enum Work {
    Move,
    Copy,
    Trash,
    Erase,
    Restore,
    /// Undo a move with the pairs of new and old paths.
    Back,
}

#[derive(Clone, Copy, PartialEq)]
enum Clash {
    Ask,
    Replace,
    KeepBoth,
    Skip,
}

/// One action on many items. It pauses while a dialog asks about a clash.
#[derive(Clone, Copy)]
struct Job {
    work: Work,
    target: Path,
    at: usize,
    clash: Clash,
    done: usize,
    failed: usize,
    error: usize,
    last: Path,
    /// An undo leaves nothing to undo.
    undoing: bool,
}

#[derive(Clone, Copy)]
enum Dialog {
    None,
    Folder(Prompt),
    Note(Prompt),
    Rename(Prompt),
    Erase,
    Empty,
    Clash(Job, Path),
}

/// A press on an item that may become a drag.
#[derive(Clone, Copy)]
struct Grab {
    x: i32,
    y: i32,
    row: usize,
    /// The item was selected already. Only a click without a drag changes that.
    late: bool,
    moving: bool,
}

pub struct Files {
    pub list: Listing,
    pub batch: Paths,
    pub clip: Paths,
    pub undo: Paths,
    pub preview: &'static mut [u8],
    place: Path,
    trail: [Path; STEPS],
    steps: usize,
    step: usize,
    /// The list must be read again.
    stale: bool,
    seen: (u64, u32),
    column: Column,
    reverse: bool,
    query: Editor,
    address: Option<Editor>,
    wanted: Option<bool>,
    /// The next pass gives the focus to the list.
    arrived: bool,
    offset: i32,
    cursor: usize,
    anchor: usize,
    marks: [u64; MARKS],
    /// Item to select after the next reading.
    pick: Text,
    popup: Option<(Popup, bool)>,
    dialog: Dialog,
    grab: Option<Grab>,
    target: Option<Path>,
    details: bool,
    cut: bool,
    undo_work: Work,
    shown: (Path, u64),
    preview_used: usize,
    /// The system that the file shown is a program for, if it is one.
    made_for: &'static str,
    problem: usize,
}

fn run(op: usize, path: Path, other: Path) -> (usize, Path) {
    let mut request = abi::Request { path, other, ..abi::NO_REQUEST };
    let result = sys::tree(op, &mut request, &mut []);
    (result, request.other)
}

fn counted(text: &mut Text, count: usize) {
    text.grouped(count as u64).push(if count == 1 { " item" } else { " items" });
}

/// Name of a place as people know it.
fn title(path: &Path) -> &str {
    match path.as_bytes() {
        b"/" => "System",
        HOME => "Home",
        TRASH => "Trash",
        EARLIER => "Earlier versions",
        _ => text_of(path.name()),
    }
}

impl Files {
    pub const fn new() -> Self {
        Self {
            list: Listing::new(),
            batch: Paths::new(),
            clip: Paths::new(),
            undo: Paths::new(),
            preview: &mut [],
            place: Path::TOP,
            trail: [Path::TOP; STEPS],
            steps: 0,
            step: 0,
            stale: true,
            seen: (0, 0),
            column: Column::Name,
            reverse: false,
            query: Editor::new(64),
            address: None,
            wanted: None,
            arrived: false,
            offset: 0,
            cursor: 0,
            anchor: 0,
            marks: [0; MARKS],
            pick: Text::EMPTY,
            popup: None,
            dialog: Dialog::None,
            grab: None,
            target: None,
            details: true,
            cut: false,
            undo_work: Work::Back,
            shown: (Path::TOP, 0),
            preview_used: 0,
            made_for: "",
            problem: abi::OK,
        }
    }

    /// A new window starts at home with an empty history.
    pub fn reset(&mut self) {
        (self.steps, self.step, self.offset) = (0, 0, 0);
        self.query.set("");
        (self.dialog, self.popup, self.address, self.grab) = (Dialog::None, None, None, None);
        self.enter(Path::from(HOME));
    }

    /// Show a folder, or a file inside its folder.
    pub fn show(&mut self, path: Path) {
        if !matches!(self.dialog, Dialog::None) {
            return;
        }
        let mut request = abi::Request { path, ..abi::NO_REQUEST };
        let folder = sys::tree(abi::STAT, &mut request, &mut []) == abi::OK && request.kind == abi::DIRECTORY;
        if folder {
            self.visit(path);
        } else {
            self.visit(path.parent());
            self.pick = Text::from(text_of(path.name()));
            self.stale = true;
        }
    }

    // --- Places ----------------------------------------------------------

    fn enter(&mut self, place: Path) {
        self.place = place;
        (self.stale, self.arrived, self.offset, self.cursor, self.anchor) = (true, true, 0, 0, 0);
        self.query.set("");
        self.pick.clear();
        self.unmark();
    }

    /// Go to a folder and remember it in the history.
    fn visit(&mut self, place: Path) {
        if place == self.place && self.steps != 0 {
            if !self.query.text.is_empty() {
                self.enter(place);
            }
            return;
        }
        if self.steps == 0 {
            self.trail[0] = self.place;
            (self.steps, self.step) = (1, 0);
        }
        if self.step + 1 == STEPS {
            for i in 1..STEPS {
                self.trail[i - 1] = self.trail[i];
            }
            self.step -= 1;
        }
        self.step += 1;
        if let Some(slot) = self.trail.get_mut(self.step) {
            *slot = place;
        }
        self.steps = self.step + 1;
        self.enter(place);
    }

    fn travel(&mut self, back: bool) {
        let next = if back { self.step.checked_sub(1) } else { Some(self.step + 1).filter(|&n| n < self.steps) };
        if let Some((step, place)) = next.and_then(|n| Some((n, *self.trail.get(n)?))) {
            let from = self.place;
            self.step = step;
            self.enter(place);
            if from.parent() == place {
                self.pick = Text::from(text_of(from.name()));
            }
        }
    }

    fn up(&mut self) {
        if !self.place.is_top() {
            let from = self.place;
            self.visit(from.parent());
            self.pick = Text::from(text_of(from.name()));
        }
    }

    fn in_trash(&self) -> bool {
        self.place.below(TRASH).is_some()
    }

    fn at_trash(&self) -> bool {
        self.place.as_bytes() == TRASH
    }

    fn earlier(&self) -> bool {
        self.place.as_bytes() == EARLIER
    }

    /// Items here can be added, renamed and moved.
    fn editable(&self) -> bool {
        !self.earlier() && !self.in_trash()
    }

    // --- List ------------------------------------------------------------

    fn sync(&mut self, shared: &Shared) {
        let now = (shared.info.home, shared.generation);
        if !self.stale && now == self.seen {
            return;
        }
        // Stay on the same item when the folder changed behind this window. A
        // folder opens without a selection, so no key acts on it by surprise.
        let chosen = !self.pick.is_empty() || (self.marked(self.cursor) && self.total() != 0);
        if self.pick.is_empty() && chosen {
            self.pick = self.list.get(self.cursor).map_or(Text::EMPTY, |row| Text::from(row.name));
        }
        (self.stale, self.seen) = (false, now);
        let query = self.query.text;
        let searching = !query.is_empty() && self.place.in_home();
        let top = self.place.is_top();
        let hidden = self.at_trash();
        let holds = |name: &str| query.is_empty() || crate::desk::holds(name, query.as_str());
        let keep = |row: &Row| searching || hidden || (!row.name.starts_with('.') && !(top && row.name == "home") && holds(row.name));
        let mut result = self.list.load(&self.place, searching.then_some(query.as_str()), true, &keep);
        while result == abi::ABSENT && !self.place.is_top() {
            // The folder was deleted or moved. Show the closest one left.
            self.place.pop();
            result = self.list.load(&self.place, None, false, &|row| !row.name.starts_with('.'));
        }
        self.problem = result;
        self.list.sort(self.column, self.reverse);
        self.unmark();
        let found = if self.pick.is_empty() { None } else { self.list.find(self.pick.as_str()) };
        self.pick.clear();
        self.cursor = found.unwrap_or(self.cursor.min(self.list.count.saturating_sub(1)));
        self.anchor = self.cursor;
        self.mark(self.cursor, chosen && found.is_some());
        self.shown.1 = 0;
    }

    fn unmark(&mut self) {
        self.marks.fill(0);
    }

    fn mark(&mut self, row: usize, on: bool) {
        if row < self.list.count {
            if let Some(word) = self.marks.get_mut(row / 64) {
                *word = *word & !(1 << (row % 64)) | (on as u64) << (row % 64);
            }
        }
    }

    fn marked(&self, row: usize) -> bool {
        self.marks.get(row / 64).is_some_and(|word| word >> (row % 64) & 1 != 0)
    }

    fn total(&self) -> usize {
        self.marks.iter().map(|word| word.count_ones() as usize).sum()
    }

    fn select(&mut self, row: usize, extend: bool, toggle: bool) {
        if row >= self.list.count {
            return;
        }
        if extend {
            if !toggle {
                self.unmark();
            }
            for i in self.anchor.min(row)..=self.anchor.max(row) {
                self.mark(i, true);
            }
        } else if toggle {
            let on = self.marked(row);
            self.mark(row, !on);
            self.anchor = row;
        } else {
            self.unmark();
            self.mark(row, true);
            self.anchor = row;
        }
        self.cursor = row;
    }

    fn path_of(&self, row: usize) -> Option<Path> {
        Path::resolve(&self.place, self.list.get(row)?.name.as_bytes())
    }

    /// Put every selected item into the batch, or into the clipboard.
    fn gather(&mut self, clip: bool) -> usize {
        let store = if clip { &mut self.clip } else { &mut self.batch };
        store.clear();
        for row in 0..self.list.count {
            if self.marks.get(row / 64).is_some_and(|word| word >> (row % 64) & 1 != 0) {
                let path = self.list.get(row).and_then(|r| Path::resolve(&self.place, r.name.as_bytes()));
                if !path.is_some_and(|p| store.add(p.as_bytes(), b"")) {
                    break;
                }
            }
        }
        store.count
    }

    // --- Work ------------------------------------------------------------

    fn begin(&mut self, work: Work, target: Path, shared: &mut Shared, undoing: bool) {
        if !undoing {
            self.undo.clear();
            self.undo_work = match work {
                Work::Move => Work::Back,
                Work::Trash => Work::Restore,
                _ => Work::Trash,
            };
        }
        let job = Job { work, target, at: 0, clash: Clash::Ask, done: 0, failed: 0, error: abi::OK, last: Path::TOP, undoing };
        self.advance(job, shared);
    }

    /// Continue a job until it ends or needs a decision.
    fn advance(&mut self, mut job: Job, shared: &mut Shared) {
        self.dialog = Dialog::None;
        loop {
            let before = job.at;
            let Some((path, origin)) = self.batch.next(&mut job.at) else { break };
            let here = path.parent() == job.target;
            let (result, place) = match job.work {
                Work::Move if here => continue,
                Work::Move | Work::Copy => {
                    let Some(dest) = job.target.join(path.name()) else {
                        job.failed += 1;
                        job.error = abi::LONG_PATH;
                        continue;
                    };
                    let rule = match job.clash {
                        _ if here => abi::KEEP_BOTH,
                        Clash::Replace => abi::REPLACE,
                        Clash::KeepBoth => abi::KEEP_BOTH,
                        _ => 0,
                    };
                    let op = if job.work == Work::Move { abi::MOVE } else { abi::COPY };
                    let answer = run(op | rule, path, dest);
                    if answer.0 == abi::EXISTS && job.clash == Clash::Ask {
                        job.at = before;
                        self.dialog = Dialog::Clash(job, dest);
                        return;
                    }
                    if answer.0 == abi::EXISTS && job.clash == Clash::Skip {
                        continue;
                    }
                    answer
                }
                Work::Trash => run(abi::TRASH, path, Path::TOP),
                Work::Erase => run(abi::REMOVE, path, Path::TOP),
                Work::Restore => run(abi::RESTORE, path, Path::TOP),
                Work::Back => run(abi::MOVE | abi::KEEP_BOTH, path, origin),
            };
            if result != abi::OK {
                job.failed += 1;
                job.error = result;
                continue;
            }
            job.done += 1;
            job.last = place;
            if !job.undoing && !place.is_top() && !matches!(job.work, Work::Erase) {
                self.undo.add(place.as_bytes(), if job.work == Work::Move { path.as_bytes() } else { b"" });
            }
        }
        self.finish(job, shared);
    }

    fn finish(&mut self, job: Job, shared: &mut Shared) {
        shared.refresh();
        self.stale = true;
        if job.undoing {
            self.undo.clear();
        }
        if job.done != 0 && job.last.parent() == self.place && job.work != Work::Trash {
            self.pick = Text::from(text_of(job.last.name()));
        }
        if job.failed != 0 {
            let mut count = Text::EMPTY;
            if job.failed + job.done > 1 {
                counted(&mut count, job.failed);
                count.push(" left as they were. ");
            }
            shared.toast(Tone::Bad, &[count.as_str(), problem(job.error)]);
            return;
        }
        if job.done == 0 {
            return;
        }
        let mut text = Text::from(match job.work {
            _ if job.undoing => "Undone for ",
            Work::Move => "Moved ",
            Work::Copy => "Copied ",
            Work::Trash => "Moved to trash: ",
            Work::Erase => "Deleted ",
            Work::Restore | Work::Back => "Restored ",
        });
        counted(&mut text, job.done);
        if matches!(job.work, Work::Move | Work::Copy) {
            text.push(" to ").push(title(&job.target));
        }
        text.push(".");
        if self.undo.count != 0 {
            text.push(" Ctrl+Z undoes it.");
        } else if job.work == Work::Trash {
            text.push(" See Earlier versions until the next change.");
        }
        shared.toast(Tone::Good, &[text.as_str()]);
        sys::log(text.as_str());
    }

    fn revert(&mut self, shared: &mut Shared) {
        if self.undo.count == 0 {
            return shared.toast(Tone::Bad, &["There is nothing to undo in Files."]);
        }
        core::mem::swap(&mut self.batch, &mut self.undo);
        self.undo.clear();
        self.begin(self.undo_work, Path::TOP, shared, true);
    }

    fn trash(&mut self, shared: &mut Shared, forever: bool) {
        if self.total() == 0 || self.earlier() {
            return;
        }
        if forever || self.in_trash() {
            self.dialog = Dialog::Erase;
        } else {
            self.gather(false);
            self.begin(Work::Trash, Path::TOP, shared, false);
        }
    }

    fn keep(&mut self, cut: bool, shared: &mut Shared) {
        self.cut = cut && self.editable();
        let count = self.gather(true);
        if count != 0 {
            let mut text = Text::from(if self.cut { "Ready to move " } else { "Ready to copy " });
            counted(&mut text, count);
            text.push(". Paste with Ctrl+V.");
            shared.toast(Tone::Good, &[text.as_str()]);
        }
    }

    fn paste(&mut self, shared: &mut Shared) {
        if self.clip.count == 0 || !self.editable() {
            return;
        }
        self.batch.clear();
        let mut at = 0;
        while let Some((path, _)) = self.clip.next(&mut at) {
            self.batch.add(path.as_bytes(), b"");
        }
        let work = if self.cut { Work::Move } else { Work::Copy };
        if self.cut {
            self.clip.clear();
        }
        self.begin(work, self.place, shared, false);
    }

    fn twin(&mut self, shared: &mut Shared) {
        if self.editable() && self.gather(false) != 0 {
            self.begin(Work::Copy, self.place, shared, false);
        }
    }

    fn restore(&mut self, shared: &mut Shared) {
        if self.gather(false) == 0 {
            return;
        }
        if self.earlier() {
            self.begin(Work::Copy, Path::TOP, shared, false);
        } else {
            self.begin(Work::Restore, Path::TOP, shared, false);
        }
    }

    fn open(&mut self, shared: &mut Shared) {
        if self.total() != 1 {
            return;
        }
        let Some((row, path)) = self.list.get(self.cursor).zip(self.path_of(self.cursor)) else { return };
        if row.folder() {
            return self.visit(path);
        }
        if self.in_trash() {
            return shared.toast(Tone::Bad, &["Restore this item to open it."]);
        }
        if self.earlier() {
            return self.restore(shared);
        }
        let tag = row.item.tag;
        if path.in_home() {
            self.load_preview(&path, tag);
            if !self.made_for.is_empty() {
                return shared.ask(Request::Run(path));
            }
        }
        let Some(row) = self.list.get(self.cursor) else { return };
        let plan = row.item.kind == abi::SETTING && shared.find(row.name).is_some_and(|f| content(text_bytes(f)) == Content::Plan);
        shared.ask(if plan { Request::Plan(pack(row.name)) } else { Request::Edit(path) });
    }

    fn rename(&mut self) {
        if let Some(row) = self.list.get(self.cursor).filter(|_| self.editable()) {
            let folder = self.path_of(self.cursor).map_or(self.place, |p| p.parent());
            self.dialog = Dialog::Rename(Prompt::new("Rename", "Rename", last_part(row.name), folder));
        }
    }

    // --- Window ----------------------------------------------------------

    pub fn run(&mut self, ui: &mut Ui, shared: &mut Shared, area: Rect) {
        self.sync(shared);
        let covered = self.popup.is_some() || !matches!(self.dialog, Dialog::None);
        let real = ui.freeze(covered);
        self.browse(ui, shared, area);
        ui.thaw(real);
        if let Some((popup, item)) = self.popup {
            if covered {
                self.menu(ui, shared, area, popup, item);
            }
        } else if covered {
            self.ask(ui, shared, area);
        }
    }

    fn menu(&mut self, ui: &mut Ui, shared: &mut Shared, area: Rect, mut popup: Popup, item: bool) {
        let (one, edit, paste) = (self.total() == 1, self.editable(), self.clip.count != 0 && self.editable());
        let trash = self.in_trash();
        let items: [(&str, Icon, &str, bool); 9] = if !item {
            [
                ("New folder", Icon::NewFolder, "Ctrl+Shift+N", edit && !self.place.is_top()),
                ("New note", Icon::Plus, "Ctrl+N", edit),
                ("Paste", Icon::Paste, "Ctrl+V", paste),
                ("Select all", Icon::Check, "Ctrl+A", self.list.count != 0),
                ("Undo", Icon::Undo, "Ctrl+Z", self.undo.count != 0),
                ("Refresh", Icon::Restore, "F5", true),
                ("Go up", Icon::Up, "Backspace", !self.place.is_top()),
                ("Go back", Icon::Back, "Alt+Left", self.step != 0),
                ("Details", Icon::Panel, "Ctrl+I", true),
            ]
        } else {
            [
                ("Open", Icon::Folder, "Enter", one),
                ("Restore", Icon::Undo, "", self.at_trash() || self.earlier()),
                ("Cut", Icon::Cut, "Ctrl+X", edit),
                ("Copy", Icon::Copy, "Ctrl+C", !trash),
                ("Paste", Icon::Paste, "Ctrl+V", paste),
                ("Duplicate", Icon::Plus, "Ctrl+D", edit),
                ("Rename", Icon::Caret, "F2", one && edit),
                ("Move to trash", Icon::Trash, "Delete", edit),
                ("Delete forever", Icon::Close, "Shift+Delete", !self.earlier()),
            ]
        };
        let picked = popup.run(ui, area, &items);
        self.popup = Some((popup, item));
        let Some(picked) = picked else { return };
        self.popup = None;
        match (item, picked) {
            (false, 0) => self.new_folder(),
            (false, 1) => self.new_note(shared),
            (false, 2) | (true, 4) => self.paste(shared),
            (false, 3) => (0..self.list.count).for_each(|i| self.mark(i, true)),
            (false, 4) => self.revert(shared),
            (false, 5) => self.reload(shared),
            (false, 6) => self.up(),
            (false, 7) => self.travel(true),
            (false, 8) => self.details = !self.details,
            (true, 0) => self.open(shared),
            (true, 1) => self.restore(shared),
            (true, 2) => self.keep(true, shared),
            (true, 3) => self.keep(false, shared),
            (true, 5) => self.twin(shared),
            (true, 6) => self.rename(),
            (true, 7) => self.trash(shared, false),
            (true, 8) => self.trash(shared, true),
            _ => {}
        }
    }

    fn reload(&mut self, shared: &mut Shared) {
        shared.refresh();
        self.stale = true;
    }

    fn new_folder(&mut self) {
        if self.editable() && self.place.in_home() {
            self.dialog = Dialog::Folder(Prompt::new("New folder", "Create", "New folder", self.place));
        }
    }

    fn new_note(&mut self, shared: &mut Shared) {
        if self.editable() {
            let start = if self.place.in_home() { "New note.txt" } else { "note" };
            self.dialog = Dialog::Note(Prompt::new("New note", "Create", start, self.place));
        } else {
            shared.toast(Tone::Bad, &["Go to one of your folders to add a note."]);
        }
    }

    fn ask(&mut self, ui: &mut Ui, shared: &mut Shared, area: Rect) {
        // Act on a copy so the dialog can close itself.
        let mut dialog = self.dialog;
        match &mut dialog {
            Dialog::None => {}
            Dialog::Folder(prompt) | Dialog::Note(prompt) | Dialog::Rename(prompt) => {
                let answer = prompt.run(ui, area);
                let name = prompt.editor.text;
                self.dialog = dialog;
                if answer == Answer::Cancel {
                    self.dialog = Dialog::None;
                } else if answer == Answer::Confirm {
                    self.named(dialog, name, shared);
                }
            }
            Dialog::Erase => {
                let count = self.total();
                let mut title = Text::from("Delete ");
                if let (1, Some(row)) = (count, self.list.get(self.cursor)) {
                    title.push(last_part(row.title()));
                } else {
                    counted(&mut title, count);
                }
                title.push(" forever?");
                match question(ui, area, title.as_str(), "This frees the space right away and cannot be undone.", "Delete", None) {
                    Some(0) => {
                        self.gather(false);
                        self.begin(Work::Erase, Path::TOP, shared, false);
                    }
                    Some(_) => self.dialog = Dialog::None,
                    None => {}
                }
            }
            Dialog::Empty => match question(ui, area, "Empty the trash?", "Everything in it is deleted for good and its space becomes free.", "Empty", None) {
                Some(0) => {
                    self.dialog = Dialog::None;
                    let trash = Path::from(TRASH);
                    let result = run(abi::REMOVE, trash, Path::TOP).0;
                    run(abi::FOLDER, trash, Path::TOP);
                    self.undo.clear();
                    if result == abi::OK {
                        shared.toast(Tone::Good, &["The trash is empty."]);
                        sys::log("emptied trash");
                    } else {
                        shared.complain(result);
                    }
                    self.reload(shared);
                }
                Some(_) => self.dialog = Dialog::None,
                None => {}
            },
            Dialog::Clash(job, path) => {
                let mut job = *job;
                let mut title = Text::from(text_of(path.name()));
                title.push(" already exists");
                match clash(ui, area, title.as_str()) {
                    Some(Some((rule, all))) => {
                        if all {
                            job.clash = rule;
                            return self.advance(job, shared);
                        }
                        self.once(job, rule, shared);
                    }
                    Some(None) => {
                        self.dialog = Dialog::None;
                        self.finish(job, shared);
                    }
                    None => {}
                }
            }
        }
    }

    /// Apply a decision to the next item only.
    fn once(&mut self, mut job: Job, rule: Clash, shared: &mut Shared) {
        let mut at = job.at;
        let Some((path, _)) = self.batch.next(&mut at) else { return self.finish(job, shared) };
        job.at = at;
        if rule != Clash::Skip {
            let dest = job.target.join(path.name()).unwrap_or(job.target);
            let op = if job.work == Work::Move { abi::MOVE } else { abi::COPY };
            let (result, place) = run(op | if rule == Clash::Replace { abi::REPLACE } else { abi::KEEP_BOTH }, path, dest);
            if result == abi::OK {
                (job.done, job.last) = (job.done + 1, place);
                self.undo.add(place.as_bytes(), if job.work == Work::Move { path.as_bytes() } else { b"" });
            } else {
                (job.failed, job.error) = (job.failed + 1, result);
            }
        }
        self.advance(job, shared);
    }

    /// Create or rename once a dialog returned a name.
    fn named(&mut self, dialog: Dialog, name: Text, shared: &mut Shared) {
        let mut name = name;
        let from = self.path_of(self.cursor);
        let folder = if let (Dialog::Rename(_), Some(from)) = (&dialog, from) { from.parent() } else { self.place };
        if matches!(dialog, Dialog::Note(_)) && self.place.in_home() && !name.as_bytes().iter().any(|&b| b == b'.') {
            name.push(".txt");
        }
        let Some(path) = folder.join(name.as_bytes()) else { return shared.complain(abi::LONG_PATH) };
        let result = match dialog {
            Dialog::Folder(_) => run(abi::FOLDER, path, Path::TOP).0,
            Dialog::Note(_) if self.place.in_home() => {
                let mut request = abi::Request { path, ..abi::NO_REQUEST };
                sys::tree(abi::WRITE | abi::CREATE, &mut request, &mut [])
            }
            // Settings files cannot be empty, so the first save creates them.
            Dialog::Note(_) => {
                self.dialog = Dialog::None;
                return shared.ask(Request::Compose(Some(self.place)));
            }
            _ => match from {
                Some(from) if from == path => abi::OK,
                Some(from) => run(abi::MOVE, from, path).0,
                None => abi::ABSENT,
            },
        };
        if result != abi::OK {
            // Keep the dialog open so the name can be corrected.
            return shared.complain(result);
        }
        self.dialog = Dialog::None;
        self.undo.clear();
        match (dialog, from) {
            (Dialog::Rename(_), Some(from)) => {
                self.undo_work = Work::Back;
                self.undo.add(path.as_bytes(), from.as_bytes());
                shared.toast(Tone::Good, &["Renamed to ", name.as_str(), ". Ctrl+Z undoes it."]);
            }
            _ => {
                self.undo_work = Work::Trash;
                self.undo.add(path.as_bytes(), b"");
            }
        }
        if matches!(dialog, Dialog::Note(_)) {
            shared.ask(Request::Edit(path));
        }
        let mut log = Text::from(if matches!(dialog, Dialog::Rename(_)) { "renamed to " } else { "created " });
        sys::log(log.push(name.as_str()).as_str());
        self.reload(shared);
        self.pick = name;
    }

    /// Mark an area as a place where dragged items can be dropped.
    fn droppable(&mut self, ui: &mut Ui, area: Rect, place: Path) {
        if self.grab.is_some_and(|g| g.moving) && ui.over(area) && place != self.place {
            self.target = Some(place);
            if ui.painting() {
                ui.g.plate(area, ui.look.u(5), rgba(ui.look.c.accent, 90));
                ui.g.outline(area, ui.look.u(5), ui.look.c.focus);
            }
        }
    }

    fn browse(&mut self, ui: &mut Ui, shared: &mut Shared, area: Rect) {
        let look = ui.look;
        let c = look.c;
        self.target = None;
        let mut area = area;
        let head = area.cut_top(look.u(44));
        ui.box_fill(head, c.side);
        let foot = area.cut_bottom(look.u(26));
        self.heading(ui, shared, head.shrink(look.u(7)));
        let tools = area.cut_top(look.u(40));
        ui.box_fill(tools, c.side);
        ui.box_fill(rect(tools.x, tools.bottom() - 1, tools.w, 1), c.line);
        self.tools(ui, shared, rect(tools.x + look.u(7), tools.y + look.u(2), tools.w - look.u(14), look.u(31)));

        if area.w >= look.u(640) {
            let side = area.cut_left(look.u(168));
            self.places(ui, shared, side);
        } else {
            ui.skip(6);
        }
        let pane = if self.details && area.w >= look.u(560) { area.cut_right(look.u(236)) } else { Rect::EMPTY };
        self.rows(ui, shared, area);
        if !pane.is_empty() {
            self.pane(ui, shared, pane);
        }

        let mut left = Text::EMPTY;
        let chosen = self.total();
        if chosen > 1 {
            let bytes = (0..self.list.count).filter(|&i| self.marked(i)).filter_map(|i| self.list.get(i)).map(|row| row.item.size).sum();
            left.grouped(chosen as u64).push(" of ");
            counted(&mut left, self.list.count);
            left.push(" selected, ").size(bytes);
        } else {
            counted(&mut left, self.list.count);
            left.push(if self.list.more { " shown, more exist" } else if !self.query.text.is_empty() { " found" } else { "" });
        }
        let mut right = Text::EMPTY;
        if self.place.in_home() {
            let mut request = abi::NO_REQUEST;
            if ui.painting() && sys::tree(abi::SPACE, &mut request, &mut []) == abi::OK {
                right.size(request.total).push(" free of ").size(request.size);
                right.push(match request.flags {
                    abi::HAS_DAMAGE | abi::STOPPED => "   Read-only",
                    _ if shared.info.live != 0 => "   In RAM until shutdown",
                    _ => "",
                });
            }
        } else {
            let (count, bytes) = shared.settings_used();
            right.number(count as u64).push(" of 32 settings files   ").grouped(bytes as u64).push(" of 7,680 bytes");
        }
        status(ui, foot, left.as_str(), right.as_str());

        self.shortcuts(ui, shared);
        self.drop(ui, shared);
    }

    /// History buttons, the path and the search field.
    fn heading(&mut self, ui: &mut Ui, shared: &mut Shared, area: Rect) {
        let look = ui.look;
        let c = look.c;
        let mut line = area;
        for (icon, enabled, action) in [(Icon::Back, self.step != 0, 0), (Icon::Forward, self.step + 1 < self.steps, 1), (Icon::Up, !self.place.is_top(), 2)] {
            if ui.button(line.cut_left(look.u(32)), Some(icon), "", Kind::Plain, enabled) {
                match action {
                    0 => self.travel(true),
                    1 => self.travel(false),
                    _ => self.up(),
                }
            }
            line.cut_left(look.u(4));
        }
        let search = line.cut_right(look.u(200).min(line.w / 2));
        line.cut_right(look.u(8));

        if let Some(mut address) = self.address {
            if self.wanted == Some(false) {
                ui.focus_next();
                self.wanted = None;
            }
            let done = ui.field(line, &mut address, "Path of a folder or file");
            ui.skip(MOST as u16);
            self.address = Some(address);
            if done {
                self.address = None;
                match Path::resolve(&self.place, address.text.as_bytes()) {
                    Some(path) if run(abi::STAT, path, Path::TOP).0 == abi::OK => self.show(path),
                    _ => shared.toast(Tone::Bad, &["There is nothing at that path."]),
                }
            } else if escaped(ui) {
                self.address = None;
            }
        } else {
            self.crumbs(ui, line);
        }
        // The button that clears the text lies on the field. A click goes to
        // the first control under the pointer, so the button comes first.
        let before = self.query.text;
        let close = rect(search.right() - look.u(28), search.y + 1, look.u(28) - 1, search.h - 2);
        if before.is_empty() {
            ui.skip(1);
        } else if ui.touchable(close, false).clicked {
            self.query.set("");
        }
        if self.wanted == Some(true) {
            ui.focus_next();
            self.wanted = None;
        }
        let mut leave = ui.field(search, &mut self.query, "Search names and text");
        if let (true, Some(press)) = (ui.focused(), ui.key()) {
            // Esc clears the text first and then returns to the list.
            if press.key == Key::Escape && !self.query.text.is_empty() {
                self.query.set("");
                ui.handled = true;
            } else if matches!(press.key, Key::Down | Key::Escape) {
                leave = true;
                ui.handled = true;
                ui.touch();
            }
        }
        if before.as_bytes() != self.query.text.as_bytes() {
            (self.stale, self.offset, self.cursor) = (true, 0, 0);
            self.pick.clear();
            self.sync(shared);
            ui.touch();
        }
        if leave {
            self.arrived = true;
            if self.total() == 0 {
                self.select(0, false, false);
            }
        }
        if !self.query.text.is_empty() {
            let size = look.u(12);
            ui.box_fill(close.shrink(look.u(4)), c.field); // over long text
            ui.icon(Icon::Close, close.middle(size, size), c.muted);
        }
    }

    /// Clickable parts of the path. The last ones win when space is short.
    fn crumbs(&mut self, ui: &mut Ui, area: Rect) {
        let look = ui.look;
        let c = look.c;
        if ui.painting() {
            ui.g.plate(area, look.u(6), c.field);
            ui.g.outline(area, look.u(6), c.line);
        }
        let mut parts = [Path::TOP; MOST];
        let mut count = 0;
        let mut at = self.place;
        loop {
            if let Some(slot) = parts.get_mut(count) {
                *slot = at;
                count += 1;
            }
            // Your files start at home. The top belongs to the system.
            if at.is_top() || at.as_bytes() == HOME || at.as_bytes() == TRASH || count == MOST {
                break;
            }
            at.pop();
        }
        let (gap, pad) = (look.u(16), look.u(8));
        let wide = |path: &Path| look.body.width(title(path)).min(look.u(180)) + 2 * pad;
        let mut room = area.w - look.u(30);
        let mut first = 0;
        while first < count {
            let Some(part) = parts.get(first) else { break };
            room -= wide(part) + gap;
            if room < 0 && first != 0 {
                break;
            }
            first += 1;
        }
        let mut x = area.x + look.u(4);
        if first < count {
            ui.text(rect(x, area.y, gap, area.h), "..", c.muted, Align::Center);
            x += gap;
        }
        let mut next = None;
        for i in (0..first).rev() {
            let Some(part) = parts.get(i).copied() else { break };
            let spot = rect(x, area.y + 2, wide(&part), area.h - 4);
            let reply = ui.touchable(spot, true);
            if ui.painting() && reply.hot && i != 0 {
                ui.g.plate(spot, look.u(5), c.hover);
            }
            self.droppable(ui, spot, part);
            ui.text(rect(spot.x + pad, spot.y, spot.w - 2 * pad, spot.h), title(&part), if i == 0 { c.text } else { c.muted }, Align::Left);
            ui.ring(spot, reply);
            if reply.clicked {
                next = Some(part);
            }
            x = spot.right();
            if i != 0 {
                let size = look.u(10);
                ui.icon(Icon::Forward, rect(x, area.y, gap, area.h).middle(size, size), c.muted);
                x += gap;
            }
        }
        ui.skip((MOST - first) as u16);
        // The empty part of the bar turns it into a text field.
        let rest = rect(x, area.y, area.right() - x, area.h);
        if ui.touchable(rest, false).clicked {
            self.edit_address();
        }
        if let Some(next) = next {
            self.visit(next);
        }
    }

    fn edit_address(&mut self) {
        let mut editor = Editor::new(255);
        editor.set(text_of(self.place.as_bytes()));
        editor.select_all();
        self.address = Some(editor);
        self.wanted = Some(false);
    }

    fn tools(&mut self, ui: &mut Ui, shared: &mut Shared, area: Rect) {
        let look = ui.look;
        let mut line = area;
        let panel = line.cut_right(look.u(32));
        let (some, one, edit) = (self.total() != 0, self.total() == 1, self.editable());
        let trash = self.in_trash();
        let settings = !self.place.in_home();
        let wide = line.w >= look.u(700);
        let mut place = |ui: &mut Ui, icon: Icon, label: &'static str, size: i32, kind: Kind, enabled: bool| {
            let bare = !wide && kind == Kind::Plain;
            let spot = line.cut_left(look.u(if bare { 34 } else { size }));
            line.cut_left(look.u(5));
            ui.button(spot, Some(icon), if bare { "" } else { label }, kind, enabled)
        };
        if trash || self.earlier() {
            if place(ui, Icon::Undo, "Restore", 96, Kind::Primary, some && (self.at_trash() || self.earlier())) {
                self.restore(shared);
            }
            if trash {
                if place(ui, Icon::Close, "Delete forever", 144, Kind::Plain, some) {
                    self.trash(shared, true);
                }
                if place(ui, Icon::Trash, "Empty trash", 128, Kind::Plain, self.at_trash() && self.list.count != 0) {
                    self.dialog = Dialog::Empty;
                }
                ui.skip(5);
            } else {
                if place(ui, Icon::Back, "Current settings", 156, Kind::Plain, true) {
                    self.visit(Path::TOP);
                }
                ui.skip(6);
            }
        } else {
            if settings {
                if place(ui, Icon::Restore, "Earlier versions", 156, Kind::Plain, shared.has_previous) {
                    self.visit(Path::from(EARLIER));
                }
            } else if place(ui, Icon::NewFolder, "New folder", 118, Kind::Plain, edit) {
                self.new_folder();
            }
            if place(ui, Icon::Plus, "New note", 104, Kind::Primary, edit) {
                self.new_note(shared);
            }
            if place(ui, Icon::Cut, "Cut", 70, Kind::Plain, some) {
                self.keep(true, shared);
            }
            if place(ui, Icon::Copy, "Copy", 78, Kind::Plain, some) {
                self.keep(false, shared);
            }
            if place(ui, Icon::Paste, "Paste", 80, Kind::Plain, self.clip.count != 0) {
                self.paste(shared);
            }
            if place(ui, Icon::Caret, "Rename", 92, Kind::Plain, one) {
                self.rename();
            }
            if place(ui, Icon::Trash, "Delete", 86, Kind::Plain, some) {
                self.trash(shared, false);
            }
            ui.skip(1);
        }
        if ui.button(panel, Some(Icon::Panel), "", Kind::Plain, true) {
            self.details = !self.details;
        }
    }

    /// Places on the left, and how full the home volume is.
    fn places(&mut self, ui: &mut Ui, shared: &Shared, area: Rect) {
        let look = ui.look;
        let c = look.c;
        ui.box_fill(area, c.side);
        ui.box_fill(rect(area.right() - 1, area.y, 1, area.h), c.line);
        let mut inner = area.shrink(look.u(8));
        let mut next = None;
        let all: [(&[u8], &str, Icon); 6] = [
            (HOME, "Home", Icon::Home),
            (b"/home/Documents", "Documents", Icon::Document),
            (b"/home/Pictures", "Pictures", Icon::Folder),
            (b"/home/Downloads", "Downloads", Icon::Folder),
            (TRASH, "Trash", Icon::Trash),
            (b"/", "System", Icon::Gear),
        ];
        for (i, (path, label, icon)) in all.into_iter().enumerate() {
            if i == 4 {
                inner.cut_top(look.u(10));
            }
            let path = Path::from(path);
            let there = i == 5 || (shared.info.home != 0 && run(abi::STAT, path, Path::TOP).0 == abi::OK);
            if !there {
                ui.skip(1);
                continue;
            }
            let line = inner.cut_top(look.u(32)).shrink(1);
            let reply = ui.touchable(line, true);
            let on = self.place == path || (i == 5 && !self.place.in_home());
            if ui.painting() && (on || reply.hot) {
                ui.g.plate(line, look.u(6), if on { c.select } else { c.hover });
            }
            if i != 5 {
                self.droppable(ui, line, path);
            }
            let size = look.u(18);
            ui.icon(icon, rect(line.x + look.u(8), line.y + (line.h - size) / 2, size, size), if on { c.text } else { c.muted });
            ui.text(rect(line.x + look.u(34), line.y, line.w - look.u(38), line.h), label, if on { c.text } else { c.muted }, Align::Left);
            ui.ring(line, reply);
            if reply.clicked {
                next = Some(path);
            }
        }
        if let Some(next) = next {
            self.visit(next);
        }
        let meter = inner.cut_bottom(look.u(44));
        let mut request = abi::NO_REQUEST;
        if inner.h > 0 && ui.painting() && sys::tree(abi::SPACE, &mut request, &mut []) == abi::OK {
            let used = request.offset;
            let bar = rect(meter.x + look.u(6), meter.y + look.u(6), meter.w - look.u(12), look.u(6));
            ui.g.plate(bar, bar.h / 2, c.field);
            let share = (bar.w as u64 * used / request.size.max(1)) as i32;
            ui.g.plate(rect(bar.x, bar.y, share.max(bar.h), bar.h), bar.h / 2, c.accent);
            ui.g.outline(bar, bar.h / 2, c.line);
            let mut text = Text::EMPTY;
            text.size(used).push(" used");
            ui.note(rect(bar.x, bar.bottom() + look.u(4), bar.w, look.u(20)), text.as_str());
        }
    }

    fn rows(&mut self, ui: &mut Ui, shared: &mut Shared, area: Rect) {
        let look = ui.look;
        let c = look.c;
        let mut area = area;
        let row = look.u(30);
        // Column headings sort. A second click turns the order around.
        let mut head = area.cut_top(look.u(28));
        ui.box_fill(head, c.base);
        ui.box_fill(rect(head.x, head.bottom() - 1, head.w, 1), c.line);
        head.cut_right(look.u(14));
        let dates = head.w >= look.u(380);
        let trash = self.at_trash();
        let (date_w, size_w) = (look.u(148), look.u(88));
        let mut heads = head;
        let date = if dates { heads.cut_right(date_w) } else { Rect::EMPTY };
        let size = heads.cut_right(size_w);
        for (label, column, spot, align) in [
            ("Name", Column::Name, heads, Align::Left),
            ("Size", Column::Size, size, Align::Right),
            (if trash { "Original folder" } else { "Changed" }, Column::Changed, date, Align::Left),
        ] {
            if spot.is_empty() {
                ui.skip(1);
                continue;
            }
            let reply = ui.touchable(spot, true);
            let on = self.column == column;
            if ui.painting() && reply.hot {
                ui.g.fill(spot, c.hover);
            }
            let mut text = Text::from(label);
            if on {
                text.push(if self.reverse { "  v" } else { "  ^" });
            }
            let pad = if column == Column::Name { look.u(40) } else { look.u(12) };
            ui.styled(&look.small, rect(spot.x + pad, spot.y, spot.w - pad, spot.h), text.as_str(), if on { c.text } else { c.muted }, align);
            ui.ring(spot, reply);
            if reply.clicked {
                self.reverse = on && !self.reverse;
                self.column = column;
                self.stale = true;
                self.sync(shared);
            }
        }

        let view = area;
        self.offset = ui.scroll(view, self.list.count as i32 * row + look.u(8), self.offset, row);
        ui.prefer();
        if core::mem::take(&mut self.arrived) {
            ui.take_focus();
        }
        let list = ui.typing(rect(view.x, view.y, view.w - look.u(12), view.h), true);
        if list.focused && ui.mem.keys && ui.painting() {
            ui.g.outline(view.shrink(1), look.u(4), c.focus);
        }
        self.point(ui, shared, view, row, &list);
        if let (true, Some(press)) = (list.focused, ui.key()) {
            self.list_key(ui, press, shared, view, row);
        }

        let clip = ui.g.clip;
        ui.g.clip = clip.and(view);
        let first = (self.offset / row.max(1)).max(0) as usize;
        for i in first..self.list.count.min(first + (view.h / row.max(1)) as usize + 2) {
            let line = rect(view.x + look.u(4), view.y + look.u(3) + i as i32 * row - self.offset, view.w - look.u(20), row - look.u(2));
            let Some(item) = self.list.get(i) else { break };
            let folder = item.folder();
            let path = Path::resolve(&self.place, item.name.as_bytes()).unwrap_or(self.place);
            let marked = self.marked(i);
            if ui.painting() && !line.and(ui.g.clip).is_empty() {
                if marked {
                    ui.g.plate(line, look.u(5), c.select);
                } else if ui.over(line) && self.grab.is_none() {
                    ui.g.plate(line, look.u(5), c.hover);
                }
                if self.cursor == i && list.focused {
                    ui.g.outline(line, look.u(5), if ui.mem.keys { c.focus } else { c.accent });
                }
                let (_, icon) = describe(shared, &self.list, i);
                let faded = self.cut && self.clip.has(&path);
                let size = look.u(20);
                ui.icon(icon, rect(line.x + look.u(8), line.y + (line.h - size) / 2, size, size), c.text);
                let ink = if faded { c.muted } else { c.text };
                let name = rect(line.x + look.u(36), line.y, heads.right() - line.x - look.u(40), line.h);
                ui.text(name, item.title(), ink, Align::Left);
                let mut text = Text::EMPTY;
                if folder {
                    counted(&mut text, item.item.count as usize);
                } else {
                    text.size(item.item.size);
                }
                ui.styled(&look.small, rect(heads.right(), line.y, size_w, line.h), text.as_str(), c.muted, Align::Right);
                if dates {
                    let mut text = Text::EMPTY;
                    if trash {
                        let parent = Path::resolve(&Path::from(HOME), item.note.as_bytes()).unwrap_or(Path::TOP).parent();
                        text.push(title(&parent));
                    } else {
                        text.date(item.item.modified);
                    }
                    ui.styled(&look.small, rect(date.x + look.u(12), line.y, date_w - look.u(12), line.h), text.as_str(), c.muted, Align::Left);
                }
            }
            if folder && !marked && !trash {
                self.droppable(ui, line, path);
            }
        }
        ui.g.clip = clip;
        if self.list.count == 0 {
            let message = match self.problem {
                abi::OK if !self.query.text.is_empty() => "Nothing matches your search",
                abi::OK if trash => "The trash is empty",
                abi::OK if self.earlier() => "No settings were saved before the last change",
                abi::OK if self.place.is_top() => "No settings saved yet",
                abi::OK => "This folder is empty",
                other => problem(other),
            };
            ui.text(rect(view.x, view.y, view.w, look.u(96)), message, c.muted, Align::Center);
        }
    }

    /// Clicks and drags in the list.
    fn point(&mut self, ui: &mut Ui, shared: &mut Shared, view: Rect, row: i32, list: &crate::ui::Reply) {
        let inside = ui.over(rect(view.x, view.y, view.w - ui.u(14), view.h));
        let index = ((ui.y - view.y - ui.u(3) + self.offset).max(0) / row.max(1)) as usize;
        let hit = Some(index).filter(|&i| inside && i < self.list.count);
        match ui.input {
            Input::Press { double } if list.held => {
                self.grab = None;
                let Some(i) = hit else {
                    if !ui.mods.ctrl && !ui.mods.shift {
                        self.unmark();
                    }
                    return;
                };
                let late = self.marked(i) && !ui.mods.shift;
                if !late {
                    self.select(i, ui.mods.shift, ui.mods.ctrl);
                }
                self.cursor = i;
                self.grab = Some(Grab { x: ui.x, y: ui.y, row: i, late, moving: false });
                if double {
                    self.grab = None;
                    self.open(shared);
                }
            }
            Input::Move => {
                if let (Some(grab), true) = (&mut self.grab, list.held) {
                    let far = (ui.x - grab.x).abs() + (ui.y - grab.y).abs() > 8;
                    grab.moving |= far && !self.place.as_bytes().starts_with(EARLIER);
                    ui.touch();
                } else if inside || ui.over(view) {
                    ui.touch(); // rows light up under the pointer
                }
            }
            Input::Context if list.context => {
                if let Some(i) = hit {
                    if !self.marked(i) {
                        self.select(i, false, false);
                    }
                    self.cursor = i;
                } else {
                    self.unmark();
                }
                self.popup = Some((Popup::new(ui.x, ui.y), hit.is_some()));
            }
            Input::Release if list.clicked => {
                if let Some(grab) = self.grab.filter(|g| g.late && !g.moving) {
                    self.select(grab.row, false, ui.mods.ctrl);
                    self.grab = None;
                }
            }
            _ => {}
        }
    }

    /// Finish or draw a drag after every possible target was laid out.
    fn drop(&mut self, ui: &mut Ui, shared: &mut Shared) {
        let Some(grab) = self.grab else { return };
        if ui.input == Input::Release {
            self.grab = None;
            if let (true, Some(target)) = (grab.moving, self.target) {
                self.gather(false);
                if target.as_bytes() == TRASH {
                    self.begin(Work::Trash, Path::TOP, shared, false);
                } else if self.at_trash() {
                    shared.toast(Tone::Bad, &["Choose Restore to take items out of the trash."]);
                } else {
                    self.begin(if ui.mods.ctrl { Work::Copy } else { Work::Move }, target, shared, false);
                }
            }
            ui.touch();
        }
        if ui.painting() && grab.moving {
            let look = ui.look;
            let mut text = Text::EMPTY;
            let count = self.total();
            if let (1, Some(row)) = (count, self.list.get(self.cursor)) {
                text.push(last_part(row.title()));
            } else {
                counted(&mut text, count);
            }
            if let Some(target) = &self.target {
                text.push(if ui.mods.ctrl { "  copy to " } else { "  to " }).push(title(target));
            }
            let w = look.small.width(text.as_str()).min(look.u(300)) + look.u(20);
            let tag = rect(ui.x + look.u(16), ui.y + look.u(14), w, look.u(26));
            ui.g.shadow(tag, 8, 120, 0);
            ui.g.plate(tag, look.u(6), if look.contrast { rgb(0) } else { look.c.raised });
            ui.g.outline(tag, look.u(6), if self.target.is_some() { look.c.focus } else { look.c.line });
            ui.styled(&look.small, rect(tag.x + look.u(10), tag.y, w - look.u(20), tag.h), text.as_str(), look.c.text, Align::Left);
        }
    }

    fn list_key(&mut self, ui: &mut Ui, press: Press, shared: &mut Shared, view: Rect, row: i32) {
        let (shift, ctrl, alt) = (press.mods.shift, press.mods.ctrl, press.mods.alt);
        if alt {
            return;
        }
        let last = self.list.count.saturating_sub(1);
        let page = (view.h / row.max(1) - 1).max(1) as usize;
        let next = match press.key {
            Key::Up => Some(self.cursor.saturating_sub(1)),
            Key::Down => Some((self.cursor + (self.total() != 0 || self.cursor != 0) as usize).min(last)),
            Key::Home => Some(0),
            Key::End => Some(last),
            Key::PageUp => Some(self.cursor.saturating_sub(page)),
            Key::PageDown => Some((self.cursor + page).min(last)),
            _ => None,
        };
        ui.handled = true;
        ui.touch();
        if let Some(next) = next.filter(|_| self.list.count != 0) {
            if ctrl && !shift { self.cursor = next } else { self.select(next, shift, false) }
            self.reveal(view, row);
            return;
        }
        match press.key {
            Key::Enter => self.open(shared),
            Key::Backspace => self.up(),
            Key::Char(' ') if ctrl => {
                let on = self.marked(self.cursor);
                self.mark(self.cursor, !on);
            }
            Key::Menu => {
                let y = view.y + (self.cursor as i32 + 1) * row - self.offset;
                self.popup = Some((Popup::new(view.x + ui.u(40), y), self.total() != 0));
            }
            Key::Escape => {
                if self.query.text.is_empty() {
                    self.unmark();
                } else {
                    self.query.set("");
                    self.stale = true;
                }
            }
            _ => {
                // Letters jump to the next item that starts with them.
                let typed = press.typed().filter(|_| !ctrl);
                let Some(ch) = typed else {
                    ui.handled = false;
                    return;
                };
                let count = self.list.count;
                let start = |i: &usize| {
                    let first = self.list.get(*i).and_then(|r| r.title().chars().next());
                    first.is_some_and(|f| f == ch || f.eq_ignore_ascii_case(&ch))
                };
                if let Some(i) = (1..=count).map(|n| (self.cursor + n) % count.max(1)).find(start) {
                    self.select(i, false, false);
                    self.reveal(view, row);
                }
            }
        }
    }

    fn reveal(&mut self, view: Rect, row: i32) {
        let top = self.cursor as i32 * row;
        self.offset = self.offset.min(top).max(top + row + 8 - view.h);
    }

    /// Shortcuts that work anywhere in the window.
    fn shortcuts(&mut self, ui: &mut Ui, shared: &mut Shared) {
        let Some(press) = ui.key() else { return };
        let shift = press.mods.shift;
        let mut known = true;
        if press.mods.alt {
            match press.key {
                Key::Left => self.travel(true),
                Key::Right => self.travel(false),
                Key::Up => self.up(),
                _ => known = false,
            }
        } else if press.ctrl(b'n') {
            if shift { self.new_folder() } else { self.new_note(shared) }
        } else if press.ctrl(b'c') {
            self.keep(false, shared);
        } else if press.ctrl(b'x') {
            self.keep(true, shared);
        } else if press.ctrl(b'v') {
            self.paste(shared);
        } else if press.ctrl(b'd') {
            self.twin(shared);
        } else if press.ctrl(b'z') {
            self.revert(shared);
        } else if press.ctrl(b'i') {
            self.details = !self.details;
        } else if press.ctrl(b'a') {
            (0..self.list.count).for_each(|i| self.mark(i, true));
        } else if press.ctrl(b'f') {
            self.wanted = Some(true);
        } else if press.ctrl(b'l') {
            self.edit_address();
        } else {
            match press.key {
                Key::Backspace => self.up(),
                Key::F(5) => self.reload(shared),
                Key::F(2) => self.rename(),
                Key::Delete => self.trash(shared, shift),
                _ => known = false,
            }
        }
        if known {
            ui.handled = true;
            ui.touch();
        }
    }

    // --- Details ---------------------------------------------------------

    /// Read the start of the selected file once.
    fn load_preview(&mut self, path: &Path, tag: u64) {
        if self.shown == (*path, tag) {
            return;
        }
        self.shown = (*path, tag);
        (self.preview_used, self.made_for) = (0, "");
        let mut request = abi::Request { path: *path, ..abi::NO_REQUEST };
        if sys::tree(abi::READ, &mut request, self.preview) == abi::OK {
            let bytes = self.preview.get(..request.length as usize).unwrap_or_default();
            let bytes = if request.size > bytes.len() as u64 { whole(bytes) } else { bytes };
            self.preview_used = if plain(bytes) { bytes.len() } else { 0 };
            self.made_for = made_for(bytes);
        }
    }

    fn pane(&mut self, ui: &mut Ui, shared: &Shared, area: Rect) {
        let look = ui.look;
        let c = look.c;
        ui.box_fill(rect(area.x, area.y, 1, area.h), c.line);
        if !ui.painting() {
            return;
        }
        let mut side = area.shrink(look.u(14));
        let count = self.total();
        let Some(item) = self.list.get(self.cursor).filter(|_| count == 1) else {
            let mut text = Text::EMPTY;
            if count == 0 {
                text.push("Select an item to see it here");
            } else {
                counted(&mut text, count);
                text.push(" selected");
            }
            ui.text(rect(side.x, side.y, side.w, look.u(80)), text.as_str(), c.muted, Align::Center);
            return;
        };
        let (kind, icon) = describe(shared, &self.list, self.cursor);
        let name = Text::from(last_part(item.title()));
        let (info, folder) = (item.item, item.folder());
        let note = Text::from(item.note);
        let path = self.path_of(self.cursor).unwrap_or(self.place);
        let top = side.cut_top(look.u(56));
        let size = look.u(44);
        ui.icon(icon, rect(top.x, top.y, size, size), c.text);
        let room = rect(top.x + size + look.u(10), top.y, top.w - size - look.u(10), size);
        ui.strong(rect(room.x, room.y + look.u(2), room.w, look.u(22)), name.as_str(), c.text);
        ui.note(rect(room.x, room.y + look.u(24), room.w, look.u(18)), kind);
        let mut size = Text::EMPTY;
        size.size(info.size);
        if !folder && info.size >= 1000 {
            size.push(" (").grouped(info.size).push(")");
        }
        let mut inside = Text::EMPTY;
        inside.grouped(info.count as u64);
        let mut changed = Text::EMPTY;
        changed.date(info.modified);
        let origin = Path::resolve(&Path::from(HOME), note.as_bytes()).unwrap_or(Path::TOP).parent();
        let parent = path.parent();
        for (label, value) in [
            ("Size", size.as_str()),
            ("Items", if folder { inside.as_str() } else { "" }),
            ("Changed", changed.as_str()),
            ("From", if note.is_empty() { "" } else { text_of(origin.as_bytes()) }),
            ("Folder", if self.query.text.is_empty() { "" } else { text_of(parent.as_bytes()) }),
        ] {
            if !value.is_empty() && side.h > look.u(24) {
                let line = side.cut_top(look.u(22));
                ui.styled(&look.small, rect(line.x, line.y, look.u(62), line.h), label, c.muted, Align::Left);
                ui.styled(&look.small, rect(line.x + look.u(62), line.y, line.w - look.u(62), line.h), value, c.text, Align::Left);
            }
        }
        if folder || side.h < look.u(60) {
            return;
        }
        side.cut_top(look.u(8));
        self.load_preview(&path, info.tag);
        ui.g.plate(side, look.u(6), c.field);
        ui.g.outline(side, look.u(6), c.line);
        let inner = side.shrink(look.u(10));
        let text = text_of(self.preview.get(..self.preview_used).unwrap_or_default());
        if text.is_empty() {
            let mut message = Text::from(if info.size == 0 { "Empty file" } else { "No text to preview" });
            if !self.made_for.is_empty() {
                message = Text::from("Program for ");
                message.push(self.made_for);
                ui.text(rect(inner.x, inner.y + look.u(24), inner.w, look.u(60)), "Enter runs it", c.muted, Align::Center);
            }
            ui.text(rect(inner.x, inner.y, inner.w, look.u(60)), message.as_str(), c.muted, Align::Center);
            return;
        }
        let mut rest = text;
        let mut y = inner.y;
        while !rest.is_empty() && y + look.small.height <= inner.bottom() {
            let line = wrap(&look.small, rest, inner.w);
            look.small.draw(ui.g, &look.ink, inner.x, y, line.trim_ascii_end(), c.text);
            y += look.small.height;
            rest = rest.get(line.len()..).unwrap_or_default();
        }
        sys::drawn(inner, if text.len() < 2048 { text } else { "" });
    }
}

/// The system that a file is a program for, judged by its first bytes. Keep in
/// step with boot/loader.rs.
fn made_for(head: &[u8]) -> &'static str {
    let new = head.get(60..64).and_then(<[u8]>::first_chunk).map_or(0, |b| u32::from_le_bytes(*b) as usize);
    match head {
        [0x7f, b'E', b'L', b'F', 2, 1, ..] => "Linux",
        [0xcf, 0xfa, 0xed, 0xfe, ..] => "macOS",
        [b'M', b'Z', ..] if head.get(new..).is_some_and(|rest| rest.starts_with(b"PE\0\0")) => "Windows",
        _ => "",
    }
}

/// Kind and icon of a row. Settings show what they hold.
fn describe(shared: &Shared, list: &Listing, row: usize) -> (&'static str, Icon) {
    let Some(item) = list.get(row) else { return ("", Icon::Blank) };
    if item.item.kind == abi::SETTING {
        let current = shared.find(item.name).or_else(|| shared.previous.iter().find(|f| name_of(&f.name) == item.name));
        return current.map_or(("Settings", Icon::Config), |f| content(text_bytes(f)).describe());
    }
    sort_of(item.folder(), item.title())
}

/// What to do when a name is taken. The inner None cancels the rest.
type Decision = Option<(Clash, bool)>;

fn clash(ui: &mut Ui, area: Rect, title: &str) -> Option<Decision> {
    let mut inner = super::dialog(ui, area, 460, 236);
    let look = ui.look;
    ui.styled(&look.title, inner.cut_top(look.u(30)), title, look.c.text, Align::Left);
    ui.paragraph(inner.cut_top(look.u(44)), "Replace the file, or keep both under different names? Folders are never replaced.", look.c.muted);
    let mut answer = None;
    for (all, label) in [(false, "This item"), (true, "Every item")] {
        let mut line = inner.cut_top(look.u(34));
        inner.cut_top(look.u(8));
        ui.text(line.cut_left(look.u(92)), label, look.c.muted, Align::Left);
        for (text, rule, wide) in [("Keep both", Clash::KeepBoth, 104), ("Replace", Clash::Replace, 92), ("Skip", Clash::Skip, 70)] {
            let kind = if rule == Clash::KeepBoth && !all { Kind::Primary } else if rule == Clash::Replace { Kind::Danger } else { Kind::Plain };
            if ui.button(line.cut_left(look.u(wide)), None, text, kind, true) {
                answer = Some(Some((rule, all)));
            }
            line.cut_left(look.u(8));
        }
    }
    let mut line = inner.cut_bottom(look.u(34));
    if ui.button(line.cut_right(look.u(92)), None, "Cancel", Kind::Plain, true) || escaped(ui) {
        answer = Some(None);
    }
    answer
}

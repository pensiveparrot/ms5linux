//! Virtual machine planner over the same MS5VM001 records as the vm command.
//! It edits plans offline and explains why this build cannot start them.
use super::{question, status};
use crate::{
    abi::TEXT_BYTES,
    edit::{Editor, Text},
    gfx::{rect, Rect},
    icons::Icon,
    keys::Key,
    shared::{name_of, number, pack, text_bytes, valid_name, Name, Request, Shared, Tone},
    sys,
    typeface::Align,
    ui::{Input, Kind, Ui},
};

#[derive(Clone, Copy, PartialEq)]
enum Storage {
    Dynamic,
    Fixed,
    Install,
    Live,
}

const STORAGE: [(&str, &str, Storage); 4] = [
    ("Dynamic", "dynamic", Storage::Dynamic),
    ("Fixed", "fixed", Storage::Fixed),
    ("Installer", "install", Storage::Install),
    ("Live ISO", "live", Storage::Live),
];

#[derive(Clone, Copy, PartialEq)]
struct Plan {
    cpus: u32,
    ram: u32,
    storage: Storage,
    disk: u32,
}

/// The same limits as the shell's plan parser.
fn decode(text: &[u8]) -> Option<Plan> {
    let mut words = text.strip_prefix(b"MS5VM001 ")?.split(|&b| b == b' ');
    let cpus = number(words.next()?).filter(|n| (1..=256).contains(n))?;
    let ram = number(words.next()?).filter(|n| (512..=1_048_576).contains(n))?;
    let kind = words.next()?;
    let (_, _, storage) = STORAGE.iter().find(|s| s.1.as_bytes() == kind).copied()?;
    let disk = number(words.next()?).filter(|&n| n <= 262_144)?;
    let sound = match storage {
        Storage::Live => disk == 0,
        Storage::Install => disk == 65_536,
        _ => disk > 0,
    };
    (sound && words.next().is_none()).then_some(Plan { cpus, ram, storage, disk })
}

impl Plan {
    fn encode(&self) -> Text {
        let mut out = Text::from("MS5VM001 ");
        let word = STORAGE.iter().find(|s| s.2 == self.storage).map_or("dynamic", |s| s.1);
        out.number(self.cpus as u64).push(" ").number(self.ram as u64).push(" ").push(word).push(" ").number(self.disk as u64);
        out
    }

    /// Smallest and largest VDI size in MiB, including two for its metadata.
    fn image(&self) -> (u32, u32) {
        match self.storage {
            Storage::Live => (0, 0),
            Storage::Dynamic => (2, self.disk + 2),
            Storage::Install => (3, self.disk + 2),
            Storage::Fixed => (self.disk + 2, self.disk + 2),
        }
    }
}

fn amount(out: &mut Text, mib: u32) {
    if mib >= 1024 && mib % 1024 == 0 {
        out.grouped(mib as u64 / 1024).push(" GiB");
    } else {
        out.grouped(mib as u64).push(" MiB");
    }
}

#[derive(Clone, Copy)]
struct Draft {
    name: Editor,
    plan: Plan,
    /// Original name while editing an existing plan.
    replaces: Option<Name>,
}

#[derive(Clone, Copy)]
enum Dialog {
    None,
    Edit(Draft),
    Delete,
}

pub struct Machines {
    selected: Name,
    offset: i32,
    dialog: Dialog,
    features: Option<([u8; 12], bool, bool, bool)>,
}

const CPUS: [u32; 5] = [1, 2, 4, 8, 16];
const RAM: [u32; 7] = [512, 1024, 2048, 4096, 8192, 16_384, 32_768];
const DISK: [u32; 6] = [8192, 16_384, 32_768, 65_536, 131_072, 262_144];

fn near(list: &[u32], value: u32) -> usize {
    list.iter().position(|&n| n >= value).unwrap_or(list.len().saturating_sub(1))
}

impl Machines {
    pub const fn new() -> Self {
        Self { selected: [0; 16], offset: 0, dialog: Dialog::None, features: None }
    }

    /// Select a plan unless a dialog is open.
    pub fn show(&mut self, name: Name) {
        if matches!(self.dialog, Dialog::None) {
            self.selected = name;
        }
    }

    pub fn run(&mut self, ui: &mut Ui, shared: &mut Shared, area: Rect) {
        let features = *self.features.get_or_insert_with(sys::processor);
        let covered = !matches!(self.dialog, Dialog::None);
        let real = ui.freeze(covered);
        self.list(ui, shared, area, features);
        ui.thaw(real);
        match self.dialog {
            Dialog::None => {}
            Dialog::Edit(draft) => self.wizard(ui, shared, area, draft),
            Dialog::Delete => {
                let selected = self.selected;
                let name = name_of(&selected);
                let mut title = Text::from("Delete plan ");
                title.push(name).push("?");
                let detail = "This removes the saved settings only. No virtual disk or installation media is touched.";
                match question(ui, area, title.as_str(), detail, "Delete", None) {
                    Some(0) => {
                        shared.outcome(sys::delete(name), "Deleted plan", name);
                        self.dialog = Dialog::None;
                    }
                    Some(_) => self.dialog = Dialog::None,
                    None => {}
                }
            }
        }
    }

    fn list(&mut self, ui: &mut Ui, shared: &mut Shared, area: Rect, features: ([u8; 12], bool, bool, bool)) {
        let look = ui.look;
        let c = look.c;
        let mut area = area;
        let foot = area.cut_bottom(look.u(26));
        let mut left = area.cut_left(look.u(248).min(area.w / 2));
        ui.box_fill(left, c.side);
        ui.box_fill(rect(left.right() - 1, left.y, 1, left.h), c.line);
        left = left.shrink(look.u(10));
        if ui.button(left.cut_top(look.u(34)), Some(Icon::Plus), "New machine", Kind::Primary, true) {
            let plan = Plan { cpus: 2, ram: 4096, storage: Storage::Dynamic, disk: 65_536 };
            self.dialog = Dialog::Edit(Draft { name: Editor::new(16), plan, replaces: None });
        }
        left.cut_top(look.u(10));

        let row = look.u(50);
        let files = shared.files;
        let plans = || files.iter().filter(|f| f.name[0] != 0).filter_map(|f| Some((f.name, decode(text_bytes(f))?)));
        if !plans().any(|(name, _)| name == self.selected) {
            self.selected = plans().next().map(|p| p.0).unwrap_or_default();
        }
        let picked = plans().find(|p| p.0 == self.selected);
        self.offset = ui.scroll(left, plans().count() as i32 * row, self.offset, row / 2);
        let list = ui.touchable(rect(left.x, left.y, left.w - look.u(12), left.h), true);
        ui.ring(left, list);
        let at = plans().position(|p| p.0 == self.selected).unwrap_or(0);
        let mut select = None;
        if let (Some(press), true) = (ui.key(), list.focused) {
            match press.key {
                Key::Up => select = plans().nth(at.saturating_sub(1)),
                Key::Down => select = plans().nth(at + 1),
                Key::Delete if picked.is_some() => self.dialog = Dialog::Delete,
                _ => {}
            }
            ui.handled |= matches!(press.key, Key::Up | Key::Down | Key::Delete);
        }
        let (mut count, mut cpus, mut ram, mut disk) = (0i32, 0u32, 0u32, 0u32);
        let clip = ui.g.clip;
        ui.g.clip = clip.and(left);
        for (name, plan) in plans() {
            let line = rect(left.x, left.y + count * row - self.offset, left.w - look.u(14), row - look.u(4));
            count += 1;
            cpus += plan.cpus;
            ram = ram.saturating_add(plan.ram);
            disk = disk.saturating_add(plan.image().1);
            if matches!(ui.input, Input::Press { .. }) && ui.over(line) && ui.over(left) {
                select = Some((name, plan));
            }
            if ui.painting() {
                if name == self.selected {
                    ui.g.plate(line, look.u(6), c.select);
                    ui.g.outline(line, look.u(6), c.accent);
                }
                let size = look.u(32);
                ui.icon(Icon::Machines, rect(line.x + look.u(8), line.y + (line.h - size) / 2, size, size), c.text);
                let mut detail = Text::EMPTY;
                detail.number(plan.cpus as u64).push(" CPU, ");
                amount(&mut detail, plan.ram);
                ui.pair(rect(line.x + look.u(48), line.y, line.w - look.u(54), line.h), name_of(&name), detail.as_str());
            }
        }
        ui.g.clip = clip;
        if let Some((name, _)) = select {
            self.selected = name;
            ui.touch();
        }

        let mut main = area.shrink(look.u(16));
        // Capability notice, always visible so nobody expects a start button.
        let notice = main.cut_bottom(look.u(if main.h > look.u(330) { 88 } else { 44 }));
        ui.card(notice, c.side);
        let mut inner = notice.shrink(look.u(12));
        let mark = inner.cut_left(look.u(34));
        ui.icon(Icon::Info, rect(mark.x, mark.y + look.u(2), look.u(22), look.u(22)), c.gold);
        let (vendor, vmx, svm, nested) = features;
        let title = if vmx || svm { "Hardware virtualization is visible" } else { "Hardware virtualization is not visible here" };
        ui.strong(inner.cut_top(look.u(20)), title, c.text);
        let mut detail = Text::from(crate::typeface::text_of(&vendor));
        detail.push(if nested { " processor in a virtual machine. " } else { " processor. " });
        detail.push("Plans work offline. Starting a guest still needs the host tools.");
        ui.paragraph(inner, detail.as_str(), c.muted);
        main.cut_bottom(look.u(12));

        if let Some((name, plan)) = picked {
            let head = main.cut_top(look.u(56));
            let size = look.u(48);
            ui.icon(Icon::Machines, rect(head.x, head.y, size, size), c.text);
            let room = rect(head.x + size + look.u(12), head.y, head.w - size - look.u(12), size);
            ui.styled(&look.title, rect(room.x, room.y, room.w, look.u(28)), name_of(&name), c.text, Align::Left);
            let kind = STORAGE.iter().find(|s| s.2 == plan.storage).map_or("", |s| s.0);
            let mut line = Text::from("Stopped   ");
            line.push(kind).push(" plan");
            ui.note(rect(room.x, room.y + look.u(28), room.w, look.u(18)), line.as_str());
            main.cut_top(look.u(8));
            let mut actions = main.cut_bottom(look.u(34));
            let (low, high) = plan.image();
            let mut values = [Text::EMPTY; 5];
            values[0].number(plan.cpus as u64).push(if plan.cpus == 1 { " virtual CPU" } else { " virtual CPUs" });
            amount(&mut values[1], plan.ram);
            if plan.disk == 0 { values[2].push("None"); } else { amount(&mut values[2], plan.disk); }
            values[3].push(match plan.storage { Storage::Live => "ISO", Storage::Install => "ISO once, then disk", _ => "Disk" });
            if high == 0 {
                values[4].push("No disk image");
            } else {
                amount(&mut values[4], low);
                if low != high {
                    values[4].push(" growing to ");
                    values[4].grouped(high as u64).push(" MiB");
                }
            }
            for (label, value) in ["Processors", "Memory", "Disk capacity", "Boot order", "Space on host"].into_iter().zip(&values) {
                let line = main.cut_top(look.u(26));
                ui.text(rect(line.x, line.y, look.u(130), line.h), label, c.muted, Align::Left);
                ui.text(rect(line.x + look.u(130), line.y, line.w - look.u(130), line.h), value.as_str(), c.text, Align::Left);
            }
            ui.button(actions.cut_left(look.u(84)), Some(Icon::Play), "Start", Kind::Plain, false);
            actions.cut_left(look.u(8));
            if ui.button(actions.cut_left(look.u(80)), Some(Icon::Pencil), "Edit", Kind::Plain, true) {
                let mut editor = Editor::new(16);
                editor.set(name_of(&name));
                self.dialog = Dialog::Edit(Draft { name: editor, plan, replaces: Some(name) });
            }
            actions.cut_left(look.u(8));
            if ui.button(actions.cut_left(look.u(92)), Some(Icon::Trash), "Delete", Kind::Danger, true) {
                self.dialog = Dialog::Delete;
            }
            actions.cut_left(look.u(8));
            if ui.button(actions.cut_left(look.u(120).min(actions.w)), Some(Icon::Prompt), "Registry", Kind::Plain, true) {
                shared.ask(Request::Command("vm registry\r"));
            }
        } else {
            ui.icon(Icon::Machines, rect(main.x + main.w / 2 - look.u(32), main.y + look.u(24), look.u(64), look.u(64)), c.text);
            ui.styled(&look.title, rect(main.x, main.y + look.u(96), main.w, look.u(30)), "No machines yet", c.text, Align::Center);
            ui.text(rect(main.x, main.y + look.u(128), main.w, look.u(20)), "Choose New machine to plan processors, memory and a disk.", c.muted, Align::Center);
        }

        let mut left_text = Text::EMPTY;
        left_text.number(count as u64).push(if count == 1 { " plan" } else { " plans" });
        let mut right = Text::from("All plans: ");
        right.number(cpus as u64).push(" CPUs, ");
        amount(&mut right, ram);
        right.push(" RAM, disks up to ");
        amount(&mut right, disk);
        status(ui, foot, left_text.as_str(), if count == 0 { "Plans work without virtualization support" } else { right.as_str() });
    }

    fn wizard(&mut self, ui: &mut Ui, shared: &mut Shared, area: Rect, mut draft: Draft) {
        let mut inner = super::dialog(ui, area, 460, 384);
        let look = ui.look;
        let c = look.c;
        let title = if draft.replaces.is_some() { "Edit machine" } else { "New machine" };
        ui.styled(&look.title, inner.cut_top(look.u(32)), title, c.text, Align::Left);
        inner.cut_top(look.u(4));
        let label = |inner: &mut Rect| {
            let line = inner.cut_top(look.u(34));
            inner.cut_top(look.u(10));
            (rect(line.x, line.y, look.u(112), line.h), rect(line.x + look.u(112), line.y, line.w - look.u(112), line.h))
        };
        let (name_label, name_box) = label(&mut inner);
        ui.text(name_label, "Name", c.muted, Align::Left);
        let entered = ui.field(name_box, &mut draft.name, "Lab");
        let (kind_label, kind_box) = label(&mut inner);
        ui.text(kind_label, "Storage", c.muted, Align::Left);
        let names = STORAGE.map(|s| s.0);
        let index = STORAGE.iter().position(|s| s.2 == draft.plan.storage).unwrap_or(0);
        let chosen = ui.segments(kind_box, &names, index);
        if chosen != index {
            draft.plan.storage = STORAGE.get(chosen).map_or(Storage::Dynamic, |s| s.2);
            draft.plan.disk = match draft.plan.storage {
                Storage::Live => 0,
                Storage::Install => 65_536,
                _ if draft.plan.disk == 0 => 65_536,
                _ => draft.plan.disk,
            };
            ui.touch();
        }
        for (label_text, list, which) in [("Processors", &CPUS[..], 0), ("Memory", &RAM[..], 1), ("Disk", &DISK[..], 2)] {
            let (text_area, mut control) = label(&mut inner);
            ui.text(text_area, label_text, c.muted, Align::Left);
            let current = match which { 0 => draft.plan.cpus, 1 => draft.plan.ram, _ => draft.plan.disk };
            let mut shown = Text::EMPTY;
            let value = control.cut_right(look.u(92));
            match which {
                0 => {
                    shown.number(current as u64);
                }
                _ if current == 0 => {
                    shown.push("None");
                }
                _ => amount(&mut shown, current),
            }
            ui.styled(&look.bold, value, shown.as_str(), c.text, Align::Right);
            if which == 2 && matches!(draft.plan.storage, Storage::Live | Storage::Install) {
                let reason = if draft.plan.storage == Storage::Live { "Runs from the ISO without a disk" } else { "The installer needs exactly 64 GiB" };
                ui.note(control, reason);
                ui.skip(1);
                continue;
            }
            let at = near(list, current);
            let next = ui.slider(control, at as i32, 0, list.len() as i32 - 1) as usize;
            if next != at {
                let pick = list.get(next).copied().unwrap_or(current);
                match which { 0 => draft.plan.cpus = pick, 1 => draft.plan.ram = pick, _ => draft.plan.disk = pick }
            }
        }
        let (low, high) = draft.plan.image();
        let mut summary = Text::EMPTY;
        if high == 0 {
            summary.push("No virtual disk is created.");
        } else {
            summary.push("Image file: ");
            amount(&mut summary, low);
            if low != high {
                summary.push(" at first, up to ").grouped(high as u64).push(" MiB");
            }
        }

        let mut line = inner.cut_bottom(look.u(34));
        let typed = draft.name.text;
        let good = valid_name(typed.as_str());
        if good || typed.is_empty() {
            ui.note(inner.cut_top(look.u(20)), summary.as_str());
        } else {
            ui.styled(&look.small, inner.cut_top(look.u(20)), "Names use letters, digits, dots, dashes or underscores.", c.gold, Align::Left);
        }
        let save = ui.button(line.cut_right(look.u(120)), Some(Icon::Check), "Save plan", Kind::Primary, good);
        line.cut_right(look.u(10));
        let cancel = ui.button(line.cut_right(look.u(92)), None, "Cancel", Kind::Plain, true) || super::escaped(ui);
        self.dialog = Dialog::Edit(draft);
        if cancel {
            self.dialog = Dialog::None;
            return;
        }
        if !(save || (entered && good)) {
            return;
        }
        // Host tools treat names that differ only by case as the same machine.
        let name = typed.as_str();
        let own = |n: &Name| draft.replaces.is_some_and(|old| old == *n);
        let clash = shared.files.iter().any(|f| {
            f.name[0] != 0 && !own(&f.name) && decode(text_bytes(f)).is_some() && name_of(&f.name).eq_ignore_ascii_case(name)
        });
        if clash {
            return shared.toast(Tone::Bad, &["Another plan already uses that name."]);
        }
        let text = draft.plan.encode();
        debug_assert!(text.as_bytes().len() <= TEXT_BYTES);
        let same = draft.replaces.is_some_and(|old| name_of(&old) == name);
        if let (Some(old), false) = (draft.replaces, same) {
            if !shared.outcome(sys::rename(name_of(&old), name), "Renamed to", name) {
                return;
            }
        }
        if shared.outcome(sys::save(name, text.as_bytes(), draft.replaces.is_none()), "Saved plan", name) {
            sys::log(Text::from("plan ").push(name).push(" ").push(text.as_str()).as_str());
            self.selected = pack(name);
            self.dialog = Dialog::None;
        }
    }
}

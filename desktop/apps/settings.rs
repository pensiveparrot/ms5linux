//! Desktop preferences and the state of the storage. Changes apply at once and
//! persist only on request, because every save replaces the last saved state.
use crate::{
    abi,
    edit::Text,
    gfx::{rect, rgb, Rect},
    icons::Icon,
    path::Path,
    shared::{problem, Request, Shared, Tone, SCALES, SETTINGS_FILE},
    sys,
    typeface::{text_of, Align},
    ui::{Kind, Ui},
    wallpaper,
};

pub struct Page {
    section: usize,
    offset: i32,
    /// Result of the last check: damaged items and the first of them.
    checked: Option<(u32, Path)>,
}

const SECTIONS: [(&str, Icon); 5] = [
    ("Appearance", Icon::Pencil), ("Pointer", Icon::Pointer), ("Keyboard", Icon::Keyboard), ("Storage", Icon::Save), ("About", Icon::Info),
];
/// Height of each section before interface scaling.
const TALL: [i32; 5] = [428, 200, 288, 372, 300];

impl Page {
    pub const fn new() -> Self {
        Self { section: 0, offset: 0, checked: None }
    }

    pub fn run(&mut self, ui: &mut Ui, shared: &mut Shared, area: Rect) {
        let look = ui.look;
        let c = look.c;
        let mut area = area;
        let mut left = area.cut_left(look.u(176));
        ui.box_fill(left, c.side);
        ui.box_fill(rect(left.right() - 1, left.y, 1, left.h), c.line);
        left = left.shrink(look.u(10));
        for (i, (label, icon)) in SECTIONS.iter().enumerate() {
            let line = left.cut_top(look.u(38)).shrink(1);
            let reply = ui.touchable(line, true);
            if ui.painting() {
                let on = i == self.section;
                if on || reply.hot {
                    ui.g.plate(line, look.u(6), if on { c.select } else { c.hover });
                }
                let size = look.u(16);
                ui.icon(*icon, rect(line.x + look.u(10), line.y + (line.h - size) / 2, size, size), if on { c.text } else { c.muted });
                ui.text(rect(line.x + look.u(36), line.y, line.w - look.u(40), line.h), label, if on { c.text } else { c.muted }, Align::Left);
            }
            ui.ring(line, reply);
            if reply.clicked {
                self.section = i;
                self.offset = 0;
            }
        }
        let save = left.cut_bottom(look.u(34));
        if ui.button(save, Some(Icon::Save), "Save settings", Kind::Primary, true) {
            let record = shared.settings.encode();
            if shared.outcome(sys::save(SETTINGS_FILE, record.as_bytes(), false), "Saved", SETTINGS_FILE) {
                sys::log(record.as_str());
            }
        }
        ui.note(left.cut_bottom(look.u(22)), "Kept in desktop.cfg");

        // The right side scrolls when the window is too short for a section.
        let tall = look.u(TALL.get(self.section).copied().unwrap_or(0));
        let offset = ui.follow(area, self.offset);
        self.offset = ui.scroll(area, tall, offset, look.u(24));
        let clip = ui.g.clip;
        ui.g.clip = clip.and(area);
        ui.port = area;
        let edge = look.u(20);
        let mut main = rect(area.x + edge, area.y + edge - self.offset, area.w - 2 * edge, tall.max(area.h) - 2 * edge);
        let before = shared.settings;
        let title = SECTIONS.get(self.section).map_or("", |s| s.0);
        ui.styled(&look.title, main.cut_top(look.u(34)), title, c.text, Align::Left);
        main.cut_top(look.u(4));
        match self.section {
            0 => {
                ui.note(main.cut_top(look.u(22)), if before.contrast { "High contrast uses a plain background" } else { "Wallpaper" });
                let row = main.cut_top(look.u(92));
                let gap = look.u(8);
                let count = wallpaper::NAMES.len() as i32;
                for (i, name) in wallpaper::NAMES.iter().enumerate() {
                    let w = (row.w - gap * (count - 1)) / count;
                    let tile = rect(row.x + i as i32 * (w + gap), row.y, w, row.h);
                    let reply = ui.touchable(tile, true);
                    if ui.painting() {
                        let on = before.wallpaper == i;
                        ui.card(tile, if reply.hot { c.hover } else { c.raised });
                        let picture = rect(tile.x + 4, tile.y + 4, tile.w - 8, tile.h - look.u(28));
                        swatch(ui, picture, i);
                        if on {
                            ui.g.outline(tile, look.u(8), c.accent);
                            ui.g.outline(tile.shrink(1), look.u(7), c.accent);
                        }
                        ui.styled(&look.small, rect(tile.x, tile.bottom() - look.u(24), tile.w, look.u(22)), name, if on { c.text } else { c.muted }, Align::Center);
                    }
                    ui.ring(tile, reply);
                    if reply.clicked {
                        shared.settings.wallpaper = i;
                    }
                }
                main.cut_top(look.u(14));
                let line = main.cut_top(look.u(42));
                ui.pair(rect(line.x, line.y, look.u(170), line.h), "Interface size", "Text, icons and controls");
                let now = shared.fit(before.percent);
                let at = SCALES.iter().position(|&s| s == now).unwrap_or(0);
                let count = SCALES.iter().filter(|&&s| shared.fit(s) == s).count();
                let wide = (line.w - look.u(176)).min(look.u(75) * count as i32);
                let labels = ["100%", "125%", "150%", "200%"];
                let next = ui.segments(rect(line.right() - wide, line.y + look.u(5), wide, look.u(32)), labels.get(..count).unwrap_or_default(), at);
                if next != at {
                    shared.settings.percent = SCALES.get(next).copied().unwrap_or(100);
                }
                main.cut_top(look.u(8));
                shared.settings.contrast = ui.toggle(main.cut_top(look.u(44)), "High contrast", "White and yellow on black", before.contrast);
                shared.settings.icons = ui.toggle(main.cut_top(look.u(44)), "Desktop icons", "Show application icons on the desktop", before.icons);
                shared.settings.seconds = ui.toggle(main.cut_top(look.u(44)), "Seconds in the clock", "", before.seconds);
                if shared.info.live == 0 {
                    shared.settings.start = ui.toggle(main.cut_top(look.u(44)), "Start with the desktop", "Otherwise the text console opens first", before.start);
                }
            }
            1 => {
                let line = main.cut_top(look.u(44));
                ui.pair(rect(line.x, line.y, look.u(180), line.h), "Pointer speed", "For relative movement");
                shared.settings.speed = ui.slider(rect(line.x + look.u(190), line.y, line.w - look.u(190), line.h), before.speed, 1, 10);
                main.cut_top(look.u(8));
                shared.settings.swap = ui.toggle(main.cut_top(look.u(44)), "Swap buttons", "Use the right button for selecting", before.swap);
                main.cut_top(look.u(10));
                let kind = match shared.info.pointer {
                    0 => "No pointer detected. Every action also works from the keyboard.",
                    1 => "PS/2 pointer without a wheel.",
                    2 => "PS/2 pointer with a wheel. Click inside the VM window to capture it. The host key releases it.",
                    _ => "Absolute pointer. It moves in and out of the VM window freely.",
                };
                ui.paragraph(main, kind, c.muted);
            }
            2 => {
                ui.note(main.cut_top(look.u(22)), "Layout for every window and the console");
                let names = ["US", "UK", "Dvorak", "Greek", "Korean"];
                let at = shared.info.layout as usize;
                let next = ui.segments(main.cut_top(look.u(34)), &names, at);
                if next != at {
                    shared.ask(Request::Layout(next));
                }
                main.cut_top(look.u(14));
                for (keys, action) in [
                    ("F1  F3  F4", "Switch to US, Greek or Korean"),
                    ("Alt+F2", "Type a Unicode value, then Enter"),
                    ("Tab", "Move between controls"),
                    ("Alt+Tab", "Switch windows"),
                    ("Alt+F4", "Close the window"),
                    ("Super or Ctrl+Esc", "Open the launch menu"),
                    ("Super+arrows", "Snap, maximize or restore"),
                    ("Esc, then Tab", "Leave the text of a note"),
                ] {
                    let line = main.cut_top(look.u(26));
                    ui.strong(rect(line.x, line.y, look.u(150), line.h), keys, c.gold);
                    ui.text(rect(line.x + look.u(156), line.y, line.w - look.u(156), line.h), action, c.text, Align::Left);
                }
            }
            3 => self.storage(ui, shared, main),
            _ => {
                let mut head = main.cut_top(look.u(96));
                let mark = head.cut_left(look.u(96));
                if ui.painting() {
                    let (x, y) = mark.center();
                    crate::icons::emblem(ui.g, (x as f32, y as f32), look.u(42) as f32);
                }
                head.cut_left(look.u(12));
                head.cut_top(look.u(16));
                ui.styled(&look.title, head.cut_top(look.u(30)), "ms5linux desktop", c.text, Align::Left);
                ui.note(head.cut_top(look.u(20)), "Experimental M3 preview");
                main.cut_top(look.u(8));
                let mut size = Text::EMPTY;
                size.number(shared.info.width as u64).push(" x ").number(shared.info.height as u64).push(", software rendered");
                let mut memory = Text::EMPTY;
                memory.grouped(shared.info.arena_bytes >> 20).push(" MiB private to the desktop");
                for (label, value) in [
                    ("Display", size.as_str()),
                    ("Memory", memory.as_str()),
                    ("Isolation", "Ring-3 task with its own address space"),
                    ("Storage", if shared.info.live != 0 { "RAM only, erased at shutdown" } else { "Checksummed volumes on disk" }),
                    ("Code", "Written from scratch, no outside libraries"),
                ] {
                    let line = main.cut_top(look.u(26));
                    ui.text(rect(line.x, line.y, look.u(100), line.h), label, c.muted, Align::Left);
                    ui.text(rect(line.x + look.u(100), line.y, line.w - look.u(100), line.h), value, c.text, Align::Left);
                }
            }
        }
        ui.g.clip = clip;
        let after = shared.settings;
        if after != before {
            ui.touch();
            let restyle = after.wallpaper != before.wallpaper || after.percent != before.percent || after.contrast != before.contrast;
            shared.ask(if restyle { Request::Restyle } else { Request::Repaint });
        }
    }
}

impl Page {
    fn storage(&mut self, ui: &mut Ui, shared: &mut Shared, area: Rect) {
        let look = ui.look;
        let c = look.c;
        let mut main = area;
        let mut request = abi::NO_REQUEST;
        let result = sys::tree(abi::SPACE, &mut request, &mut []);
        if result != abi::OK {
            ui.paragraph(main, problem(result), c.muted);
            return ui.skip(3);
        }
        ui.note(main.cut_top(look.u(22)), "Your files under /home");
        let bar = main.cut_top(look.u(14));
        if ui.painting() {
            let used = (bar.w as u64 * request.offset / request.size.max(1)) as i32;
            ui.g.plate(bar, bar.h / 2, c.field);
            ui.g.plate(rect(bar.x, bar.y, used.max(bar.h), bar.h), bar.h / 2, c.accent);
            ui.g.outline(bar, bar.h / 2, c.line);
        }
        main.cut_top(look.u(10));
        let (mut space, mut items, mut saves) = (Text::EMPTY, Text::EMPTY, Text::EMPTY);
        space.size(request.offset).push(" used, ").size(request.total).push(" free of ").size(request.size);
        items.grouped(request.count as u64);
        saves.grouped(request.tag);
        for (label, value) in [
            ("Space", space.as_str()),
            ("Items", items.as_str()),
            ("Saved changes", saves.as_str()),
            ("Kept", if shared.info.live != 0 { "In RAM until shutdown" } else { "On disk" }),
            ("Condition", match request.flags {
                abi::HEALTHY => "Healthy",
                abi::USED_OLDER => "Repaired. The last change may be missing",
                abi::HAS_DAMAGE => "Damaged, read-only",
                _ => "Stopped after a disk error, read-only",
            }),
        ] {
            let line = main.cut_top(look.u(26));
            ui.text(rect(line.x, line.y, look.u(130), line.h), label, c.muted, Align::Left);
            ui.text(rect(line.x + look.u(130), line.y, line.w - look.u(130), line.h), value, c.text, Align::Left);
        }
        main.cut_top(look.u(14));
        let mut line = main.cut_top(look.u(34));
        if ui.button(line.cut_left(look.u(160)), Some(Icon::Check), "Check every file", Kind::Primary, true) {
            let mut check = abi::Request { path: Path::from(b"/home"), ..abi::NO_REQUEST };
            match sys::tree(abi::CHECK, &mut check, &mut []) {
                abi::OK => self.checked = Some((check.count, check.other)),
                error => shared.toast(Tone::Bad, &[problem(error)]),
            }
            sys::log("checked storage");
        }
        line.cut_left(look.u(8));
        if ui.button(line.cut_left(look.u(124)), Some(Icon::Folder), "Open Files", Kind::Plain, true) {
            shared.ask(Request::Show(Path::from(b"/home")));
        }
        line.cut_left(look.u(8));
        if ui.button(line.cut_left(look.u(124)), Some(Icon::Trash), "Open trash", Kind::Plain, true) {
            shared.ask(Request::Show(Path::from(b"/home/.trash")));
        }
        main.cut_top(look.u(12));
        let mut text = Text::EMPTY;
        match &self.checked {
            None => {
                text.push("Every block carries a checksum. A check reads all of them and compares.");
            }
            Some((0, _)) => {
                text.push("Every checksum matched. No file is damaged.");
            }
            Some((count, first)) => {
                text.grouped(*count as u64).push(" damaged. The first is ").push(text_of(first.as_bytes())).push(".");
            }
        }
        ui.paragraph(main, text.as_str(), if self.checked.is_some_and(|c| c.0 != 0) { c.gold } else { c.muted });
    }
}

/// Small stand-in for each wallpaper.
fn swatch(ui: &mut Ui, area: Rect, index: usize) {
    let (top, bottom) = [(0x14070b, 0x5a101c), (0x0d0608, 0x8a1a2a), (0x12080c, 0x401019), (0x050304, 0x0b0608)].get(index).copied().unwrap_or((0, 0));
    ui.g.gradient(area, rgb(top), rgb(bottom));
    let (x, y) = (area.x as f32 + area.w as f32 * 0.62, area.y as f32 + area.h as f32 * 0.5);
    let r = area.h as f32 * 0.34;
    let clip = ui.g.clip;
    ui.g.clip = clip.and(area);
    match index {
        0 => crate::icons::emblem(ui.g, (x, y), r),
        1 => {
            for i in 1..12 {
                let (px, py) = ((i * 37 % 97) as f32 / 97.0, (i * i * 29 % 89) as f32 / 89.0);
                ui.g.disc(area.x as f32 + px * area.w as f32, area.y as f32 + py * area.h as f32, 1.2 + (i % 3) as f32 * 0.5, rgb(0xffb060));
            }
        }
        2 => {
            let place = crate::dragon::Place { x: area.x as f32 + area.w as f32 * 0.25, y: area.bottom() as f32 - area.h as f32 * 0.22, scale: area.h as f32 / 120.0 };
            crate::dragon::cloud(ui.g, place, rgb(0xa32030), rgb(0x2c0d15));
        }
        _ => {}
    }
    ui.g.clip = clip;
}

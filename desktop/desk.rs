//! Windows, taskbar, launch menu and input routing. The desktop repaints only
//! damaged rectangles, back to front, and copies those to the display.
use crate::{
    abi,
    apps::Apps,
    edit::{Clip, Editor, Text},
    gfx::{rect, rgb, rgba, sprite_size, Canvas, Rect},
    icons::{self, Icon},
    keys::{Change, Key, Keyboard, Press},
    rt::{limit, sqrt, unit},
    shared::{About, App, Request, Shared, Tone, APPS, APP_COUNT, SETTINGS_FILE},
    sys::{self, PREVIEW},
    typeface::Align,
    ui::{Input, Kind, Look, Memory, Ui},
    wallpaper::{self, DEFAULT, FACE, HOURLY, ORDER, PICTURES, THUMB},
};

#[derive(Clone, Copy, PartialEq, Debug)]
enum Fit {
    Free,
    Full,
    Left,
    Right,
}

#[derive(Clone, Copy)]
struct Window {
    open: bool,
    hidden: bool,
    area: Rect,
    /// Place of the window while it is neither maximized nor snapped.
    saved: Rect,
    fit: Fit,
    /// Place chosen by the user with the interface size at that time, and
    /// what the present size made of it.
    chosen: (Rect, i32),
    styled: Rect,
    mem: Memory,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Spot {
    Nothing,
    Icon(usize),
    Start,
    Task(App),
    Clock,
    ShowDesktop,
    Bar,
    Title(App),
    Control(App, usize),
    Edge(App, u8),
    Content(App),
    Overlay,
}

const LEFT: u8 = 1;
const RIGHT: u8 = 2;
const TOP: u8 = 4;
const BOTTOM: u8 = 8;

#[derive(Clone, Copy, PartialEq)]
enum Drag {
    None,
    /// Pointer offset inside the window, and where the drag began.
    Move { app: App, dx: i32, dy: i32, moved: bool, x: i32, y: i32 },
    Size { app: App, edges: u8, from: Rect, x: i32, y: i32 },
    Content(App),
    Press(Spot),
    Overlay,
}

#[derive(Clone, Copy, PartialEq)]
enum Overlay {
    None,
    Menu,
    Switcher(usize),
    Power,
    Context(i32, i32),
}

/// Screen-size pixel layers, plus one tile per application for previews.
pub struct Layers {
    pub screen: &'static mut [u32],
    pub wallpaper: &'static mut [u32],
    pub frosted: &'static mut [u32],
    /// Offscreen space for blurring and for painting previews.
    pub work: &'static mut [u32],
    pub previews: &'static mut [u32],
}

/// Buffers for file contents, handed to the applications at startup.
pub struct Documents {
    listing: &'static mut [u8],
    order: &'static mut [u32],
    choices: &'static mut [u8],
    choice_order: &'static mut [u32],
    paths: [&'static mut [u8]; 3],
    preview: &'static mut [u8],
    text: &'static mut [u8],
    lines: &'static mut [u32],
    history: &'static mut [u8],
    scratch: &'static mut [u8],
    clip: &'static mut [u8],
    thumbs: &'static mut [u32],
    face: &'static mut [u32],
}

const MIB: usize = 1 << 20;

fn numbers(bytes: &'static mut [u8]) -> &'static mut [u32] {
    // Any bit pattern is a valid number.
    unsafe { bytes.align_to_mut::<u32>().1 }
}

impl Documents {
    pub fn new(take: &mut dyn FnMut(usize) -> &'static mut [u8]) -> Self {
        Self {
            listing: take(2 * MIB),
            order: numbers(take(MIB / 4)),
            choices: take(MIB / 2),
            choice_order: numbers(take(MIB / 16)),
            paths: [take(MIB / 2), take(MIB / 2), take(MIB / 2)],
            preview: take(MIB / 32),
            text: take(4 * MIB + crate::document::HEAD),
            lines: numbers(take(4 * MIB)),
            history: take(4 * MIB),
            scratch: take(6 * MIB),
            clip: take(4 * MIB),
            thumbs: numbers(take(4 * (THUMB.0 * THUMB.1) as usize * PICTURES)),
            face: numbers(take(4 * (FACE.0 * FACE.1) as usize)),
        }
    }
}

const DAMAGE: usize = 12;
const PINNED: [App; 6] = [App::Files, App::Notes, App::Terminal, App::Machines, App::Calculator, App::Settings];
const CONTEXT: [(&str, Icon, Request); 7] = [
    ("New note", Icon::Plus, Request::Compose(None)),
    ("Browse files", Icon::Folder, Request::Open(App::Files)),
    ("Open terminal", Icon::Prompt, Request::Open(App::Terminal)),
    ("Next background", Icon::Restore, Request::Background),
    ("Desktop settings", Icon::Pencil, Request::Open(App::Settings)),
    ("Task manager", Icon::Info, Request::Open(App::Monitor)),
    ("Full-screen console", Icon::Back, Request::Console),
];
/// Timer rate on the tested profile. Only used for feedback timing.
pub const SECOND: u64 = 62;

pub struct Desk {
    pub look: Look,
    pub clip: Clip,
    pub shared: Shared,
    pub apps: Apps,
    windows: [Window; APP_COUNT],
    /// Open windows from back to front, then unused entries.
    order: [App; APP_COUNT],
    count: usize,
    size: (i32, i32),
    keyboard: Keyboard,
    pub pointer: (i32, i32),
    rest: (f32, f32),
    buttons: u8,
    drag: Drag,
    hover: Spot,
    snap: Fit,
    overlay: Overlay,
    menu_query: Editor,
    menu_choice: usize,
    menu_mem: Memory,
    selected_icon: usize,
    icon_focus: bool,
    toast: Option<(Text, Tone, u64)>,
    last_click: (u64, i32, i32),
    damage: [Rect; DAMAGE],
    damaged: usize,
    clock_shown: u64,
    previewed: [u64; APP_COUNT],
    preview_for: Option<App>,
    preview_size: [(i32, i32); APP_COUNT],
    ticks: u64,
    sampled: (u64, u64, u64),
    /// Hour of the wallpaper on display.
    hour: u32,
    /// The background that is painted now.
    backdrop: Option<(usize, bool)>,
    /// Saved changes that the file lists on screen show.
    listed: (u32, u64),
}

const CLOSED: Window = Window {
    open: false, hidden: false, area: Rect::EMPTY, saved: Rect::EMPTY, fit: Fit::Free, chosen: (Rect::EMPTY, 100), styled: Rect::EMPTY,
    mem: Memory { focus: 0, hot: 0, held: 0, keys: false, changed: false, back: None, reveal: Rect::EMPTY },
};

impl Desk {
    pub const fn new() -> Self {
        Self {
            look: Look::new(),
            clip: Clip::new(),
            shared: Shared::new(),
            apps: Apps::new(),
            windows: [CLOSED; APP_COUNT],
            order: [App::Files; APP_COUNT],
            count: 0,
            size: (0, 0),
            keyboard: Keyboard { mods: crate::keys::Mods { shift: false, ctrl: false, alt: false, logo: false }, tapped: false },
            pointer: (0, 0),
            rest: (0.0, 0.0),
            buttons: 0,
            drag: Drag::None,
            hover: Spot::Nothing,
            snap: Fit::Free,
            overlay: Overlay::None,
            menu_query: Editor::new(24),
            menu_choice: 0,
            menu_mem: CLOSED.mem,
            selected_icon: 0,
            icon_focus: false,
            toast: None,
            last_click: (0, -100, -100),
            damage: [Rect::EMPTY; DAMAGE],
            damaged: 0,
            clock_shown: 0,
            previewed: [0; APP_COUNT],
            preview_for: None,
            preview_size: [(0, 0); APP_COUNT],
            ticks: 0,
            sampled: (0, 0, 0),
            hour: 0,
            backdrop: None,
            listed: (0, 0),
        }
    }

    pub fn start(&mut self, layers: &mut Layers, ink: &'static mut [u8], documents: Documents) {
        let Documents { listing, order, choices, choice_order, paths, preview, text, lines, history, scratch, clip, thumbs, face } = documents;
        let (files, notes) = (&mut self.apps.files, &mut self.apps.notes);
        (files.list.bytes, files.list.order, files.preview) = (listing, order, preview);
        [files.batch.bytes, files.clip.bytes, files.undo.bytes] = paths;
        (notes.chooser.list.bytes, notes.chooser.list.order, notes.scratch) = (choices, choice_order, scratch);
        notes.doc.equip(text, lines, history);
        self.clip.bytes = clip;
        (self.shared.thumbs, self.shared.face) = (thumbs, face);
        self.shared.info = sys::info();
        self.size = (self.shared.info.width as i32, self.shared.info.height as i32);
        self.pointer = (self.size.0 / 2, self.size.1 / 2);
        self.ticks = self.shared.info.ticks;
        self.look.ink.bytes = ink;
        self.shared.refresh();
        let file = self.shared.find(SETTINGS_FILE);
        let saved = file.and_then(|f| crate::shared::Settings::decode(crate::shared::name_of(&f.text)));
        self.shared.settings = saved.unwrap_or(self.shared.settings);
        self.restyle(layers);
        if saved.is_none() {
            self.open(App::Welcome); // new here
        }
        if self.apps.notes.check_draft() {
            self.open(App::Notes); // the last session ended with unsaved text
        }
        // The desktop covers the console, where the kernel printed a warning.
        let mut request = abi::NO_REQUEST;
        if sys::tree(abi::SPACE, &mut request, &mut []) == abi::OK {
            let notice = match request.flags {
                abi::USED_OLDER => "Your files were repaired at startup. The last change may be missing.",
                abi::HAS_DAMAGE => "Some files are damaged. Everything is read-only. See Storage in Settings.",
                _ => "",
            };
            if !notice.is_empty() {
                self.toast = Some((Text::from(notice), Tone::Bad, self.ticks + SECOND * 10));
            }
        }
        self.sampled = (self.shared.info.cycles, self.shared.info.idle_cycles, self.ticks);
    }

    /// Small pictures for the settings and the welcome window, made when the
    /// window first opens. They never change.
    fn prepare_pictures(&mut self, layers: &mut Layers) {
        if self.slot(App::Settings).open && !core::mem::replace(&mut self.shared.painted, true) {
            let size = (THUMB.0 * THUMB.1) as usize;
            for (i, px) in self.shared.thumbs.chunks_exact_mut(size).enumerate() {
                wallpaper::paint(&mut Canvas::new(px, THUMB.0, THUMB.1), i, layers.work);
            }
        }
        if self.slot(App::Welcome).open && !core::mem::replace(&mut self.shared.faced, true) {
            wallpaper::face(&mut Canvas::new(self.shared.face, FACE.0, FACE.1), layers.work);
        }
    }

    fn restyle(&mut self, layers: &mut Layers) {
        let settings = self.shared.settings;
        let (before, percent) = (self.look.percent.max(1), self.shared.fit(settings.percent));
        self.look.build(percent, settings.contrast);
        let (w, h) = self.size;
        self.hour = self.shared.hour();
        let wanted = Some((wallpaper::picture(settings.wallpaper, self.hour), settings.contrast));
        if core::mem::replace(&mut self.backdrop, wanted) == wanted {
            // The picture is there already. Only sizes or colors changed.
        } else if settings.contrast {
            layers.wallpaper.fill(rgb(0));
            layers.frosted.fill(rgb(0));
        } else {
            let picture = wallpaper::picture(settings.wallpaper, self.hour);
            wallpaper::paint(&mut Canvas::new(layers.wallpaper, w, h), picture, layers.work);
            wallpaper::frost(layers.frosted, layers.wallpaper, layers.work, w, h);
        }
        self.damage_all();
        if percent == before {
            return; // only the picture changed
        }
        // Windows grow and shrink around their middle and stay on the screen.
        // A window that was not moved since returns to its old place later.
        let work = self.work_area();
        for i in 0..self.count {
            let Some(&app) = self.order.get(i) else { break };
            let window = self.slot(app);
            let now = if window.fit == Fit::Free { window.area } else { window.saved };
            if now != window.styled {
                window.chosen = (now, before);
            }
            let (from, size) = (window.chosen.0, window.chosen.1.max(1));
            let (w, h) = ((from.w * percent / size).min(work.w), (from.h * percent / size).min(work.h));
            let (x, y) = (from.x + (from.w - w) / 2, from.y + (from.h - h) / 2);
            let next = rect(limit(x, 0, work.right() - w), limit(y, 0, work.bottom() - h), w, h);
            (window.area, window.saved) = (next, next);
            self.refit(app);
            let window = self.slot(app);
            if window.fit == Fit::Free {
                window.saved = window.area;
            }
            window.styled = window.saved;
        }
    }

    /// Where the front window is, for the pictures of the manual.
    #[allow(dead_code)]
    pub fn front_area(&self) -> Rect {
        self.front().map_or(self.screen(), |app| self.window(app).area)
    }

    // --- Geometry --------------------------------------------------------

    fn screen(&self) -> Rect {
        rect(0, 0, self.size.0, self.size.1)
    }

    fn bar(&self) -> Rect {
        let mut all = self.screen();
        all.cut_bottom(self.look.u(46))
    }

    fn work_area(&self) -> Rect {
        let mut all = self.screen();
        all.cut_bottom(self.look.u(46));
        all
    }

    fn title_height(&self) -> i32 {
        self.look.u(36)
    }

    fn window(&self, app: App) -> Window {
        self.windows.get(app as usize).copied().unwrap_or(CLOSED)
    }

    fn slot(&mut self, app: App) -> &mut Window {
        let index = (app as usize).min(APP_COUNT - 1);
        &mut self.windows[index]
    }

    fn content(&self, app: App) -> Rect {
        let mut area = self.window(app).area;
        area.cut_top(self.title_height());
        rect(area.x + 1, area.y, area.w - 2, area.h - 1)
    }

    pub fn front(&self) -> Option<App> {
        let visible = self.order.get(..self.count)?.iter().rev();
        visible.copied().find(|&app| !self.window(app).hidden)
    }

    /// Topmost window under a point, including its resize margin.
    fn window_at(&self, x: i32, y: i32) -> Option<App> {
        let stack = self.order.get(..self.count)?.iter().rev();
        stack.copied().find(|&app| {
            let w = self.window(app);
            !w.hidden && w.area.grow(if w.fit == Fit::Free { 4 } else { 0 }).has(x, y)
        })
    }

    fn controls(&self, app: App) -> [Rect; 3] {
        let area = self.window(app).area;
        let w = self.look.u(44);
        let h = self.title_height() - 1;
        [0, 1, 2].map(|i| rect(area.right() - 1 - w * (3 - i), area.y + 1, w, h))
    }

    /// Running applications that are not pinned follow the pinned ones.
    fn tasks(&self) -> ([App; APP_COUNT], usize) {
        let mut list = [App::Files; APP_COUNT];
        let mut used = 0;
        for about in &APPS {
            let pinned = PINNED.contains(&about.app);
            if pinned || self.window(about.app).open {
                if let Some(slot) = list.get_mut(used) {
                    *slot = about.app;
                    used += 1;
                }
            }
        }
        (list, used)
    }

    fn task_area(&self, index: usize) -> Rect {
        let bar = self.bar();
        let w = self.look.u(50);
        rect(bar.x + self.look.u(62) + index as i32 * w, bar.y, w, bar.h)
    }

    fn start_area(&self) -> Rect {
        let bar = self.bar();
        rect(bar.x, bar.y, self.look.u(58), bar.h)
    }

    fn show_area(&self) -> Rect {
        let mut bar = self.bar();
        bar.cut_right(self.look.u(12))
    }

    fn clock_area(&self) -> Rect {
        let mut bar = self.bar();
        bar.cut_right(self.look.u(12));
        bar.cut_right(self.look.u(136))
    }

    fn icon_area(&self, index: usize) -> Rect {
        let work = self.work_area();
        let (w, h) = (self.look.u(122), self.look.u(94));
        let rows = ((work.h - self.look.u(16)) / h.max(1)).max(1);
        let (column, row) = (index as i32 / rows, index as i32 % rows);
        rect(self.look.u(12) + column * w, self.look.u(12) + row * h, w - self.look.u(6), h - self.look.u(6))
    }

    fn menu_area(&self) -> Rect {
        let work = self.work_area();
        let w = self.look.u(560).min(work.w);
        let h = self.look.u(512).min(work.h);
        rect(0, work.bottom() - h, w, h)
    }

    fn context_area(&self, x: i32, y: i32) -> Rect {
        let (w, h) = (self.look.u(224), self.look.u(36) * CONTEXT.len() as i32 + self.look.u(12));
        let work = self.work_area();
        rect(x.min(work.right() - w), y.min(work.bottom() - h), w, h)
    }

    fn power_area(&self) -> Rect {
        self.screen().middle(self.look.u(440).min(self.size.0), self.look.u(214).min(self.size.1))
    }

    fn switcher_area(&self) -> Rect {
        let (count, tile, columns) = (self.count.max(1) as i32, self.switch_tile(), self.switch_columns());
        let rows = (count + columns - 1) / columns.max(1);
        self.screen().middle(columns * tile.0 + self.look.u(28), rows * tile.1 + self.look.u(28))
    }

    fn switch_columns(&self) -> i32 {
        let count = self.count.max(1) as i32;
        let most = ((self.size.0 - self.look.u(60)) / self.look.u(170).max(1)).max(1);
        // Two even rows look better than one long row with a stray tile.
        most.min(if count > 6 { (count + 1) / 2 } else { count })
    }

    fn switch_tile(&self) -> (i32, i32) {
        let room = (self.size.0 - self.look.u(60)) / self.switch_columns().max(1);
        let width = room.min(self.look.u(236));
        (width, width * 3 / 4 + self.look.u(16))
    }

    fn toast_area(&self) -> Rect {
        let work = self.work_area();
        let (w, h) = (self.look.u(340), self.look.u(76));
        rect(work.right() - w - self.look.u(14), work.bottom() - h - self.look.u(14), w, h)
    }

    fn preview_area(&self, app: App) -> Rect {
        let (tasks, used) = self.tasks();
        let index = tasks.iter().take(used).position(|&t| t == app).unwrap_or(0);
        let item = self.task_area(index);
        let work = self.work_area();
        let pad = self.look.u(8);
        let label = self.look.bold.width(app.about().name) + 2 * pad;
        let (mut w, mut h) = (label, self.look.u(30));
        if self.window(app).open {
            let (pw, ph) = self.preview_size.get(app as usize).copied().unwrap_or((0, 0));
            w = w.max(pw + 2 * pad);
            h += ph + pad;
        }
        let x = limit(item.x + (item.w - w) / 2, pad, work.right() - w - pad);
        rect(x, work.bottom() - h - self.look.u(6), w, h)
    }

    // --- Damage ----------------------------------------------------------

    pub fn damage(&mut self, area: Rect) {
        let mut area = area.and(self.screen());
        if area.is_empty() {
            return;
        }
        // Join rectangles when the joint area costs little more to repaint.
        let mut i = 0;
        while i < self.damaged {
            let Some(&other) = self.damage.get(i) else { break };
            let joint = area.union(other);
            if joint.area() <= (area.area() + other.area()) * 5 / 4 || self.damaged == DAMAGE {
                area = joint;
                self.damaged -= 1;
                let last = self.damage.get(self.damaged).copied().unwrap_or_default();
                if let Some(slot) = self.damage.get_mut(i) {
                    *slot = last;
                }
                i = 0;
            } else {
                i += 1;
            }
        }
        if let Some(slot) = self.damage.get_mut(self.damaged) {
            *slot = area;
            self.damaged += 1;
        }
    }

    pub fn damage_all(&mut self) {
        self.damaged = 0;
        self.damage(self.screen());
    }

    fn damage_window(&mut self, app: App) {
        // Cover the shadow as well as the frame.
        self.damage(self.window(app).area.grow(26));
    }

    /// The settings window shows states that also change elsewhere.
    fn damage_settings(&mut self) {
        if self.window(App::Settings).open {
            self.damage(self.content(App::Settings));
        }
    }

    /// Covers the arrow and the resize shape around its hot spot.
    fn cursor_area(&self) -> Rect {
        let reach = self.look.u(12);
        rect(self.pointer.0 - reach, self.pointer.1 - reach, self.look.u(36), self.look.u(38))
    }

    // --- Window management ----------------------------------------------

    pub fn open(&mut self, app: App) {
        if !self.window(app).open {
            if let Some(before) = self.front() {
                self.damage_window(before);
            }
            let about = app.about();
            let work = self.work_area();
            let (w, h) = (self.look.u(about.size.0), self.look.u(about.size.1));
            let (w, h) = ((w + 2).min(work.w), (h + self.title_height() + 1).min(work.h));
            // Cascade new windows so each title stays reachable.
            let step = self.look.u(28) * (self.count as i32 % 5);
            let area = work.middle(w, h).shift(step - self.look.u(20), step - self.look.u(24));
            let x = limit(area.x, 0, (work.right() - w).max(0));
            let y = limit(area.y, 0, (work.bottom() - h).max(0));
            *self.slot(app) = Window { open: true, area: rect(x, y, w, h), saved: rect(x, y, w, h), ..CLOSED };
            if let Some(slot) = self.order.get_mut(self.count) {
                *slot = app;
                self.count += 1;
            }
            self.apps.opened(app);
            if app == App::Terminal {
                self.fit_terminal();
            }
            self.damage(self.bar());
            sys::log(Text::from("open ").push(about.name).as_str());
        }
        self.activate(app);
    }

    fn activate(&mut self, app: App) {
        if let Some(before) = self.front() {
            self.damage_window(before);
        }
        self.slot(app).hidden = false;
        let Some(at) = self.order.iter().take(self.count).position(|&a| a == app) else {
            return;
        };
        for i in at..self.count.saturating_sub(1) {
            if let Some(next) = self.order.get(i + 1).copied() {
                if let Some(slot) = self.order.get_mut(i) {
                    *slot = next;
                }
            }
        }
        if let Some(slot) = self.order.get_mut(self.count.saturating_sub(1)) {
            *slot = app;
        }
        self.leave_icons();
        self.shared.refresh();
        self.damage_window(app);
        self.damage(self.bar());
    }

    fn leave_icons(&mut self) {
        if core::mem::take(&mut self.icon_focus) {
            self.damage(self.icon_area(self.selected_icon));
        }
    }

    fn close(&mut self, app: App) {
        if !self.window(app).open || !self.apps.may_close(app) {
            self.damage_window(app);
            return;
        }
        self.damage_window(app);
        if let Some(shown) = self.preview_for.take() {
            self.damage(self.preview_area(shown).grow(26));
        }
        *self.slot(app) = CLOSED;
        let mut kept = 0;
        for i in 0..self.count {
            if let Some(other) = self.order.get(i).copied().filter(|&a| a != app) {
                if let Some(slot) = self.order.get_mut(kept) {
                    *slot = other;
                }
                kept += 1;
            }
        }
        self.count = kept;
        if let Some(next) = self.front() {
            self.damage_window(next);
        }
        self.damage(self.bar());
        sys::log(Text::from("close ").push(app.about().name).as_str());
    }

    fn minimize(&mut self, app: App) {
        self.damage_window(app);
        self.slot(app).hidden = true;
        // Hidden windows go to the back so focus moves to the next visible one.
        if let Some(at) = self.order.iter().take(self.count).position(|&a| a == app) {
            for i in (1..=at).rev() {
                if let Some(before) = self.order.get(i - 1).copied() {
                    if let Some(slot) = self.order.get_mut(i) {
                        *slot = before;
                    }
                }
            }
            self.order[0] = app;
        }
        if let Some(next) = self.front() {
            self.damage_window(next);
        }
        self.damage(self.bar());
    }

    fn place(&mut self, app: App, fit: Fit) {
        self.damage_window(app);
        let work = self.work_area();
        let window = self.slot(app);
        if window.fit == Fit::Free {
            window.saved = window.area;
        }
        window.fit = fit;
        window.area = match fit {
            Fit::Free => window.saved,
            Fit::Full => work,
            Fit::Left => rect(work.x, work.y, work.w / 2, work.h),
            Fit::Right => rect(work.x + work.w / 2, work.y, work.w - work.w / 2, work.h),
        };
        self.refit(app);
    }

    /// Keep a window usable after a move, resize or scale change.
    fn refit(&mut self, app: App) {
        let work = self.work_area();
        let least = app.about().least;
        let (w, h) = (self.look.u(least.0).min(work.w), (self.look.u(least.1) + self.title_height()).min(work.h));
        let window = self.slot(app);
        window.area = match window.fit {
            Fit::Full => work,
            Fit::Left => rect(work.x, work.y, (work.w / 2).max(w), work.h),
            Fit::Right => {
                let half = (work.w - work.w / 2).max(w);
                rect(work.right() - half, work.y, half, work.h)
            }
            Fit::Free => {
                let a = window.area;
                let (w, h) = (limit(a.w, w, work.w), limit(a.h, h, work.h));
                // The title bar must stay on screen.
                rect(limit(a.x, 80 - w, work.right() - 80), limit(a.y, 0, (work.bottom() - 40).max(0)), w, h)
            }
        };
        if app == App::Terminal {
            self.fit_terminal();
        }
        self.damage_window(app);
    }

    fn fit_terminal(&mut self) {
        let area = self.content(App::Terminal);
        self.apps.terminal.resize(&self.look, area);
    }

    fn show_desktop(&mut self) {
        if self.front().is_some() {
            while let Some(app) = self.front() {
                self.minimize(app);
            }
        } else {
            for i in 0..self.count {
                if let Some(&app) = self.order.get(i) {
                    self.slot(app).hidden = false;
                }
            }
        }
        self.damage_all();
    }

    fn set_overlay(&mut self, overlay: Overlay) {
        let area = |desk: &Self, which: Overlay| match which {
            Overlay::None => Rect::EMPTY,
            Overlay::Menu => desk.menu_area().grow(26),
            Overlay::Switcher(_) => desk.switcher_area().grow(26),
            Overlay::Power => desk.screen(),
            Overlay::Context(x, y) => desk.context_area(x, y).grow(26),
        };
        self.damage(area(self, self.overlay));
        self.overlay = overlay;
        self.damage(area(self, overlay));
        self.damage(self.start_area());
    }

    fn ask_power(&mut self) {
        self.menu_mem = Memory { focus: 1, keys: true, ..CLOSED.mem };
        self.set_overlay(Overlay::Power);
    }

    fn open_menu(&mut self) {
        self.menu_query = Editor::new(24);
        self.menu_choice = 0;
        self.menu_mem = Memory { focus: 1, ..CLOSED.mem };
        self.set_overlay(if self.overlay == Overlay::Menu { Overlay::None } else { Overlay::Menu });
    }

    /// Search results, best first: name starts, then name, then description.
    fn matches(&self) -> ([App; APP_COUNT], usize) {
        let query = self.menu_query.text.as_str();
        let rank = |about: &About| {
            let start = about.name.as_bytes().get(..query.len()).unwrap_or_default();
            if start.eq_ignore_ascii_case(query.as_bytes()) {
                0
            } else if holds(about.name, query) {
                1
            } else if holds(about.hint, query) {
                2
            } else {
                3
            }
        };
        let mut list = [App::Files; APP_COUNT];
        let mut used = 0;
        for level in 0..3 {
            for about in APPS.iter().filter(|about| rank(about) == level) {
                if let Some(slot) = list.get_mut(used) {
                    *slot = about.app;
                    used += 1;
                }
            }
        }
        (list, used)
    }

    // --- Requests from applications -------------------------------------

    fn serve(&mut self, layers: &mut Layers) {
        while let Some(request) = self.shared.take() {
            match request {
                Request::None => {}
                Request::Open(app) => self.open(app),
                Request::Close(app) => self.close(app),
                Request::Edit(path) => {
                    self.open(App::Notes);
                    self.apps.notes.load(path, &mut self.shared);
                    self.settle(App::Notes);
                    self.damage_window(App::Notes);
                }
                Request::Compose(folder) => {
                    self.open(App::Notes);
                    self.apps.notes.compose(folder);
                    self.settle(App::Notes);
                    self.damage_window(App::Notes);
                }
                Request::Show(path) => {
                    self.open(App::Files);
                    self.apps.files.show(path);
                    self.settle(App::Files);
                    self.damage_window(App::Files);
                }
                Request::Plan(name) => {
                    self.open(App::Machines);
                    self.apps.machines.show(name);
                }
                Request::Run(path) => {
                    self.open(App::Terminal);
                    for byte in b"run " {
                        sys::send_key(*byte as u32);
                    }
                    for letter in crate::typeface::text_of(path.as_bytes()).chars() {
                        // The shell gives these a meaning of their own.
                        if matches!(letter, ' ' | '"' | '\'' | '\\' | '*' | '?' | '|' | '<' | '>' | '~') {
                            sys::send_key(b'\\' as u32);
                        }
                        let mut bytes = [0; 4];
                        letter.encode_utf8(&mut bytes);
                        sys::send_key(u32::from_le_bytes(bytes));
                    }
                    sys::send_key(13);
                }
                Request::Command(line) => {
                    self.open(App::Terminal);
                    for byte in line.bytes() {
                        sys::send_key(byte as u32);
                    }
                }
                Request::Toast(text, tone) => {
                    self.damage(self.toast_area().grow(26));
                    self.toast = Some((text, tone, self.ticks + SECOND * 5));
                    self.damage(self.toast_area().grow(26));
                }
                Request::Restyle => self.restyle(layers),
                Request::Background => {
                    let settings = &mut self.shared.settings;
                    let at = ORDER.iter().position(|&n| n == settings.wallpaper).unwrap_or(0);
                    settings.wallpaper = ORDER.get(at + 1).copied().unwrap_or(DEFAULT);
                    let name = wallpaper::NAMES.get(settings.wallpaper).copied().unwrap_or("");
                    self.shared.toast(Tone::Good, &["Background: ", name, ". Settings can keep it."]);
                    self.restyle(layers);
                }
                Request::Repaint => self.damage_all(),
                Request::Layout(index) => {
                    sys::layout(index);
                    self.shared.info.layout = index as u32;
                    self.damage(self.bar());
                }
                Request::Power => self.ask_power(),
                Request::Console => sys::exit(abi::TO_CONSOLE),
            }
        }
    }

    // --- Input -----------------------------------------------------------

    pub fn event(&mut self, event: u64, layers: &mut Layers) {
        self.ticks = sys::ticks();
        match event & 255 {
            abi::KEY_DOWN | abi::KEY_UP => match self.keyboard.feed(event) {
                Change::Press(press) => self.press(press),
                Change::Release(key) => self.release(key),
                Change::Nothing => {}
            },
            abi::POINTER | abi::POINTER_AT => {
                let (a, b) = ((event >> 32) as u16, (event >> 48) as u16);
                let old = self.cursor_area();
                if event & 255 == abi::POINTER_AT {
                    // Each pixel owns an equal share of the device's range.
                    let place = |v: u16, size: i32| (v as i64 * size as i64 / 65535).min(size as i64 - 1) as i32;
                    self.pointer = (place(a, self.size.0), place(b, self.size.1));
                } else {
                    self.nudge(a as i16 as f32, b as i16 as f32);
                }
                if self.cursor_area() != old {
                    self.damage(old);
                    self.damage(self.cursor_area());
                    self.moved();
                }
                let mut buttons = (event >> 8) as u8;
                if self.shared.settings.swap {
                    buttons = buttons & 4 | (buttons & 1) << 1 | (buttons & 2) >> 1;
                }
                let changed = buttons ^ self.buttons;
                self.buttons = buttons;
                if changed & 1 != 0 {
                    if buttons & 1 != 0 { self.click() } else { self.lift() }
                }
                if changed & 2 != 0 && buttons & 2 != 0 {
                    self.context();
                }
                let wheel = (event >> 16) as i8 as i32;
                if wheel != 0 {
                    // The device reports movement toward the user as positive.
                    if let Some(app) = self.window_at(self.pointer.0, self.pointer.1) {
                        self.deliver(app, Input::Wheel(-wheel));
                    }
                }
            }
            abi::OPEN => {
                if let Some(path) = sys::opened() {
                    self.shared.refresh();
                    let mut request = abi::Request { path, ..abi::NO_REQUEST };
                    let folder = sys::tree(abi::STAT, &mut request, &mut []) == abi::OK && request.kind == abi::DIRECTORY;
                    self.shared.ask(if folder { Request::Show(path) } else { Request::Edit(path) });
                }
            }
            _ => {}
        }
        self.serve(layers);
    }

    /// Relative motion with gentle acceleration for fast sweeps.
    fn nudge(&mut self, dx: f32, dy: f32) {
        let speed = sqrt(dx * dx + dy * dy);
        let boost = 1.0 + unit((speed - 10.0) / 40.0) * 1.2;
        let gain = self.shared.settings.speed as f32 / 5.0 * boost;
        self.rest = (self.rest.0 + dx * gain, self.rest.1 + dy * gain);
        let (x, y) = (self.rest.0 as i32, self.rest.1 as i32);
        self.rest = (self.rest.0 - x as f32, self.rest.1 - y as f32);
        self.pointer = (
            limit(self.pointer.0 + x, 0, self.size.0 - 1),
            limit(self.pointer.1 + y, 0, self.size.1 - 1),
        );
    }

    fn spot(&self) -> Spot {
        let (x, y) = self.pointer;
        let over = match self.overlay {
            Overlay::None => false,
            Overlay::Menu => self.menu_area().has(x, y),
            Overlay::Context(cx, cy) => self.context_area(cx, cy).has(x, y),
            Overlay::Switcher(_) | Overlay::Power => true,
        };
        if over {
            return Spot::Overlay;
        }
        if self.bar().has(x, y) {
            if self.start_area().has(x, y) {
                return Spot::Start;
            }
            if self.show_area().has(x, y) {
                return Spot::ShowDesktop;
            }
            if self.clock_area().has(x, y) {
                return Spot::Clock;
            }
            let (tasks, used) = self.tasks();
            for (i, &app) in tasks.iter().take(used).enumerate() {
                if self.task_area(i).has(x, y) {
                    return Spot::Task(app);
                }
            }
            return Spot::Bar;
        }
        if let Some(app) = self.window_at(x, y) {
            let window = self.window(app);
            let area = window.area;
            for (i, control) in self.controls(app).into_iter().enumerate() {
                if control.has(x, y) && y > area.y + 3 {
                    return Spot::Control(app, i);
                }
            }
            if window.fit == Fit::Free {
                let near = 5;
                let mut edges = 0;
                if x < area.x + near { edges |= LEFT }
                if x >= area.right() - near { edges |= RIGHT }
                if y < area.y + near { edges |= TOP }
                if y >= area.bottom() - near { edges |= BOTTOM }
                // Corners reach further along each side.
                let far = 16;
                if edges & (TOP | BOTTOM) != 0 {
                    if x < area.x + far { edges |= LEFT }
                    if x >= area.right() - far { edges |= RIGHT }
                }
                if edges & (LEFT | RIGHT) != 0 {
                    if y < area.y + far { edges |= TOP }
                    if y >= area.bottom() - far { edges |= BOTTOM }
                }
                if edges != 0 {
                    return Spot::Edge(app, edges);
                }
            }
            return if y < area.y + self.title_height() { Spot::Title(app) } else { Spot::Content(app) };
        }
        if self.shared.settings.icons {
            for i in 0..APPS.len() {
                if self.icon_area(i).has(x, y) {
                    return Spot::Icon(i);
                }
            }
        }
        Spot::Nothing
    }

    fn damage_spot(&mut self, spot: Spot) {
        match spot {
            Spot::Icon(i) => self.damage(self.icon_area(i)),
            Spot::Start | Spot::Task(_) | Spot::ShowDesktop | Spot::Clock => self.damage(self.bar()),
            Spot::Control(app, i) => {
                if let Some(&area) = self.controls(app).get(i) {
                    self.damage(area);
                }
            }
            _ => {}
        }
    }

    fn moved(&mut self) {
        let (x, y) = self.pointer;
        match self.drag {
            Drag::Move { app, dx, dy, moved, x: from_x, y: from_y } => {
                if !moved && (x - from_x).abs() < 5 && (y - from_y).abs() < 5 {
                    return;
                }
                self.damage_window(app);
                let title = self.title_height();
                let work = self.work_area();
                let window = self.slot(app);
                let mut grab = dx;
                if window.fit != Fit::Free {
                    // Pull a snapped window loose under the pointer.
                    grab = dx * window.saved.w / window.area.w.max(1);
                    window.fit = Fit::Free;
                    window.area = window.saved;
                }
                window.area.x = x - grab;
                window.area.y = limit(y - dy, 0, (work.bottom() - title).max(0));
                self.drag = Drag::Move { app, dx: grab, dy, moved: true, x: from_x, y: from_y };
                self.damage_window(app);
                let edge = if y <= 1 { Fit::Full } else if x <= 1 { Fit::Left } else if x >= self.size.0 - 2 { Fit::Right } else { Fit::Free };
                if edge != self.snap {
                    self.snap = edge;
                    self.damage_all();
                }
                if app == App::Terminal {
                    self.fit_terminal();
                }
            }
            Drag::Size { app, edges, from, x: from_x, y: from_y } => {
                self.damage_window(app);
                let least = app.about().least;
                let (w, h) = (self.look.u(least.0), self.look.u(least.1) + self.title_height());
                let (dx, dy) = (x - from_x, y - from_y);
                let mut area = from;
                if edges & LEFT != 0 {
                    let shift = dx.min(from.w - w);
                    area.x += shift;
                    area.w -= shift;
                }
                if edges & RIGHT != 0 {
                    area.w = (from.w + dx).max(w);
                }
                if edges & TOP != 0 {
                    let shift = limit(dy, -from.y, from.h - h);
                    area.y += shift;
                    area.h -= shift;
                }
                if edges & BOTTOM != 0 {
                    area.h = (from.h + dy).max(h);
                }
                let window = self.slot(app);
                window.area = area;
                window.saved = area;
                self.refit(app);
            }
            Drag::Content(app) => self.deliver(app, Input::Move),
            Drag::Overlay => self.overlay_input(Input::Move),
            Drag::Press(_) | Drag::None => {
                let spot = self.spot();
                if spot != self.hover {
                    let old = core::mem::replace(&mut self.hover, spot);
                    self.damage(self.cursor_area()); // its shape may change in place
                    self.damage_spot(old);
                    self.damage_spot(spot);
                    if let Spot::Content(app) | Spot::Title(app) = old {
                        // Clear hover marks in a window the pointer left.
                        self.deliver(app, Input::Move);
                    }
                    let preview = if let (Spot::Task(app), Overlay::None) = (spot, self.overlay) { Some(app) } else { None };
                    if preview != self.preview_for {
                        if let Some(app) = self.preview_for {
                            self.damage(self.preview_area(app).grow(26));
                        }
                        self.preview_for = preview;
                        if let Some(app) = preview {
                            if let Some(stamp) = self.previewed.get_mut(app as usize) {
                                *stamp = 0;
                            }
                            self.damage(self.preview_area(app).grow(26));
                        }
                    }
                }
                match spot {
                    Spot::Content(app) => self.deliver(app, Input::Move),
                    Spot::Overlay => self.overlay_input(Input::Move),
                    _ => {}
                }
            }
        }
    }

    fn click(&mut self) {
        let (x, y) = self.pointer;
        let (when, lx, ly) = self.last_click;
        let double = self.ticks < when + SECOND * 45 / 100 && (x - lx).abs() < 6 && (y - ly).abs() < 6;
        // A third click starts over instead of counting as another double.
        self.last_click = if double { (0, -100, -100) } else { (self.ticks, x, y) };
        let spot = self.spot();
        if self.preview_for.take().is_some() {
            self.damage_all();
        }
        if spot == Spot::Overlay {
            self.drag = Drag::Overlay;
            return self.overlay_input(Input::Press { double });
        }
        if self.overlay != Overlay::None {
            let reopen = self.overlay == Overlay::Menu && spot == Spot::Start;
            self.set_overlay(Overlay::None);
            if reopen {
                return;
            }
        }
        match spot {
            Spot::Title(app) if double => {
                self.activate(app);
                let next = if self.window(app).fit == Fit::Full { Fit::Free } else { Fit::Full };
                self.place(app, next);
            }
            Spot::Title(app) => {
                self.activate(app);
                let area = self.window(app).area;
                self.drag = Drag::Move { app, dx: x - area.x, dy: y - area.y, moved: false, x, y };
            }
            Spot::Edge(app, edges) => {
                self.activate(app);
                self.drag = Drag::Size { app, edges, from: self.window(app).area, x, y };
            }
            Spot::Content(app) => {
                if self.front() != Some(app) {
                    self.activate(app);
                }
                self.drag = Drag::Content(app);
                self.deliver(app, Input::Press { double });
            }
            Spot::Icon(i) => {
                if self.icon_focus {
                    self.damage(self.icon_area(self.selected_icon));
                }
                self.selected_icon = i;
                self.icon_focus = true;
                self.damage_spot(spot);
                if double {
                    if let Some(about) = APPS.get(i) {
                        self.open(about.app);
                    }
                }
            }
            Spot::Nothing => {
                self.leave_icons();
            }
            _ => {
                if let Spot::Control(app, _) = spot {
                    self.activate(app);
                }
                self.drag = Drag::Press(spot);
                self.damage_spot(spot);
            }
        }
    }

    fn lift(&mut self) {
        let drag = core::mem::replace(&mut self.drag, Drag::None);
        match drag {
            Drag::Move { app, moved, .. } => {
                let snap = core::mem::replace(&mut self.snap, Fit::Free);
                if moved && snap != Fit::Free {
                    self.place(app, snap);
                    self.damage_all();
                }
            }
            Drag::Content(app) => self.deliver(app, Input::Release),
            Drag::Overlay => self.overlay_input(Input::Release),
            Drag::Press(spot) => {
                self.damage_spot(spot);
                if spot != self.spot() {
                    return;
                }
                match spot {
                    Spot::Start => self.open_menu(),
                    Spot::Task(app) => {
                        if self.front() == Some(app) {
                            self.minimize(app);
                        } else if self.window(app).open {
                            self.activate(app);
                        } else {
                            self.open(app);
                        }
                    }
                    Spot::ShowDesktop => self.show_desktop(),
                    Spot::Clock => {
                        self.shared.settings.seconds = !self.shared.settings.seconds;
                        self.damage(self.bar());
                        self.damage_settings();
                    }
                    Spot::Control(app, 0) => self.minimize(app),
                    Spot::Control(app, 1) => {
                        let next = if self.window(app).fit == Fit::Full { Fit::Free } else { Fit::Full };
                        self.place(app, next);
                    }
                    Spot::Control(app, _) => self.close(app),
                    _ => {}
                }
            }
            _ => {}
        }
        // The pointer may rest on something new after a window moved away.
        self.moved();
    }

    fn context(&mut self) {
        match self.spot() {
            Spot::Nothing | Spot::Icon(_) => {
                self.menu_mem = CLOSED.mem;
                self.menu_choice = CONTEXT.len();
                self.set_overlay(Overlay::Context(self.pointer.0, self.pointer.1));
            }
            Spot::Content(app) => {
                self.activate(app);
                self.deliver(app, Input::Context);
            }
            Spot::Overlay => {}
            _ => self.set_overlay(Overlay::None),
        }
    }

    fn release(&mut self, key: Key) {
        if key == Key::Super && matches!(self.overlay, Overlay::None | Overlay::Menu | Overlay::Context(..)) {
            if let Overlay::Context(..) = self.overlay {
                self.set_overlay(Overlay::None);
            }
            self.open_menu();
        } else if let Overlay::Switcher(choice) = self.overlay {
            let picked = self.order.get(self.count.wrapping_sub(1 + choice)).copied();
            self.set_overlay(Overlay::None);
            if let Some(app) = picked.filter(|_| choice < self.count) {
                self.activate(app);
            }
        }
    }

    fn press(&mut self, press: Press) {
        // Window keys come first so no application can trap the user.
        if press.mods.alt && press.key == Key::Tab {
            if self.count == 0 {
                return;
            }
            let next = match self.overlay {
                Overlay::Switcher(i) if press.mods.shift => (i + self.count - 1) % self.count.max(1),
                Overlay::Switcher(i) => (i + 1) % self.count.max(1),
                _ => {
                    self.previewed = [0; APP_COUNT];
                    1 % self.count.max(1)
                }
            };
            return self.set_overlay(Overlay::Switcher(next));
        }
        if press.mods.alt && press.key == Key::F(4) {
            return match self.front() {
                Some(app) => self.close(app),
                None => self.ask_power(),
            };
        }
        if press.mods.ctrl && press.key == Key::Escape {
            if press.mods.shift {
                return self.open(App::Monitor);
            }
            return self.open_menu();
        }
        if press.mods.logo {
            match (press.key, press.letter) {
                (Key::Left, _) => self.snap_front(Fit::Left),
                (Key::Right, _) => self.snap_front(Fit::Right),
                (Key::Up, _) => self.snap_front(Fit::Full),
                (Key::Down, _) => match self.front() {
                    Some(app) if self.window(app).fit == Fit::Free => self.minimize(app),
                    Some(app) => self.place(app, Fit::Free),
                    None => {}
                },
                (_, b'd') => self.show_desktop(),
                (_, b'e') => self.open(App::Files),
                (_, b't') => self.open(App::Terminal),
                (_, b'n') => self.open(App::Notes),
                (_, b'i') => self.open(App::Settings),
                _ => {}
            }
            return;
        }
        if self.overlay != Overlay::None {
            return self.overlay_key(press);
        }
        if let Some(app) = self.front() {
            return self.deliver(app, Input::Key(press));
        }
        self.icon_key(press);
    }

    fn snap_front(&mut self, fit: Fit) {
        if let Some(app) = self.front() {
            self.place(app, fit);
            self.damage_all();
        }
    }

    fn icon_key(&mut self, press: Press) {
        let last = APPS.len() - 1;
        self.damage(self.icon_area(self.selected_icon));
        match press.key {
            Key::Up | Key::Left => self.selected_icon = self.selected_icon.saturating_sub(self.icon_focus as usize),
            Key::Down | Key::Right => self.selected_icon = (self.selected_icon + self.icon_focus as usize).min(last),
            Key::Enter if self.icon_focus => {
                if let Some(about) = APPS.get(self.selected_icon) {
                    self.open(about.app);
                }
                return;
            }
            Key::Tab => self.selected_icon = (self.selected_icon + self.icon_focus as usize) % APPS.len(),
            _ => return,
        }
        self.icon_focus = true;
        self.damage(self.icon_area(self.selected_icon));
    }

    fn overlay_key(&mut self, press: Press) {
        if press.key == Key::Escape {
            return self.set_overlay(Overlay::None);
        }
        let total = match self.overlay {
            Overlay::Menu => self.matches().1,
            Overlay::Context(..) => CONTEXT.len(),
            _ => 0,
        };
        match press.key {
            Key::Down if total != 0 => self.menu_choice = if self.menu_choice + 1 >= total { 0 } else { self.menu_choice + 1 },
            Key::Up if total != 0 => self.menu_choice = if self.menu_choice == 0 { total - 1 } else { (self.menu_choice - 1).min(total - 1) },
            Key::Enter if self.overlay == Overlay::Menu && self.menu_mem.focus <= 1 => {
                let (list, used) = self.matches();
                if let Some(&app) = list.get(self.menu_choice).filter(|_| self.menu_choice < used) {
                    self.set_overlay(Overlay::None);
                    self.open(app);
                }
                return;
            }
            Key::Enter if matches!(self.overlay, Overlay::Context(..)) => {
                if let Some(&(_, _, request)) = CONTEXT.get(self.menu_choice) {
                    self.set_overlay(Overlay::None);
                    self.shared.ask(request);
                }
                return;
            }
            _ => return self.overlay_input(Input::Key(press)),
        }
        self.set_overlay(self.overlay);
    }

    /// Run the open overlay's code for one input event.
    fn overlay_input(&mut self, input: Input) {
        let mut nothing = [];
        let mut canvas = Canvas::new(&mut nothing, 0, 0);
        self.run_overlay(&mut canvas, input);
        if core::mem::take(&mut self.menu_mem.changed) {
            self.set_overlay(self.overlay);
        }
    }

    /// Send one input event to a window and repaint it if it reacted.
    fn deliver(&mut self, app: App, input: Input) {
        let mut nothing = [];
        let mut canvas = Canvas::new(&mut nothing, 0, 0);
        let area = self.content(app);
        let front = self.front() == Some(app);
        let shown = self.spot() == Spot::Content(app) || self.drag == Drag::Content(app);
        let at = if shown { self.pointer } else { (-10_000, -10_000) };
        let mods = self.keyboard.mods;
        let Self { look, clip, shared, apps, windows, .. } = self;
        let Some(window) = windows.get_mut(app as usize) else { return };
        let mut ui = Ui::new(&mut canvas, look, &mut window.mem, clip, input, at, front);
        ui.mods = mods;
        apps.run(app, &mut ui, shared, area);
        ui.finish();
        if !matches!(input, Input::Move | Input::Wheel(_)) {
            self.settle(app);
        }
        let Some(window) = self.windows.get_mut(app as usize) else { return };
        if core::mem::take(&mut window.mem.changed) {
            // The title of the editor shows unsaved changes.
            let title = if app == App::Notes { self.title_height() } else { 0 };
            self.damage(rect(area.x, area.y - title, area.w, area.h + title));
        }
    }

    /// Lay a window out once without painting. A control that asked for the
    /// focus receives it here, so the next paint shows one focus only. One that
    /// appeared under a pointer at rest, as when a menu closes, counts as hot.
    fn settle(&mut self, app: App) {
        let mut nothing = [];
        let mut canvas = Canvas::new(&mut nothing, 0, 0);
        let (area, front) = (self.content(app), self.front() == Some(app));
        let shown = self.hover == Spot::Content(app) || self.drag == Drag::Content(app);
        let at = if shown { self.pointer } else { (-10_000, -10_000) };
        let Self { look, clip, shared, apps, windows, .. } = self;
        if let Some(window) = windows.get_mut(app as usize).filter(|w| w.open) {
            let mut ui = Ui::new(&mut canvas, look, &mut window.mem, clip, Input::Idle, at, front);
            apps.run(app, &mut ui, shared, area);
            ui.finish();
        }
    }

    // --- Time ------------------------------------------------------------

    /// Console output reached the terminal grid.
    pub fn console_changed(&mut self) {
        if self.apps.terminal.pull() {
            self.fit_terminal();
        }
        if !self.window(App::Terminal).hidden {
            self.damage(self.content(App::Terminal));
        }
        // Commands can change files behind the other windows.
        self.shared.refresh();
    }

    pub fn watching(&self) -> bool {
        self.window(App::Terminal).open
    }

    /// Ticks until something on screen changes by itself.
    pub fn patience(&self) -> u32 {
        if self.damaged != 0 {
            return 0;
        }
        15
    }

    pub fn tick(&mut self) {
        self.ticks = sys::ticks();
        if let Some((_, _, until)) = self.toast {
            if self.ticks >= until {
                self.damage(self.toast_area().grow(26));
                self.toast = None;
            }
        }
        let (cycles, idle, when) = self.sampled;
        if self.ticks >= when + SECOND / 4 {
            let layout = self.shared.info.layout;
            self.shared.info = sys::info();
            let info = self.shared.info;
            if info.layout != layout {
                self.damage(self.bar()); // a layout key was pressed
                self.damage_settings();
            }
            let shown = if self.shared.settings.seconds { info.clock } else { info.clock & !255 };
            if self.shared.settings.wallpaper == HOURLY && self.shared.hour() != self.hour && !self.look.contrast {
                self.shared.ask(Request::Restyle);
            }
            if shown != self.clock_shown {
                self.clock_shown = shown;
                self.damage(self.clock_area());
            }
            if self.ticks >= when + SECOND {
                let total = info.cycles.wrapping_sub(cycles).max(1);
                let rest = info.idle_cycles.wrapping_sub(idle).min(total);
                self.shared.busy = 100 - (rest / (total / 100).max(1)).min(100) as u32;
                push(&mut self.shared.cpu_load, self.shared.busy as u8);
                let used = info.total_frames.saturating_sub(info.free_frames);
                push(&mut self.shared.memory_load, (used * 100 / info.total_frames.max(1)) as u8);
                self.sampled = (info.cycles, info.idle_cycles, self.ticks);
            }
            if self.window(App::Monitor).open && !self.window(App::Monitor).hidden {
                self.damage(self.content(App::Monitor));
            }
        }
        if self.apps.notes.tick(self.ticks, &mut self.shared, self.windows[App::Notes as usize].open) {
            self.damage_window(App::Notes);
        }
        let now = (self.shared.generation, self.shared.info.home);
        if self.listed != now {
            self.listed = now;
            for app in [App::Files, App::Machines, App::Notes] {
                self.damage(self.content(app));
            }
            self.damage_settings();
        }
    }

    // --- Painting --------------------------------------------------------

    /// Repaint every damaged rectangle and show it.
    pub fn flush(&mut self, layers: &mut Layers) {
        self.serve(layers); // the clock can ask for a new wallpaper
        self.prepare_pictures(layers);
        self.prepare_previews(layers);
        let count = core::mem::take(&mut self.damaged);
        for i in 0..count {
            let Some(&area) = self.damage.get(i) else { break };
            self.paint(layers, area);
            sys::present(area);
        }
    }

    fn prepare_previews(&mut self, layers: &mut Layers) {
        let all = matches!(self.overlay, Overlay::Switcher(_));
        for i in 0..self.count {
            let Some(&app) = self.order.get(i) else { break };
            let wanted = all || self.preview_for == Some(app);
            if !wanted || self.previewed.get(app as usize).copied().unwrap_or(1) != 0 {
                continue;
            }
            let (w, h) = self.size;
            let from = self.window(app).area.and(self.screen());
            // Fit inside the tile and keep the window's proportions.
            let room = if all { (self.switch_tile().0 - self.look.u(24), self.switch_tile().1 - self.look.u(52)) } else { (self.look.u(220), self.look.u(140)) };
            let room = (room.0.min(PREVIEW.0), room.1.min(PREVIEW.1));
            let scale = (room.0 as f32 / from.w.max(1) as f32).min(room.1 as f32 / from.h.max(1) as f32);
            let size = (((from.w as f32 * scale) as i32).max(1), ((from.h as f32 * scale) as i32).max(1));
            let mut canvas = Canvas::new(layers.work, w, h);
            canvas.clip = from;
            self.paint_window(&mut canvas, layers.frosted, app, false);
            let start = app as usize * (PREVIEW.0 * PREVIEW.1) as usize;
            if let Some(out) = layers.previews.get_mut(start..start + (size.0 * size.1) as usize) {
                Canvas::new(out, size.0, size.1).thumbnail(rect(0, 0, size.0, size.1), layers.work, w, from);
            }
            if let (Some(stamp), Some(slot)) = (self.previewed.get_mut(app as usize), self.preview_size.get_mut(app as usize)) {
                *stamp = 1;
                *slot = size;
            }
            if !all {
                self.damage(self.preview_area(app).grow(26));
            }
        }
    }

    fn paint(&mut self, layers: &mut Layers, clip: Rect) {
        let (w, h) = self.size;
        let mut canvas = Canvas::new(layers.screen, w, h);
        canvas.clip = clip;
        let g = &mut canvas;
        // Skip everything below an opaque window that covers the damage.
        let mut bottom = None;
        for i in (0..self.count).rev() {
            if let Some(&app) = self.order.get(i) {
                let mut solid = self.window(app).area;
                solid.cut_top(self.look.u(10));
                if !self.window(app).hidden && solid.shrink(1).covers(clip) {
                    bottom = Some(i);
                    break;
                }
            }
        }
        if bottom.is_none() {
            g.copy(clip, layers.wallpaper, w);
            self.paint_icons(g);
        }
        let front = self.front();
        for i in bottom.unwrap_or(0)..self.count {
            if let Some(&app) = self.order.get(i) {
                let window = self.window(app);
                if !window.hidden && !window.area.grow(26).and(clip).is_empty() {
                    if window.fit != Fit::Full && !self.look.contrast {
                        let (spread, depth) = if front == Some(app) { (24, 170) } else { (14, 110) };
                        g.shadow(window.area.shift(0, 4), spread, depth, 0);
                    }
                    self.paint_window(g, layers.frosted, app, front == Some(app));
                }
            }
        }
        if self.snap != Fit::Free {
            let work = self.work_area();
            let area = match self.snap {
                Fit::Left => rect(work.x, work.y, work.w / 2, work.h),
                Fit::Right => rect(work.x + work.w / 2, work.y, work.w - work.w / 2, work.h),
                _ => work,
            };
            g.fill(area.shrink(8), rgba(self.look.c.accent, 56));
            g.outline(area.shrink(8), 8, self.look.c.accent);
        }
        if !self.bar().and(clip).is_empty() {
            self.paint_bar(g, layers.frosted);
        }
        if let (Some(app), Overlay::None) = (self.preview_for, self.overlay) {
            self.paint_preview(g, layers.previews, app);
        }
        self.paint_toast(g);
        self.paint_overlay(g, layers.frosted, layers.previews);
        self.paint_cursor(g);
    }

    fn paint_icons(&mut self, g: &mut Canvas) {
        if !self.shared.settings.icons {
            return;
        }
        let look = &self.look;
        for (i, about) in APPS.iter().enumerate() {
            let area = self.icon_area(i);
            if area.and(g.clip).is_empty() {
                continue;
            }
            let chosen = self.icon_focus && self.selected_icon == i;
            if chosen || self.hover == Spot::Icon(i) {
                g.plate(area, look.u(8), rgba(0xffffff, if chosen { 26 } else { 16 }));
                if chosen {
                    g.outline(area, look.u(8), rgba(look.c.focus, 150));
                }
            }
            let size = look.u(48);
            icons::draw(g, about.icon, rect(area.x + (area.w - size) / 2, area.y + look.u(7), size, size), look.c.text);
            let label = rect(area.x + 2, area.y + size + look.u(12), area.w - 4, look.small.height);
            for (dx, dy) in [(1, 1), (0, 1), (1, 0)] {
                look.small.label(g, &look.ink, label.shift(dx, dy), about.name, rgb(0), Align::Center);
            }
            look.small.label(g, &look.ink, label, about.name, look.c.text, Align::Center);
        }
    }

    fn paint_window(&mut self, g: &mut Canvas, frosted: &[u32], app: App, front: bool) {
        let window = self.window(app);
        let area = window.area;
        let title_h = self.title_height();
        let content = self.content(app);
        let controls = self.controls(app);
        let look = &self.look;
        let c = look.c;
        let saved = g.clip;
        let mut title = area;
        let title = title.cut_top(title_h);
        let radius = if window.fit == Fit::Free { look.u(7) } else { 0 };
        if !title.and(saved).is_empty() {
            g.glass_top(title, radius, frosted, if front { c.glass } else { c.glass_idle });
        }
        // One quiet line all around, a little brighter on the front window.
        let edge = if front { rgb(0x45414b) } else { c.line };
        let edge = if look.contrast { c.line } else { edge };
        g.clip = saved.and(title);
        g.outline(rect(area.x, area.y, area.w, area.h + radius), radius, edge);
        g.clip = saved;
        g.fill(rect(area.x, title.bottom(), 1, area.h - title_h), edge);
        g.fill(rect(area.right() - 1, title.bottom(), 1, area.h - title_h), edge);
        g.fill(rect(area.x, area.bottom() - 1, area.w, 1), edge);
        if !title.and(saved).is_empty() {
            let about = app.about();
            let size = look.u(20);
            icons::draw(g, about.icon, rect(area.x + look.u(10), area.y + (title_h - size) / 2, size, size), c.text);
            let room = rect(area.x + look.u(38), area.y, area.w - look.u(38) - look.u(140), title_h);
            let mut name = Text::from(about.name);
            self.apps.caption(app, &mut name);
            look.bold.label(g, &look.ink, room, name.as_str(), if front { c.text } else { c.muted }, Align::Left);
            for (i, control) in controls.into_iter().enumerate() {
                let spot = Spot::Control(app, i);
                let hot = self.hover == spot && matches!(self.drag, Drag::None | Drag::Press(_));
                if hot {
                    let color = if i == 2 { c.accent } else { rgba(0xffffff, 36) };
                    g.fill(rect(control.x, control.y, control.w - (i == 2 && radius != 0) as i32 * 2, control.h), if look.contrast { c.hover } else { color });
                }
                let icon = [Icon::Minimize, if window.fit == Fit::Full { Icon::Restore } else { Icon::Maximize }, Icon::Close][i.min(2)];
                let size = look.u(16);
                icons::draw(g, icon, control.middle(size, size), if front || hot { c.text } else { c.muted });
            }
        }
        if !content.and(saved).is_empty() {
            g.clip = saved.and(content);
            g.fill(content, c.base);
            let shown = self.hover == Spot::Content(app) || self.drag == Drag::Content(app);
            let at = if shown { self.pointer } else { (-10_000, -10_000) };
            let mods = self.keyboard.mods;
            let Self { look, clip, shared, apps, windows, .. } = self;
            if let Some(window) = windows.get_mut(app as usize) {
                let mut ui = Ui::new(g, look, &mut window.mem, clip, Input::Paint, at, front);
                ui.mods = mods;
                apps.run(app, &mut ui, shared, content);
            }
            g.clip = saved;
        }
    }

    fn paint_bar(&mut self, g: &mut Canvas, frosted: &[u32]) {
        let bar = self.bar();
        let look = &self.look;
        let c = look.c;
        g.glass(bar, frosted, self.size.0, if look.contrast { rgb(0) } else { rgba(0x0c0b0e, 238) });
        g.fill(rect(bar.x, bar.y, bar.w, 1), if look.contrast { c.line } else { rgb(0x211f25) });
        let start = self.start_area();
        let lit = self.hover == Spot::Start || self.overlay == Overlay::Menu;
        let (x, y) = start.center();
        let r = look.u(18) as f32;
        if lit {
            g.disc(x as f32, y as f32, r + 3.0, rgba(0xffffff, 26));
        }
        icons::emblem(g, (x as f32, y as f32), r);
        let front = self.front();
        let (tasks, used) = self.tasks();
        for (i, &app) in tasks.iter().take(used).enumerate() {
            let area = self.task_area(i);
            let window = self.window(app);
            let hot = self.hover == Spot::Task(app);
            let inner = rect(area.x + 2, area.y + look.u(4), area.w - 4, area.h - look.u(8));
            if front == Some(app) {
                g.plate(inner, look.u(6), if look.contrast { c.select } else { rgba(0xffffff, 26) });
            } else if hot {
                g.plate(inner, look.u(6), rgba(0xffffff, 16));
            }
            let size = look.u(30);
            let lift = if window.open { look.u(2) } else { 0 };
            icons::draw(g, app.about().icon, inner.middle(size, size).shift(0, -lift), c.text);
            if window.open {
                let w = if front == Some(app) { look.u(22) } else { look.u(8) };
                g.plate(rect(area.x + (area.w - w) / 2, area.bottom() - look.u(5), w, look.u(3)), 1, if front == Some(app) { c.accent } else { c.muted });
            }
        }
        // Clock, keyboard layout and session badge from the right edge.
        let clock = self.clock_area();
        if self.hover == Spot::Clock {
            g.fill(clock, rgba(0xffffff, 22));
        }
        let now = self.shared.info.clock.to_le_bytes();
        let year = (self.shared.info.clock >> 40) & 0xffff;
        let mut time = Text::EMPTY;
        let mut date = Text::EMPTY;
        if self.shared.info.clock == 0 {
            time.push("--:--");
            date.push("No clock");
        } else {
            time.two(now[2] as u64).push(":").two(now[1] as u64);
            if self.shared.settings.seconds {
                time.push(":").two(now[0] as u64);
            }
            const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
            let month = MONTHS.get((now[4] as usize).wrapping_sub(1)).copied().unwrap_or("");
            date.number(now[3] as u64).push(" ").push(month).push(" ").number(year);
        }
        if self.shared.info.clock != 0 && !look.contrast {
            // The moon of this night stands beside the time.
            let (x, y, r) = ((clock.x + look.u(17)) as f32, (clock.y + clock.h / 2) as f32, look.u(7) as f32);
            let age = moon(self.shared.info.clock);
            g.disc(x, y, r, rgb(0x29262d));
            let (angle, lit) = if age < 0.5 { (0.0, age * 2.0) } else { (3.14159, (1.0 - age) * 2.0) };
            crate::sky::crescent(g, (x, y), r, angle, lit, c.gold);
        }
        let half = clock.h / 2;
        let words = rect(clock.x + look.u(28), clock.y, clock.w - look.u(28), clock.h);
        look.bold.label(g, &look.ink, rect(words.x, words.y + look.u(4), words.w, half - look.u(2)), time.as_str(), c.text, Align::Center);
        look.small.label(g, &look.ink, rect(words.x, words.y + half - look.u(1), words.w, half - look.u(2)), date.as_str(), c.muted, Align::Center);
        let layout = ["US", "UK", "DV", "GR", "KO"].get(self.shared.info.layout as usize).copied().unwrap_or("??");
        let mut x = clock.x - look.u(44);
        look.bold.label(g, &look.ink, rect(x, bar.y, look.u(40), bar.h), layout, c.muted, Align::Center);
        if self.shared.info.live != 0 && x > self.task_area(used).x + look.u(92) {
            x -= look.u(86);
            let badge = rect(x, bar.y + (bar.h - look.u(24)) / 2, look.u(80), look.u(24));
            g.outline(badge, badge.h / 2, c.line);
            look.small.label(g, &look.ink, badge, "LIVE  RAM", c.muted, Align::Center);
        }
        let show = self.show_area();
        g.fill(rect(show.x, show.y + look.u(8), 1, show.h - look.u(16)), rgba(0xffffff, 60));
        if self.hover == Spot::ShowDesktop {
            g.fill(show, rgba(0xffffff, 46));
        }
    }

    fn paint_preview(&self, g: &mut Canvas, previews: &[u32], app: App) {
        let look = &self.look;
        let area = self.preview_area(app);
        g.shadow(area, 14, 140, 0);
        g.plate(area, look.u(8), look.c.side);
        g.outline(area, look.u(8), look.c.line);
        let mut inner = area.shrink(look.u(8));
        let label = inner.cut_top(look.u(16));
        look.bold.label(g, &look.ink, label, app.about().name, look.c.text, if self.window(app).open { Align::Left } else { Align::Center });
        if self.window(app).open {
            let (w, h) = self.preview_size.get(app as usize).copied().unwrap_or((0, 0));
            let start = app as usize * (PREVIEW.0 * PREVIEW.1) as usize;
            if let Some(px) = previews.get(start..start + (w * h) as usize) {
                g.sprite(area.x + (area.w - w) / 2, area.bottom() - h - look.u(7), sprite_size(px, w, h), 255);
            }
        }
    }

    fn paint_toast(&self, g: &mut Canvas) {
        let Some((text, tone, _)) = &self.toast else { return };
        let area = self.toast_area();
        if area.grow(26).and(g.clip).is_empty() {
            return;
        }
        let look = &self.look;
        let color = match tone {
            Tone::Good => look.c.good,
            Tone::Bad => look.c.accent,
        };
        g.shadow(area, 16, 150, 0);
        g.plate(area, look.u(8), look.c.side);
        g.outline(area, look.u(8), look.c.line);
        g.plate(rect(area.x + look.u(8), area.y + look.u(10), look.u(4), area.h - look.u(20)), 2, color);
        let icon = if *tone == Tone::Good { Icon::Check } else { Icon::Info };
        let size = look.u(22);
        icons::draw(g, icon, rect(area.x + look.u(22), area.y + (area.h - size) / 2, size, size), color);
        let (mut mem, mut clip) = (CLOSED.mem, Clip::new());
        let mut ui = Ui::new(g, look, &mut mem, &mut clip, Input::Paint, (-1, -1), false);
        let mut room = area.shrink(look.u(10));
        room.cut_left(look.u(46));
        let lines = if look.body.width(text.as_str()) > room.w { 2 } else { 1 };
        let block = lines * look.body.height;
        ui.paragraph(rect(room.x, room.y + (room.h - block) / 2, room.w, block), text.as_str(), look.c.text);
    }

    fn paint_overlay(&mut self, g: &mut Canvas, frosted: &[u32], previews: &[u32]) {
        let area = match self.overlay {
            Overlay::None => return,
            Overlay::Menu => self.menu_area(),
            Overlay::Context(x, y) => self.context_area(x, y),
            Overlay::Power => self.power_area(),
            Overlay::Switcher(_) => self.switcher_area(),
        };
        if self.overlay == Overlay::Power {
            g.fill(self.screen(), rgba(0x060507, 170));
        }
        if area.grow(26).and(g.clip).is_empty() {
            return;
        }
        let look = &self.look;
        g.shadow(area, 24, 190, 0);
        let radius = look.u(10);
        if look.contrast {
            g.plate(area, radius, look.c.base);
        } else {
            g.glass_round(area, radius, frosted, rgba(0x111014, 246));
        }
        g.outline(area, radius, look.c.line);
        if let Overlay::Switcher(choice) = self.overlay {
            self.paint_switcher(g, previews, choice);
        } else {
            self.run_overlay(g, Input::Paint);
        }
    }

    fn paint_switcher(&self, g: &mut Canvas, previews: &[u32], choice: usize) {
        let look = &self.look;
        let area = self.switcher_area().shrink(look.u(14));
        let (tw, th) = self.switch_tile();
        let columns = self.switch_columns().max(1);
        for i in 0..self.count {
            let Some(&app) = self.order.get(self.count - 1 - i) else { break };
            let tile = rect(area.x + i as i32 % columns * tw, area.y + i as i32 / columns * th, tw, th).shrink(look.u(4));
            if i == choice {
                g.plate(tile, look.u(8), look.c.select);
                g.outline(tile, look.u(8), look.c.accent);
            }
            let mut inner = tile.shrink(look.u(8));
            let mut head = inner.cut_top(look.u(24));
            let size = look.u(20);
            let icon = head.cut_left(size + look.u(6));
            icons::draw(g, app.about().icon, rect(icon.x, icon.y, size, size), look.c.text);
            look.bold.label(g, &look.ink, rect(head.x, head.y, head.w, size), app.about().name, look.c.text, Align::Left);
            let (w, h) = self.preview_size.get(app as usize).copied().unwrap_or((0, 0));
            let start = app as usize * (PREVIEW.0 * PREVIEW.1) as usize;
            if let Some(px) = previews.get(start..start + (w * h) as usize) {
                let spot = inner.middle(w, h);
                g.sprite(spot.x, spot.y, sprite_size(px, w, h), 255);
                g.outline(spot, 0, look.c.line);
            }
        }
    }

    /// Launch menu, desktop menu and power dialog share the widget code.
    fn run_overlay(&mut self, g: &mut Canvas, input: Input) {
        let (menu, context, power) = (self.menu_area(), if let Overlay::Context(x, y) = self.overlay { self.context_area(x, y) } else { Rect::EMPTY }, self.power_area());
        let (list, used) = self.matches();
        let overlay = self.overlay;
        let at = self.pointer;
        let Self { look, clip, shared, menu_query, menu_choice, menu_mem, .. } = self;
        let c = look.c;
        let mut ui = Ui::new(g, look, menu_mem, clip, input, at, true);
        let mut chosen: Option<Request> = None;
        match overlay {
            Overlay::Menu => {
                let mut area = menu.shrink(look.u(14));
                let mut side = area.cut_right(look.u(178));
                side.cut_left(look.u(14));
                let search = area.cut_bottom(look.u(36));
                ui.field(search, menu_query, "Type to search");
                area.cut_bottom(look.u(10));
                // Shorter rows keep every entry visible on small displays.
                let row = look.u(52).min(area.h / APP_COUNT as i32);
                for (i, &app) in list.iter().take(used).enumerate() {
                    let line = area.cut_top(row).shrink(1);
                    let about = app.about();
                    let reply = ui.row(line, i == *menu_choice);
                    if reply.clicked {
                        chosen = Some(Request::Open(app));
                    }
                    if ui.painting() {
                        entry(&mut ui, line, about);
                    }
                }
                if used == 0 {
                    ui.text(area, "No matching application", c.muted, Align::Center);
                }
                // Session column.
                let emblem = if side.h > look.u(330) { side.cut_top(look.u(110)) } else { Rect::EMPTY };
                if ui.painting() && !emblem.is_empty() {
                    let (x, y) = emblem.center();
                    icons::emblem(ui.g, (x as f32, y as f32), look.u(46) as f32);
                }
                ui.styled(&look.title, side.cut_top(look.u(28)), "ms5linux", c.text, Align::Center);
                let session = if shared.info.live != 0 { "Live session" } else { "Installed system" };
                ui.styled(&look.small, side.cut_top(look.u(18)), session, c.muted, Align::Center);
                side.cut_top(look.u(14));
                for (label, icon, request) in [
                    ("New note", Icon::Plus, Request::Compose(None)),
                    ("Browse files", Icon::Search, Request::Open(App::Files)),
                    ("Text console", Icon::Prompt, Request::Console),
                ] {
                    let line = side.cut_top(look.u(38));
                    if ui.button(line.shrink(look.u(2)), Some(icon), label, Kind::Plain, true) {
                        chosen = Some(request);
                    }
                }
                let line = side.cut_bottom(look.u(40));
                if ui.button(line.shrink(look.u(2)), Some(Icon::Power), "Shut down", Kind::Danger, true) {
                    chosen = Some(Request::Power);
                }
                if ui.key().is_some() || matches!(input, Input::Key(_)) {
                    *menu_choice = 0;
                }
            }
            Overlay::Context(..) => {
                let mut area = context.shrink(look.u(6));
                for (i, (label, icon, request)) in CONTEXT.iter().enumerate() {
                    let line = area.cut_top(look.u(36));
                    if ui.row(line, i == *menu_choice).clicked {
                        chosen = Some(*request);
                    }
                    let size = look.u(16);
                    ui.icon(*icon, rect(line.x + look.u(10), line.y + (line.h - size) / 2, size, size), c.muted);
                    ui.text(rect(line.x + look.u(36), line.y, line.w - look.u(40), line.h), label, c.text, Align::Left);
                }
            }
            Overlay::Power => {
                let mut area = power.shrink(look.u(22));
                ui.styled(&look.title, area.cut_top(look.u(32)), "Leave ms5linux?", c.text, Align::Left);
                let warning = if shared.info.live != 0 {
                    "This live session keeps files in RAM only. Shutting down erases them. The text console keeps everything."
                } else {
                    "Saved files are already on disk. Notepad keeps a draft of unsaved text."
                };
                area.cut_top(look.u(4));
                ui.paragraph(area.cut_top(look.u(60)), warning, c.muted);
                let mut line = area.cut_bottom(look.u(36));
                if ui.button(line.cut_right(look.u(112)), Some(Icon::Power), "Shut down", Kind::Primary, true) {
                    sys::log("shut down");
                    sys::exit(abi::POWER_OFF);
                }
                line.cut_right(look.u(10));
                if ui.button(line.cut_right(look.u(132)), Some(Icon::Prompt), "Text console", Kind::Plain, true) {
                    chosen = Some(Request::Console);
                }
                line.cut_right(look.u(10));
                if ui.button(line.cut_right(look.u(92)), None, "Cancel", Kind::Plain, true) {
                    chosen = Some(Request::None);
                }
            }
            _ => {}
        }
        ui.finish();
        if let Some(request) = chosen {
            self.set_overlay(Overlay::None);
            self.shared.ask(request);
        }
    }

    fn paint_cursor(&self, g: &mut Canvas) {
        let area = self.cursor_area();
        if area.and(g.clip).is_empty() {
            return;
        }
        let k = self.look.percent as f32 / 100.0;
        let (x, y) = (self.pointer.0 as f32, self.pointer.1 as f32);
        let edges = match self.drag {
            Drag::Size { edges, .. } => edges,
            _ => if let Spot::Edge(_, edges) = self.hover { edges } else { 0 },
        };
        if edges != 0 {
            // Double arrow along the direction the edge can move.
            let (dx, dy) = match edges {
                LEFT | RIGHT => (1.0, 0.0),
                TOP | BOTTOM => (0.0, 1.0),
                e if e == LEFT | TOP || e == RIGHT | BOTTOM => (0.7, 0.7),
                _ => (0.7, -0.7),
            };
            let (cx, cy) = (x + 6.0 * k, y + 6.0 * k);
            for (width, color) in [(5.0, rgb(0)), (2.2, rgb(0xffffff))] {
                let r = 8.0 * k;
                let tip = |s: f32| (cx + dx * r * s, cy + dy * r * s);
                g.line(tip(1.0), tip(-1.0), width * k, color);
                for s in [1.0, -1.0] {
                    let end = tip(s);
                    for t in [1.0, -1.0] {
                        let barb = (end.0 - (dx * s + dy * t) * 4.0 * k, end.1 - (dy * s - dx * t) * 4.0 * k);
                        g.line(end, barb, width * k, color);
                    }
                }
            }
            return;
        }
        let shape = [(0.0, 0.0), (0.0, 17.2), (4.1, 13.5), (6.9, 19.8), (9.9, 18.5), (7.1, 12.3), (12.5, 12.0)];
        let points = shape.map(|(px, py)| (x + 0.5 + px * k, y + 0.5 + py * k));
        for i in 0..points.len() {
            if let (Some(&a), Some(&b)) = (points.get(i), points.get((i + 1) % points.len())) {
                g.line(a, b, 2.6 * k, rgb(0x120206));
            }
        }
        g.polygon(&[&points], |_, py| crate::gfx::between(rgb(0xffffff), rgb(0xe3dbe0), (py as f32 - y) / (20.0 * k)));
    }
}

fn entry(ui: &mut Ui, line: Rect, about: &About) {
    let look = ui.look;
    let size = look.u(36).min(line.h - 4);
    ui.icon(about.icon, rect(line.x + look.u(26) - size / 2, line.y + (line.h - size) / 2, size, size), look.c.text);
    let room = rect(line.x + look.u(54), line.y, line.w - look.u(60), line.h);
    let both = line.h >= look.body.height + look.small.height;
    ui.pair(room, about.name, if both { about.hint } else { "" });
}

fn push(history: &mut [u8], value: u8) {
    for i in 1..history.len() {
        if let Some(next) = history.get(i).copied() {
            if let Some(slot) = history.get_mut(i - 1) {
                *slot = next;
            }
        }
    }
    if let Some(last) = history.last_mut() {
        *last = value;
    }
}

/// Case-insensitive ASCII search used by the menus.
pub fn holds(text: &str, query: &str) -> bool {
    let (text, query) = (text.as_bytes(), query.as_bytes());
    query.is_empty() || (0..text.len()).any(|i| {
        text.get(i..i + query.len()).is_some_and(|part| part.eq_ignore_ascii_case(query))
    })
}

/// Age of the moon as a part of its month: zero is new, a half is full. Counts
/// average months from the new moon of 6 January 2000, 18:14 in Greenwich, which
/// can differ from the sky by some hours.
fn moon(clock: u64) -> f32 {
    const MONTH: u64 = 2_551_443;
    let passed = crate::date::seconds(clock).wrapping_sub(947_182_440) % MONTH;
    passed as f32 / MONTH as f32
}

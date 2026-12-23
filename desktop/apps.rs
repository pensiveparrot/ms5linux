//! Built-in applications. Each keeps its own state and draws one window.
use crate::{
    edit::{Editor, Text},
    gfx::{rect, rgba, Rect},
    icons::Icon,
    keys::Key,
    shared::{App, Shared},
    typeface::Align,
    ui::{Kind, Ui},
};

pub mod calculator;
pub mod files;
pub mod machines;
pub mod monitor;
pub mod notes;
pub mod settings;
pub mod terminal;
pub mod welcome;

pub struct Apps {
    pub files: files::Files,
    pub notes: notes::Notes,
    pub terminal: terminal::Terminal,
    pub machines: machines::Machines,
    pub calculator: calculator::Calculator,
    pub settings: settings::Page,
}

impl Apps {
    pub const fn new() -> Self {
        Self {
            files: files::Files::new(),
            notes: notes::Notes::new(),
            terminal: terminal::Terminal::new(),
            machines: machines::Machines::new(),
            calculator: calculator::Calculator::new(),
            settings: settings::Page::new(),
        }
    }

    pub fn opened(&mut self, app: App) {
        match app {
            App::Files => self.files = files::Files::new(),
            App::Machines => self.machines = machines::Machines::new(),
            _ => {}
        }
    }

    /// Give an application the chance to protect unsaved work.
    pub fn may_close(&mut self, app: App) -> bool {
        app != App::Notes || self.notes.may_close()
    }

    pub fn caption(&self, app: App, title: &mut Text) {
        if app == App::Notes {
            self.notes.caption(title);
        }
    }

    pub fn run(&mut self, app: App, ui: &mut Ui, shared: &mut Shared, area: Rect) {
        match app {
            App::Files => self.files.run(ui, shared, area),
            App::Notes => self.notes.run(ui, shared, area),
            App::Terminal => self.terminal.run(ui, shared, area),
            App::Machines => self.machines.run(ui, shared, area),
            App::Calculator => self.calculator.run(ui, shared, area),
            App::Settings => self.settings.run(ui, shared, area),
            App::Monitor => monitor::run(ui, shared, area),
            App::Welcome => welcome::run(ui, shared, area),
        }
    }
}

/// Dim a window and draw a dialog card over it. Returns the inner area.
pub fn dialog(ui: &mut Ui, area: Rect, w: i32, h: i32) -> Rect {
    let card = area.middle(ui.u(w).min(area.w - 8), ui.u(h).min(area.h - 8));
    if ui.painting() {
        ui.g.fill(area, rgba(0x060204, 165));
        ui.g.shadow(card, 18, 170, 0);
    }
    let color = ui.look.c.side;
    ui.card(card, color);
    card.shrink(ui.u(18))
}

#[derive(Clone, Copy, PartialEq)]
pub enum Answer {
    Waiting,
    Cancel,
    Confirm,
}

/// Asks for a file name.
#[derive(Clone, Copy)]
pub struct Prompt {
    pub editor: Editor,
    title: &'static str,
    action: &'static str,
}

impl Prompt {
    pub fn new(title: &'static str, action: &'static str, start: &str) -> Self {
        let mut editor = Editor::new(crate::abi::NAME_BYTES);
        editor.set(start);
        editor.select_all();
        Self { editor, title, action }
    }

    pub fn name(&self) -> &str {
        self.editor.text.as_str()
    }

    pub fn run(&mut self, ui: &mut Ui, area: Rect) -> Answer {
        let mut inner = dialog(ui, area, 380, 178);
        let look = ui.look;
        ui.styled(&look.title, inner.cut_top(look.u(28)), self.title, look.c.text, Align::Left);
        let hint = inner.cut_top(look.u(24));
        ui.note(hint, "1 to 16 letters, digits, dots, dashes or underscores");
        let entered = ui.field(inner.cut_top(look.u(34)), &mut self.editor, "File name");
        let mut line = inner.cut_bottom(look.u(34));
        let good = crate::shared::valid_name(self.editor.text.as_str());
        let confirmed = ui.button(line.cut_right(look.u(110)), Some(Icon::Check), self.action, Kind::Primary, good);
        line.cut_right(look.u(10));
        let canceled = ui.button(line.cut_right(look.u(92)), None, "Cancel", Kind::Plain, true) || escaped(ui);
        if canceled {
            Answer::Cancel
        } else if confirmed || (entered && good) {
            Answer::Confirm
        } else {
            Answer::Waiting
        }
    }
}

pub fn escaped(ui: &mut Ui) -> bool {
    if ui.key().is_some_and(|press| press.key == Key::Escape) {
        ui.handled = true;
        ui.touch();
        return true;
    }
    false
}

/// Two or three way question with the safe answer first in reading order.
pub fn question(ui: &mut Ui, area: Rect, title: &str, detail: &str, act: &str, other: Option<&str>) -> Option<usize> {
    let mut inner = dialog(ui, area, 420, 176);
    let look = ui.look;
    ui.styled(&look.title, inner.cut_top(look.u(30)), title, look.c.text, Align::Left);
    let mut line = inner.cut_bottom(look.u(34));
    ui.paragraph(inner, detail, look.c.muted);
    let mut answer = None;
    if ui.button(line.cut_right(look.u(110)), None, act, Kind::Primary, true) {
        answer = Some(0);
    }
    line.cut_right(look.u(10));
    if let Some(other) = other {
        if ui.button(line.cut_right(look.u(110)), None, other, Kind::Danger, true) {
            answer = Some(1);
        }
        line.cut_right(look.u(10));
    }
    if ui.button(line.cut_right(look.u(92)), None, "Cancel", Kind::Plain, true) || escaped(ui) {
        answer = Some(2);
    }
    answer
}

/// Thin strip along the bottom of a window.
pub fn status(ui: &mut Ui, area: Rect, left: &str, right: &str) {
    let look = ui.look;
    ui.box_fill(area, look.c.side);
    ui.box_fill(rect(area.x, area.y, area.w, 1), look.c.line);
    let room = rect(area.x + look.u(12), area.y, area.w - look.u(24), area.h);
    ui.styled(&look.small, room, left, look.c.muted, Align::Left);
    ui.styled(&look.small, room, right, look.c.muted, Align::Right);
}

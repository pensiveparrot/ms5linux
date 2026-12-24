//! Task Manager: processor and memory over time, the programs that run, with a
//! way to end one, and device activity. Sampled once per second.
use crate::{
    desk::SECOND,
    edit::Text,
    gfx::{fade, rect, Rect},
    shared::{Shared, HISTORY},
    sys,
    typeface::{text_of, Align},
    ui::{Kind, Ui},
};

pub fn run(ui: &mut Ui, shared: &mut Shared, area: Rect) {
    let look = ui.look;
    let c = look.c;
    let info = shared.info;
    let mut area = area.shrink(look.u(14));
    let mut graphs = area.cut_top(area.h * 46 / 100);
    area.cut_top(look.u(12));
    let half = (graphs.w - look.u(12)) / 2;
    let left = graphs.cut_left(half);
    graphs.cut_left(look.u(12));
    let mut busy = Text::EMPTY;
    busy.number(shared.busy as u64).push("%");
    graph(ui, left, "Processor", busy.as_str(), &shared.cpu_load, c.accent);
    let used = info.total_frames.saturating_sub(info.free_frames);
    let mut memory = Text::EMPTY;
    memory.grouped(used * 4096 >> 20).push(" of ").grouped(info.total_frames * 4096 >> 20).push(" MiB");
    graph(ui, graphs, "Memory", memory.as_str(), &shared.memory_load, c.gold);

    let mut columns = area;
    let first = columns.cut_left(half);
    columns.cut_left(look.u(12));
    ui.card(first, c.side);
    ui.card(columns, c.side);
    let mut tasks = first.shrink(look.u(12));
    let mut head = tasks.cut_top(look.u(28));
    let inset = |line: Rect| rect(line.x + look.u(6), line.y, line.w - look.u(12), line.h);
    let running = sys::tasks();
    let chosen = running.iter().any(|task| task.number != 0 && task.number == shared.task);
    if !chosen {
        shared.task = 0;
    }
    if ui.button(head.cut_right(look.u(92)), None, "End task", Kind::Plain, chosen) {
        sys::end(shared.task);
        shared.task = 0;
    }
    ui.strong(head, "Tasks", c.text);
    tasks.cut_top(look.u(2));
    for (name, state) in [("Desktop", "Running"), ("Command shell", if info.children != 0 { "Waiting for programs" } else { "Waiting for input" })] {
        let line = tasks.cut_top(look.u(23));
        ui.text(inset(line), name, c.text, Align::Left);
        ui.text(inset(line), state, if state == "Running" { c.good } else { c.muted }, Align::Right);
    }
    let count = running.iter().filter(|task| task.number != 0).count();
    let rows = ((tasks.h / look.u(23).max(1)) as usize).max(1);
    // The last line tells how many more there are.
    let shown = if count > rows { rows - 1 } else { count };
    for task in running.iter().filter(|task| task.number != 0).take(shown) {
        let line = tasks.cut_top(look.u(23));
        if ui.row(line, task.number == shared.task).clicked {
            shared.task = task.number;
        }
        let name = task.name.split(|&b| b == 0).next().unwrap_or_default();
        let mut memory = Text::EMPTY;
        // A program works, waits for something, or was paused with Ctrl+Z.
        let (state, color) = match task.busy {
            0 => ("  Waiting", c.muted),
            2 => ("  Paused", c.gold),
            _ => ("  Running", c.good),
        };
        memory.size(task.bytes).push(state);
        let inner = inset(line);
        ui.text(rect(inner.x, inner.y, inner.w * 45 / 100, inner.h), text_of(name), c.text, Align::Left);
        ui.text(inner, memory.as_str(), color, Align::Right);
    }
    if count == 0 {
        ui.note(inset(tasks.cut_top(look.u(23))), "No programs. Start one in Terminal.");
    } else if count > shown {
        let mut more = Text::EMPTY;
        more.push("and ").number((count - shown) as u64).push(" more");
        ui.note(inset(tasks.cut_top(look.u(23))), more.as_str());
    }
    let mut stats = columns.shrink(look.u(12));
    ui.strong(stats.cut_top(look.u(24)), "Devices", c.text);
    let seconds = info.ticks / SECOND;
    let mut up = Text::EMPTY;
    up.push("about ").number(seconds / 60).push(" min ").number(seconds % 60).push(" s");
    let count = |n: u32| {
        let mut text = Text::EMPTY;
        text.grouped(n as u64).push(" interrupts");
        text
    };
    let mut lost = Text::EMPTY;
    lost.number(info.lost_events as u64);
    let mut home = crate::abi::NO_REQUEST;
    crate::sys::tree(crate::abi::SPACE, &mut home, &mut []);
    let mut storage = Text::EMPTY;
    storage.size(home.offset).push(if info.live != 0 { " in RAM" } else { " on disk" });
    for (label, value) in [
        ("Uptime", up), ("Keyboard", count(info.keyboard_irqs)), ("Pointer", count(info.pointer_irqs)),
        ("Serial", count(info.serial_irqs)), ("Files", storage), ("Lost input events", lost),
    ] {
        let line = stats.cut_top(look.u(23));
        if line.h < look.u(20) {
            break;
        }
        ui.text(line, label, c.muted, Align::Left);
        ui.text(line, value.as_str(), c.text, Align::Right);
    }
}

fn graph(ui: &mut Ui, area: Rect, title: &str, value: &str, history: &[u8; HISTORY], color: u32) {
    let look = ui.look;
    let c = look.c;
    ui.card(area, c.side);
    let mut inner = area.shrink(look.u(12));
    let head = inner.cut_top(look.u(24));
    ui.strong(head, title, c.text);
    ui.text(head, value, c.text, Align::Right);
    inner.cut_top(look.u(4));
    if !ui.painting() {
        return;
    }
    ui.g.fill(inner, c.field);
    for i in 1..4 {
        ui.g.fill(rect(inner.x, inner.y + inner.h * i / 4, inner.w, 1), c.line);
    }
    let point = |i: usize| {
        let level = history.get(i).copied().unwrap_or(0).min(100) as f32;
        (inner.x as f32 + inner.w as f32 * i as f32 / (HISTORY - 1) as f32, inner.bottom() as f32 - 1.0 - level * (inner.h - 3) as f32 / 100.0)
    };
    let mut shape = [(0.0, 0.0); HISTORY + 2];
    for (i, slot) in shape.iter_mut().enumerate() {
        *slot = match i {
            0 => (inner.x as f32, inner.bottom() as f32),
            _ if i == HISTORY + 1 => (inner.right() as f32, inner.bottom() as f32),
            _ => point(i - 1),
        };
    }
    ui.g.polygon(&[&shape], |_, _| fade(color, 70));
    for i in 1..HISTORY {
        ui.g.line(point(i - 1), point(i), 1.6, color);
    }
    ui.g.outline(inner, 0, c.line);
}

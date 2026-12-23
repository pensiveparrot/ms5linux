//! Processor, memory and device activity, sampled once per second.
use crate::{
    desk::SECOND,
    edit::Text,
    gfx::{fade, rect, Rect},
    shared::{Shared, HISTORY},
    typeface::Align,
    ui::Ui,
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
    ui.strong(tasks.cut_top(look.u(24)), "Tasks", c.text);
    for (i, (name, state)) in [
        ("Desktop", "Running"),
        ("Command shell", if info.children != 0 { "Waiting for programs" } else { "Waiting for input" }),
        ("Program slot 1", ""), ("Program slot 2", ""), ("Program slot 3", ""), ("Program slot 4", ""),
    ].into_iter().enumerate() {
        let state = if i < 2 { state } else if info.children >> (i - 2) & 1 != 0 { "Running" } else { "Free" };
        let line = tasks.cut_top(look.u(23));
        if line.h < look.u(20) {
            break;
        }
        ui.text(line, name, if state == "Free" { c.muted } else { c.text }, Align::Left);
        ui.text(line, state, if state == "Running" { c.good } else { c.muted }, Align::Right);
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

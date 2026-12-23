//! First window after boot. Explains the session and offers a short tour.
use crate::{
    gfx::{rect, rgb, Rect},
    icons::Icon,
    path::Path,
    portrait::{circle, lady, Pen, TSUKIYO},
    shared::{App, Request, Shared},
    typeface::Align,
    ui::{Kind, Ui},
};

pub fn run(ui: &mut Ui, shared: &mut Shared, area: Rect) {
    let look = ui.look;
    let c = look.c;
    let mut area = area;
    let head = area.cut_top(look.u(132));
    if ui.painting() {
        if look.contrast {
            ui.g.fill(head, c.base);
        } else {
            ui.g.fill(head, c.side);
            // Tsukiyo looks in from the right, with the moon behind her.
            let saved = ui.g.clip;
            ui.g.clip = saved.and(head);
            let scale = look.u(42) as f32 / 100.0;
            let (x, y) = ((head.right() - look.u(96)) as f32, (head.y + look.u(76)) as f32);
            circle(ui.g, (x, y), look.u(98) as f32, c.line, 0.8);
            ui.g.disc(x, y, look.u(70) as f32, rgb(0x9b2234));
            lady(&mut Pen::new(ui.g, x - scale * 4.0, y + scale * 22.0, scale), &TSUKIYO);
            ui.g.clip = saved;
        }
        ui.g.fill(rect(head.x, head.bottom() - 1, head.w, 1), c.line);
        crate::icons::emblem(ui.g, (head.x as f32 + look.u(74) as f32, head.y as f32 + head.h as f32 / 2.0), look.u(52) as f32);
    }
    let room = rect(head.x + look.u(146), head.y + look.u(24), head.w - look.u(if look.contrast { 160 } else { 292 }), head.h - look.u(30));
    ui.styled(&look.big, rect(room.x, room.y, room.w, look.u(44)), "Welcome", c.text, Align::Left);
    let text = if shared.info.live != 0 {
        "You are running ms5linux live. Nothing touches a disk, and files disappear at shutdown."
    } else {
        "Your files are on this disk under /home. Every change is saved completely or not at all."
    };
    ui.paragraph(rect(room.x, room.y + look.u(46), room.w, look.u(38)), text, c.text);

    let foot = area.cut_bottom(look.u(30));
    ui.note(rect(foot.x + look.u(18), foot.y, foot.w - look.u(36), foot.h), "Experimental preview. Use it only in a disposable virtual machine.");
    let mut body = rect(area.x + look.u(18), area.y + look.u(16), area.w - look.u(36), area.h - look.u(16));
    ui.strong(body.cut_top(look.u(28)), "Try these first", c.text);
    let mut row = body.cut_top(look.u(40));
    let wide = (row.w - look.u(24)) / 4;
    let guide = Path::from(b"/home/Documents/Getting started.txt");
    for (label, icon, request) in [
        ("Read the guide", Icon::Document, Request::Edit(guide)),
        ("Files", Icon::Folder, Request::Open(App::Files)),
        ("New note", Icon::Pencil, Request::Compose(None)),
        ("Terminal", Icon::Prompt, Request::Open(App::Terminal)),
    ] {
        let kind = if matches!(request, Request::Edit(_)) { Kind::Primary } else { Kind::Plain };
        if ui.button(row.cut_left(wide), Some(icon), label, kind, true) {
            shared.ask(request);
        }
        row.cut_left(look.u(8));
    }
    body.cut_top(look.u(14));
    ui.strong(body.cut_top(look.u(24)), "Keyboard", c.text);
    for (keys, action) in [
        ("Super or Ctrl+Esc", "Launch menu. Type to search."),
        ("Alt+Tab", "Switch windows"),
        ("Super+Left, Right, Up", "Snap or maximize the window"),
        ("Tab, Enter, Esc", "Reach and use every control"),
        ("Alt+F4", "Close the window"),
        ("Super+D", "Show the desktop"),
    ] {
        let line = body.cut_top(look.u(23));
        if line.h < look.u(20) {
            break;
        }
        ui.text(rect(line.x, line.y, look.u(190), line.h), keys, c.gold, Align::Left);
        ui.text(rect(line.x + look.u(190), line.y, line.w - look.u(190), line.h), action, c.text, Align::Left);
    }
}

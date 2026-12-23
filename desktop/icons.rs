//! Original icons drawn from shapes at any size.
use crate::{
    gfx::{between, rect, rgb, rgba, Canvas, Rect},
    portrait::crescent,
    rt::{cos, sin, smooth, unit},
    typeface::stroke,
};

#[derive(Clone, Copy, PartialEq)]
pub enum Icon {
    // Applications and files keep their own colors.
    Dragon,
    Files,
    Notes,
    Terminal,
    Calculator,
    Machines,
    Settings,
    Monitor,
    Document,
    Plan,
    DiskImage,
    Config,
    Folder,
    /// A file that is not known to hold text.
    Blank,
    // Symbols take the color of the text beside them.
    Plus,
    Pencil,
    Copy,
    Trash,
    Undo,
    Search,
    Close,
    Minimize,
    Maximize,
    Restore,
    Check,
    Power,
    Back,
    Save,
    Prompt,
    Info,
    Play,
    Caret,
    Pointer,
    Keyboard,
    Forward,
    Up,
    Home,
    Cut,
    Paste,
    NewFolder,
    Panel,
    Gear,
    Next,
    Previous,
    Redo,
}

/// Symbol strokes on a 16 unit grid.
fn path(icon: Icon) -> &'static str {
    match icon {
        Icon::Plus => "8,3 8,13 / 3,8 13,8",
        Icon::Pencil => "2.8,13.2 3.8,9.6 11.2,2.2 13.8,4.8 6.4,12.2 z / 9.6,3.8 12.2,6.4",
        Icon::Copy => "5.5,5.5:1.4 13.5,5.5:1.4 13.5,13.5:1.4 5.5,13.5:1.4 z / 2.5,10 2.5,2.5:1.4 10,2.5",
        Icon::Trash => "2.8,4.4 13.2,4.4 / 6,4.4 6,2.3:0.8 10,2.3:0.8 10,4.4 / 4.2,4.4 4.9,13.6:1.4 11.1,13.6:1.4 11.8,4.4 / 8,7 8,11",
        Icon::Undo => "5.8,2.4 2.4,5.8 5.8,9.2 / 2.4,5.8 13.4,5.8:3.8 13.4,13.4:3.8 7,13.4",
        Icon::Search => "2.4,2.4:4.1 10.6,2.4:4.1 10.6,10.6:4.1 2.4,10.6:4.1 z / 9.6,9.6 13.6,13.6",
        Icon::Close => "4,4 12,12 / 12,4 4,12",
        Icon::Minimize => "4,9.5 12,9.5",
        Icon::Maximize => "4,4 12,4 12,12 4,12 z",
        Icon::Restore => "3.5,6.2 9.8,6.2 9.8,12.5 3.5,12.5 z / 6.2,6.2 6.2,3.5 12.5,3.5 12.5,9.8 9.8,9.8",
        Icon::Check => "3,8.6 6.4,12 13,4.6",
        Icon::Power => "8,1.8 8,7.6 / 4.9,4 2.2,6.4:2.8 2.6,13.6:4.8 13.4,13.6:4.8 13.8,6.4:2.8 11.1,4",
        Icon::Back => "10,3.6 5.6,8 10,12.4",
        Icon::Save => "2.6,2.6 10.8,2.6 13.4,5.2 13.4,13.4 2.6,13.4 z / 5.2,2.6 5.2,6 9.6,6 9.6,2.6 / 5.2,13.4 5.2,9.2 10.8,9.2 10.8,13.4",
        Icon::Prompt => "2,3:1.2 14,3:1.2 14,13:1.2 2,13:1.2 z / 4.6,6 6.8,8 4.6,10 / 8.4,10.2 11.2,10.2",
        Icon::Info => "2.2,2.2:5.8 13.8,2.2:5.8 13.8,13.8:5.8 2.2,13.8:5.8 z / 8,7.4 8,11.2 / 8,4.7 8,4.9",
        Icon::Play => "5,3 12.4,8 5,13 z",
        Icon::Caret => "8,3 8,13 / 5.8,2.4 7,2.4 8,3.4 9,2.4 10.2,2.4 / 5.8,13.6 7,13.6 8,12.6 9,13.6 10.2,13.6",
        Icon::Pointer => "4,2.4 4,12.4 6.7,10 8.5,13.8 10.3,13 8.6,9.3 12.2,9 z",
        Icon::Keyboard => "1.8,4:1.4 14.2,4:1.4 14.2,12:1.4 1.8,12:1.4 z / 5,9.4 11,9.4 / 4.4,6.7 4.5,6.7 / 6.8,6.7 6.9,6.7 / 9.2,6.7 9.3,6.7 / 11.6,6.7 11.7,6.7",
        Icon::Forward => "6,3.6 10.4,8 6,12.4",
        Icon::Up => "8,13 8,3.4 / 4,7.4 8,3.4 12,7.4",
        Icon::Home => "2.4,8 8,2.8 13.6,8 / 4.2,6.6 4.2,13.2 11.8,13.2 11.8,6.6 / 6.8,13.2 6.8,9.6 9.2,9.6 9.2,13.2",
        Icon::Cut => "4.4,2.4 10.6,11 / 11.6,2.4 5.4,11 / 2.4,10.6:1.6 5.6,10.6:1.6 5.6,13.8:1.6 2.4,13.8:1.6 z / 10.4,10.6:1.6 13.6,10.6:1.6 13.6,13.8:1.6 10.4,13.8:1.6 z",
        Icon::Paste => "5.4,3.4 3,3.4 3,13.6 13,13.6 13,3.4 10.6,3.4 / 5.4,2.2 10.6,2.2 10.6,5 5.4,5 z / 5.6,8 10.4,8 / 5.6,10.8 10.4,10.8",
        Icon::NewFolder => "9,12.6 2.2,12.6 2.2,3.6 6,3.6 7.6,5.4 13.8,5.4 13.8,8 / 12,9.6 12,14.4 / 9.6,12 14.4,12",
        Icon::Panel => "2.2,3:1.2 13.8,3:1.2 13.8,13:1.2 2.2,13:1.2 z / 9.6,3 9.6,13",
        Icon::Gear => "5,5:3 11,5:3 11,11:3 5,11:3 z / 8,1.8 8,4.4 / 8,11.6 8,14.2 / 1.8,8 4.4,8 / 11.6,8 14.2,8",
        Icon::Next => "3.6,6 8,10.4 12.4,6",
        Icon::Previous => "3.6,10 8,5.6 12.4,10",
        Icon::Redo => "10.2,2.4 13.6,5.8 10.2,9.2 / 13.6,5.8 2.6,5.8:3.8 2.6,13.4:3.8 9,13.4",
        _ => "",
    }
}

pub fn draw(g: &mut Canvas, icon: Icon, area: Rect, color: u32) {
    let k = area.w as f32 / 48.0;
    let (ox, oy) = (area.x as f32, area.y as f32);
    let at = |x: f32, y: f32| (ox + x * k, oy + y * k);
    let part = |x: f32, y: f32, w: f32, h: f32| {
        let (a, b) = (at(x, y), at(x + w, y + h));
        rect((a.0 + 0.5) as i32, (a.1 + 0.5) as i32, (b.0 - a.0 + 0.5) as i32, (b.1 - a.1 + 0.5) as i32)
    };
    let tile = |g: &mut Canvas, top: u32, bottom: u32| {
        let radius = (11.0 * k) as i32;
        g.round(area.shrink((k * 1.5) as i32), radius, top, bottom);
        g.outline(area.shrink((k * 1.5) as i32), radius, rgba(0xffffff, 30));
    };
    let r = |n: f32| (n * k + 0.5) as i32;
    const PAPER: u32 = rgb(0xe9e2dc);
    const TILE: u32 = rgb(0x1c1b20);
    const RED: u32 = rgb(0xbf2e43);
    const DEEP: u32 = rgb(0x7c1828);
    match icon {
        Icon::Dragon => emblem(g, at(24.0, 24.0), 23.0 * k),
        Icon::Files => {
            tile(g, TILE, TILE);
            g.polygon(&[&[at(9.0, 15.0), at(11.0, 12.5), at(20.0, 12.5), at(23.5, 16.5), at(38.0, 16.5), at(38.0, 34.0), at(9.0, 34.0)]], |_, _| DEEP);
            g.fill(part(12.0, 18.0, 24.0, 6.0), PAPER);
            g.round(part(8.0, 20.5, 32.0, 16.5), r(3.0), RED, RED);
        }
        Icon::Notes => {
            tile(g, TILE, TILE);
            g.plate(part(12.0, 9.0, 22.0, 30.0), r(3.0), PAPER);
            for i in 0..4 {
                let wide = if i == 3 { 9.0 } else { 15.0 };
                g.fill(part(15.5, 15.0 + 5.4 * i as f32, wide, 1.8), rgb(if i == 0 { 0xd43245 } else { 0xb6a29a }));
            }
            g.line(at(37.5, 17.0), at(27.0, 33.0), 5.0 * k, RED);
            g.line(at(27.0, 33.0), at(25.2, 36.4), 2.6 * k, rgb(0x2a1014));
        }
        Icon::Terminal => {
            tile(g, TILE, TILE);
            stroke(g, "0,0 7,6.5 0,13", at(13.0, 15.0).0, at(13.0, 15.0).1, k, 4.0 * k, RED);
            g.line(at(24.0, 32.0), at(35.0, 32.0), 3.6 * k, PAPER);
        }
        Icon::Calculator => {
            tile(g, TILE, TILE);
            g.plate(part(11.0, 10.0, 26.0, 9.0), r(2.0), PAPER);
            for i in 0..9 {
                let (x, y) = ((i % 3) as f32, (i / 3) as f32);
                let color = if i % 3 == 2 { RED } else { rgb(0x8b848d) };
                g.plate(part(11.0 + 9.4 * x, 22.5 + 5.8 * y, 7.2, 4.2), r(1.4), color);
            }
        }
        Icon::Machines => {
            tile(g, TILE, TILE);
            g.plate(part(17.0, 10.0, 22.0, 16.0), r(2.4), rgb(0x5c5660));
            g.plate(part(9.0, 16.0, 24.0, 17.0), r(2.6), PAPER);
            g.plate(part(11.0, 18.0, 20.0, 13.0), r(1.4), rgb(0x141317));
            g.polygon(&[&[at(18.5, 20.5), at(25.5, 24.5), at(18.5, 28.5)]], |_, _| RED);
            g.fill(part(18.5, 33.0, 5.0, 3.0), PAPER);
            g.plate(part(14.5, 35.6, 13.0, 2.4), r(1.2), PAPER);
        }
        Icon::Settings => {
            tile(g, TILE, TILE);
            for (i, (knob, color)) in [(30.0, 0xbf2e43), (18.0, 0xe9e2dc), (27.0, 0xe9e2dc)].into_iter().enumerate() {
                let y = 14.5 + 9.5 * i as f32;
                g.line(at(11.0, y), at(37.0, y), 2.6 * k, rgb(0x5c5660));
                g.disc(at(knob, y).0, at(knob, y).1, 4.4 * k, TILE);
                g.disc(at(knob, y).0, at(knob, y).1, 3.4 * k, rgb(color));
            }
        }
        Icon::Monitor => {
            tile(g, TILE, TILE);
            stroke(g, "0,9 6,9 9,2 14,18 18,6 20.5,9 27,9", at(10.5, 14.5).0, at(10.5, 14.5).1, k, 2.8 * k, RED);
        }
        Icon::Folder => {
            g.polygon(&[&[at(5.0, 12.0), at(7.0, 9.0), at(18.0, 9.0), at(22.0, 14.0), at(43.0, 14.0), at(43.0, 38.0), at(5.0, 38.0)]], |_, _| DEEP);
            g.fill(part(9.0, 15.6, 30.0, 6.0), PAPER);
            g.round(part(4.0, 18.6, 40.0, 21.4), r(3.0), RED, RED);
        }
        Icon::Document | Icon::Plan | Icon::DiskImage | Icon::Config | Icon::Blank => {
            let page = [at(10.0, 5.0), at(29.0, 5.0), at(38.0, 14.0), at(38.0, 43.0), at(10.0, 43.0)];
            g.polygon(&[&page], |_, y| between(rgb(0xfffaf2), rgb(0xe9d8cc), unit((y - area.y) as f32 / area.h.max(1) as f32)));
            g.polygon(&[&[at(29.0, 5.0), at(38.0, 14.0), at(29.0, 14.0)]], |_, _| rgb(0xcdb3a8));
            match icon {
                Icon::Document => {
                    for i in 0..4 {
                        g.fill(part(15.0, 19.0 + 5.2 * i as f32, if i == 3 { 11.0 } else { 18.0 }, 2.0), rgb(if i == 0 { 0xc22a3c } else { 0xa8928b }));
                    }
                }
                Icon::Plan => {
                    g.plate(part(14.0, 19.0, 20.0, 14.0), r(2.0), rgb(0x3a141c));
                    g.polygon(&[&[at(21.5, 22.0), at(28.0, 26.0), at(21.5, 30.0)]], |_, _| rgb(0xff5a6a));
                    g.fill(part(20.0, 35.0, 8.0, 2.4), rgb(0x3a141c));
                }
                Icon::DiskImage => {
                    let c = at(24.0, 28.0);
                    g.disc(c.0, c.1, 9.4 * k, rgb(0x9c1a2c));
                    g.disc(c.0, c.1, 3.4 * k, rgb(0xffe2a6));
                }
                Icon::Blank => {}
                _ => {
                    for (i, knob) in [27.0, 19.0, 24.0].into_iter().enumerate() {
                        let y = 21.0 + 7.0 * i as f32;
                        g.line(at(15.0, y), at(33.0, y), 1.8 * k, rgb(0xa8928b));
                        g.disc(at(knob, y).0, at(knob, y).1, 2.8 * k, rgb(0xc22a3c));
                    }
                }
            }
        }
        _ => {
            let k = area.w as f32 / 16.0;
            stroke(g, path(icon), ox, oy, k, (1.45 * k).max(1.25), color);
        }
    }
}

/// A dragon that bites its tail, around the crescent moon. The oldest sign for
/// things that begin again, like a system that starts. Also the launch button.
pub fn emblem(g: &mut Canvas, center: (f32, f32), radius: f32) {
    const HALF: usize = 48;
    const RED: u32 = rgb(0xbf2e43);
    let at = |angle: f32, r: f32| (center.0 + sin(angle) * radius * r, center.1 - cos(angle) * radius * r);
    g.disc(center.0, center.1, radius, rgb(0x131216));
    // The body grows from the tip of the tail to the neck.
    let mut body = [(0.0, 0.0); HALF * 2];
    for (i, slot) in body.iter_mut().enumerate() {
        let (back, i) = (i >= HALF, if i >= HALF { 2 * HALF - 1 - i } else { i });
        let t = i as f32 / (HALF - 1) as f32;
        let thick = 0.02 + 0.085 * smooth(unit(t * 1.7));
        *slot = at(0.62 + t * 5.35, 0.84 + if back { -thick } else { thick });
    }
    g.polygon(&[&body], |_, _| RED);
    // Head: brow, snout, open jaw and a horn that lies back along the neck.
    let point = |along: f32, out: f32| at(5.97 + along, 0.84 + out);
    g.polygon(&[&[
        point(-0.1, 0.105), point(0.06, 0.15), point(0.24, 0.135), point(0.47, 0.06), point(0.5, 0.02), point(0.33, 0.0), point(0.44, -0.075), point(0.4, -0.1), point(0.18, -0.12), point(-0.1, -0.105),
    ]], |_, _| RED);
    g.polygon(&[&[point(0.02, 0.12), point(-0.26, 0.235), point(-0.1, 0.09)]], |_, _| RED);
    let (x, y) = point(0.16, 0.05);
    g.disc(x, y, radius * 0.035, rgb(0x131216));
    // Plates along the back, where there is room to see them.
    if radius > 30.0 {
        for i in 0..22 {
            let angle = 1.5 + i as f32 * 0.195;
            g.polygon(&[&[at(angle, 0.935), at(angle + 0.06, 1.0), at(angle + 0.12, 0.935)]], |_, _| RED);
            g.line(at(angle, 0.78), at(angle + 0.07, 0.9), radius * 0.014, rgb(0x7c1828));
        }
    }
    crescent(g, (center.0 - radius * 0.02, center.1), radius * 0.47, 2.6, 0.3, rgb(0xe9e2dc));
}

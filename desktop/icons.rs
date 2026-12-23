//! Original icons drawn from shapes at any size.
use crate::{
    dragon,
    gfx::{between, fade, rect, rgb, rgba, Canvas, Rect},
    rt::{sqrt, unit},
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
        g.outline(area.shrink((k * 1.5) as i32), radius, rgba(0xff5068, 104));
    };
    let r = |n: f32| (n * k + 0.5) as i32;
    const PAPER: u32 = rgb(0xfff4e4);
    const LACQUER: u32 = rgb(0x37242b);
    match icon {
        Icon::Dragon => emblem(g, at(24.0, 24.0), 23.0 * k),
        Icon::Files => {
            tile(g, LACQUER, rgb(0x0b0608));
            g.polygon(&[&[at(9.0, 15.0), at(11.0, 12.5), at(20.0, 12.5), at(23.5, 16.5), at(38.0, 16.5), at(38.0, 34.0), at(9.0, 34.0)]], |_, _| rgb(0x7d1022));
            g.fill(part(12.0, 18.0, 24.0, 6.0), PAPER);
            g.round(part(8.0, 20.5, 32.0, 16.5), r(3.0), rgb(0xf5435a), rgb(0xa81428));
            g.disc(at(24.0, 28.7).0, at(24.0, 28.7).1, 2.6 * k, rgb(0xffd27a));
        }
        Icon::Notes => {
            tile(g, LACQUER, rgb(0x0b0608));
            g.plate(part(12.0, 9.0, 22.0, 30.0), r(3.0), PAPER);
            for i in 0..4 {
                let wide = if i == 3 { 9.0 } else { 15.0 };
                g.fill(part(15.5, 15.0 + 5.4 * i as f32, wide, 1.8), rgb(if i == 0 { 0xd43245 } else { 0xb6a29a }));
            }
            g.line(at(37.5, 17.0), at(27.0, 33.0), 5.0 * k, rgb(0xe32c40));
            g.line(at(27.0, 33.0), at(25.2, 36.4), 2.6 * k, rgb(0x2a1014));
        }
        Icon::Terminal => {
            tile(g, LACQUER, rgb(0x0b0608));
            stroke(g, "0,0 7,6.5 0,13", at(13.0, 15.0).0, at(13.0, 15.0).1, k, 4.0 * k, rgb(0xff4459));
            g.line(at(24.0, 32.0), at(35.0, 32.0), 3.6 * k, PAPER);
        }
        Icon::Calculator => {
            tile(g, rgb(0xb01c31), rgb(0x4a0a15));
            g.plate(part(11.0, 10.0, 26.0, 9.0), r(2.0), PAPER);
            for i in 0..9 {
                let (x, y) = ((i % 3) as f32, (i / 3) as f32);
                let color = if i % 3 == 2 { rgb(0xffc861) } else { rgb(0xffe9e4) };
                g.plate(part(11.0 + 9.4 * x, 22.5 + 5.8 * y, 7.2, 4.2), r(1.4), color);
            }
        }
        Icon::Machines => {
            tile(g, LACQUER, rgb(0x0b0608));
            g.plate(part(17.0, 10.0, 22.0, 16.0), r(2.4), rgb(0x8a6b74));
            g.plate(part(9.0, 16.0, 24.0, 17.0), r(2.6), rgb(0xffe9e4));
            g.plate(part(11.0, 18.0, 20.0, 13.0), r(1.4), rgb(0x2a0c13));
            g.polygon(&[&[at(18.5, 20.5), at(25.5, 24.5), at(18.5, 28.5)]], |_, _| rgb(0xff4459));
            g.fill(part(18.5, 33.0, 5.0, 3.0), rgb(0xffe9e4));
            g.plate(part(14.5, 35.6, 13.0, 2.4), r(1.2), rgb(0xffe9e4));
        }
        Icon::Settings => {
            tile(g, LACQUER, rgb(0x0b0608));
            for (i, (knob, color)) in [(30.0, 0xe32c40), (18.0, 0xffc861), (27.0, 0xfff4e4)].into_iter().enumerate() {
                let y = 14.5 + 9.5 * i as f32;
                g.line(at(11.0, y), at(37.0, y), 2.6 * k, rgb(0x9c868e));
                g.disc(at(knob, y).0, at(knob, y).1, 4.4 * k, rgb(0x1c1317));
                g.disc(at(knob, y).0, at(knob, y).1, 3.4 * k, rgb(color));
            }
        }
        Icon::Monitor => {
            tile(g, LACQUER, rgb(0x0b0608));
            for (width, color) in [(6.4, rgba(0xe51f39, 90)), (2.8, rgb(0xff5a6e))] {
                stroke(g, "0,9 6,9 9,2 14,18 18,6 20.5,9 27,9", at(10.5, 14.5).0, at(10.5, 14.5).1, k, width * k, color);
            }
        }
        Icon::Folder => {
            g.polygon(&[&[at(5.0, 12.0), at(7.0, 9.0), at(18.0, 9.0), at(22.0, 14.0), at(43.0, 14.0), at(43.0, 38.0), at(5.0, 38.0)]], |_, _| rgb(0x8c1226));
            g.fill(part(9.0, 15.6, 30.0, 6.0), PAPER);
            g.round(part(4.0, 18.6, 40.0, 21.4), r(3.0), rgb(0xf5435a), rgb(0xa81428));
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

/// Dragon head inside a glowing orb. Also the launch button.
pub fn emblem(g: &mut Canvas, center: (f32, f32), radius: f32) {
    let area = crate::gfx::floor_rect(center, radius + 2.0);
    g.shade(area, |x, y| {
        let (dx, dy) = (x as f32 + 0.5 - center.0, y as f32 + 0.5 - center.1);
        let d = sqrt(dx * dx + dy * dy);
        let (lx, ly) = (dx + radius * 0.25, dy + radius * 0.45);
        let light = unit(1.0 - sqrt(lx * lx + ly * ly) / (radius * 1.55));
        (between(rgb(0x1d0408), rgb(0x8c1626), light * 1.15), unit(radius + 0.5 - d))
    });
    let scale = radius / 212.0;
    let place = dragon::Place { x: center.0 - 14.0 * scale, y: center.1 + 28.0 * scale, scale };
    dragon::head(g, place, false);
    g.ring(center.0, center.1, radius - 0.5, (radius * 0.055).max(1.2), rgb(0xe9a63a));
    g.ring(center.0, center.1, radius + 0.6, 1.0, fade(rgb(0x140306), 160));
}

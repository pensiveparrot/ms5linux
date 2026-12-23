//! Host harness. The same desktop runs over a stand-in kernel with overflow
//! checks on. It reads one command per line and answers on standard output.
#![allow(dead_code)]
mod abi;
mod apps;
mod decimal;
mod desk;
mod dragon;
mod edit;
#[path = "../boot/font.rs"]
mod font;
mod gfx;
#[path = "../boot/grid.rs"]
mod grid;
mod glyphs;
mod icons;
mod keys;
#[path = "../user/korean.rs"]
mod korean;
mod rt;
mod shared;
mod typeface;
mod ui;
#[path = "../boot/text.rs"]
mod utf8;
mod wallpaper;

/// Same interface as sys.rs. Keep the file rules in step with boot/fs.rs.
mod sys {
    use crate::{
        abi::{self, File, Info, FILE_COUNT},
        gfx::Rect,
        grid::{refit, Shape, CELLS},
        shared::{name_of, text_bytes, valid_name},
    };
    use std::sync::{Mutex, MutexGuard};

    pub const PREVIEW: (i32, i32) = (320, 210);
    pub const PREVIEWS: usize = 8;
    pub const NO_INFO: Info = Info {
        width: 0, height: 0, live: 1, layout: 0, ticks: 0, cycles: 0, idle_cycles: 0,
        // 14:05:09 on 22 December 2026.
        clock: 9 | 5 << 8 | 14 << 16 | 22 << 24 | 12 << 32 | 2026 << 40,
        free_frames: 180_000, total_frames: 250_000, arena_bytes: 25_000_000,
        keyboard_irqs: 12, pointer_irqs: 345, serial_irqs: 6, storage_irqs: 0,
        lost_events: 0, children: 0, pointer: 2, reserved: 0,
    };
    const NO_FILE: File = File { name: [0; 16], text: [0; 240] };

    pub struct Kernel {
        pub info: Info,
        pub files: [File; FILE_COUNT],
        pub previous: [File; FILE_COUNT],
        pub generation: u32,
        pub older: bool,
        pub console: abi::Console,
        pub cells: [u16; abi::CELL_STRIDE * abi::CELL_ROWS],
        pub keys: Vec<u32>,
        pub shown: Vec<Rect>,
        pub lines: Vec<String>,
        pub labels: Option<Vec<(Rect, String)>>,
    }
    static KERNEL: Mutex<Kernel> = Mutex::new(Kernel {
        info: NO_INFO,
        files: [NO_FILE; FILE_COUNT],
        previous: [NO_FILE; FILE_COUNT],
        generation: 0,
        older: false,
        console: abi::Console { cols: 80, rows: 24, x: 0, y: 0, scale: 1, contrast: 0, changes: 1, reserved: 0 },
        cells: [32; abi::CELL_STRIDE * abi::CELL_ROWS],
        keys: Vec::new(),
        shown: Vec::new(),
        lines: Vec::new(),
        labels: None,
    });

    pub fn kernel() -> MutexGuard<'static, Kernel> {
        KERNEL.lock().unwrap()
    }

    impl Kernel {
        pub fn print(&mut self, text: &str) {
            for ch in text.chars() {
                if ch == '\r' {
                    self.console.x = 0;
                } else if ch == '\n' {
                    self.console.y += 1;
                } else {
                    if self.console.x == self.console.cols {
                        self.console.x = 0;
                        self.console.y += 1;
                    }
                    let at = self.console.y as usize * abi::CELL_STRIDE + self.console.x as usize;
                    self.cells[at] = crate::font::glyph_id(ch);
                    self.console.x += 1;
                }
                if self.console.y == self.console.rows {
                    self.cells.copy_within(abi::CELL_STRIDE.., 0);
                    self.console.y -= 1;
                    let last = self.console.y as usize * abi::CELL_STRIDE;
                    self.cells[last..last + abi::CELL_STRIDE].fill(32);
                }
            }
            self.console.changes += 1;
        }

        fn at(&self, name: &str) -> Option<usize> {
            self.files.iter().position(|f| f.name[0] != 0 && name_of(&f.name) == name)
        }

        fn commit(&mut self, change: impl FnOnce(&mut [File; FILE_COUNT])) -> usize {
            self.previous = self.files;
            self.older = true;
            change(&mut self.files);
            self.generation += 1;
            abi::OK
        }
    }

    pub fn info() -> Info { kernel().info }
    pub fn ticks() -> u64 { kernel().info.ticks }
    pub fn present(area: Rect) { kernel().shown.push(area) }
    pub fn drawn(area: Rect, text: &str) {
        if let Some(labels) = &mut kernel().labels {
            labels.push((area, text.into()));
        }
    }
    pub fn console() -> (abi::Console, &'static [u16]) {
        let kernel = kernel();
        (kernel.console, Box::leak(Box::new(kernel.cells)))
    }
    pub fn resize_console(cols: i32, rows: i32) {
        let kernel = &mut *kernel();
        let state = &mut kernel.console;
        let old = Shape { cols: state.cols as usize, rows: state.rows as usize, x: state.x as usize, y: state.y as usize };
        let mut spare = [0; CELLS];
        let new = refit(&mut kernel.cells, &mut spare, 32, |&c| c == 32, old, cols as usize, rows as usize);
        (state.cols, state.rows, state.x, state.y) = (new.cols as u32, new.rows as u32, new.x as u32, new.y as u32);
        state.changes += 1;
    }
    pub fn send_key(code: u32) {
        let mut kernel = kernel();
        kernel.keys.push(code);
        if code == 13 {
            kernel.print("\r\nms5> ");
        } else if let Some(ch) = char::from_u32(code).filter(|c| (' '..='~').contains(c)) {
            kernel.print(&ch.to_string());
        }
    }
    pub fn files(current: &mut [File; FILE_COUNT], previous: &mut [File; FILE_COUNT], older: &mut bool) -> u32 {
        let kernel = kernel();
        (*current, *previous, *older) = (kernel.files, kernel.previous, kernel.older);
        kernel.generation
    }
    fn packed<const N: usize>(bytes: &[u8]) -> [u8; N] {
        let mut out = [0; N];
        out[..bytes.len()].copy_from_slice(bytes);
        out
    }
    pub fn save(name: &str, text: &[u8], create: bool) -> usize {
        let mut kernel = kernel();
        let clean = std::str::from_utf8(text).is_ok_and(|t| t.chars().all(|c| c == '\u{2028}' || crate::utf8::printable(c)));
        let found = kernel.at(name);
        if !valid_name(name) { return abi::BAD_NAME }
        if text.is_empty() || text.len() > abi::TEXT_BYTES || !clean { return abi::BAD_TEXT }
        if create && found.is_some() { return abi::EXISTS }
        let Some(slot) = found.or_else(|| kernel.files.iter().position(|f| f.name[0] == 0)) else { return abi::FULL };
        let file = File { name: packed(name.as_bytes()), text: packed(text) };
        kernel.commit(|files| files[slot] = file)
    }
    pub fn delete(name: &str) -> usize {
        let mut kernel = kernel();
        let Some(slot) = kernel.at(name) else { return abi::ABSENT };
        kernel.commit(|files| files[slot] = NO_FILE)
    }
    pub fn rename(old: &str, new: &str) -> usize {
        let mut kernel = kernel();
        if !valid_name(new) { return abi::BAD_NAME }
        let Some(slot) = kernel.at(old) else { return abi::ABSENT };
        if kernel.at(new).is_some() { return abi::EXISTS }
        kernel.commit(|files| files[slot].name = packed(new.as_bytes()))
    }
    pub fn exit(kind: usize) { kernel().lines.push(format!("exit {kind}")) }
    pub fn layout(index: usize) { kernel().info.layout = index as u32 }
    pub fn log(text: &str) { kernel().lines.push(format!("log {text}")) }
    pub fn processor() -> ([u8; 12], bool, bool, bool) { (*b"AuthenticAMD", false, false, true) }
    pub fn table(kernel: &Kernel) -> Vec<String> {
        let live = kernel.files.iter().filter(|f| f.name[0] != 0);
        live.map(|f| format!("file {} {}", name_of(&f.name), String::from_utf8_lossy(text_bytes(f)))).collect()
    }
}

use sys::kernel;

fn leak<T: Clone>(value: T, count: usize) -> &'static mut [T] {
    Box::leak(vec![value; count].into_boxed_slice())
}

/// Copy only what the desktop asked to show, as the kernel does.
fn show(layers: &desk::Layers, display: &mut [u32], width: usize) -> usize {
    let mut pixels = 0;
    for area in std::mem::take(&mut kernel().shown) {
        assert!(area.x >= 0 && area.y >= 0 && area.w > 0 && area.h > 0, "bad rectangle {area:?}");
        for y in area.y..area.bottom() {
            let row = y as usize * width + area.x as usize;
            display[row..row + area.w as usize].copy_from_slice(&layers.screen[row..row + area.w as usize]);
        }
        pixels += area.area() as usize;
    }
    pixels
}

fn main() {
    let size: Vec<u32> = std::env::args().skip(1).map(|a| a.parse().unwrap()).collect();
    let (w, h) = (size[0], size[1]);
    (kernel().info.width, kernel().info.height) = (w, h);
    kernel().info.live = size.get(2).copied().unwrap_or(1);
    kernel().info.ticks = 100;
    kernel().print("MS5 test console\r\nms5> ");
    let count = (w * h) as usize;
    let mut layers = desk::Layers {
        screen: leak(0, count),
        wallpaper: leak(0, count),
        frosted: leak(0, count),
        work: leak(0, count),
        previews: leak(0, (sys::PREVIEW.0 * sys::PREVIEW.1) as usize * sys::PREVIEWS),
    };
    let mut display = vec![0x00ff_00ffu32; count];
    let mut started = None;
    let mut seen = 0;
    for line in std::io::stdin().lines() {
        let line = line.unwrap();
        let (command, rest) = line.split_once(' ').unwrap_or((&line, ""));
        let desk = started.get_or_insert_with(|| {
            let desk = Box::leak(Box::new(desk::Desk::new()));
            if command != "seed" {
                desk.start(&mut layers, leak(0, 4 << 20));
                desk.flush(&mut layers);
                show(&layers, &mut display, w as usize);
            }
            desk
        });
        let mut pixels = 0;
        match command {
            // Store a file, before startup or as a shell command would.
            "seed" | "store" => {
                let (name, text) = rest.split_once(' ').unwrap();
                assert_eq!(sys::save(name, text.as_bytes(), false), abi::OK);
                if command == "seed" {
                    started = None;
                    println!("ok");
                    continue;
                }
                kernel().print("");
            }
            "start" => {}
            "event" => desk.event(rest.parse().unwrap(), &mut layers),
            "wait" => {
                let ticks: u64 = rest.parse().unwrap();
                let mut kernel = kernel();
                kernel.info.ticks += ticks;
                kernel.info.cycles += ticks * 1000;
                kernel.info.idle_cycles += ticks * 700;
            }
            "print" => kernel().print(&rest.replace("\\n", "\r\n")),
            "files" => kernel().lines = { let k = kernel(); sys::table(&k) },
            "grid" => {
                let kernel = kernel();
                for row in kernel.cells.chunks(abi::CELL_STRIDE).take(kernel.console.rows as usize) {
                    let text: String = row.iter().map(|&c| char::from_u32(c as u32).unwrap()).collect();
                    println!("row {}", text.trim_end());
                }
            }
            "keys" => {
                let keys = std::mem::take(&mut kernel().keys);
                println!("keys {keys:?}");
            }
            "labels" => {
                // A full repaint must also reproduce what is on the display.
                kernel().labels = Some(Vec::new());
                desk.damage_all();
                desk.flush(&mut layers);
                let stale = |at: &usize| (display[*at] ^ layers.screen[*at]) & 0xff_ffff != 0;
                let wrong: Vec<usize> = (0..count).filter(stale).collect();
                if let (Some(first), Some(last)) = (wrong.first(), wrong.last()) {
                    let columns = wrong.iter().map(|at| at % w as usize);
                    let (left, right) = (columns.clone().min().unwrap(), columns.max().unwrap());
                    println!("stale {} pixels, columns {left} to {right}, rows {} to {}", wrong.len(), first / w as usize, last / w as usize);
                }
                for (area, text) in kernel().labels.take().unwrap() {
                    let (x, y) = area.center();
                    println!("label {x} {y} {} {} {text}", area.w, area.h);
                }
            }
            "shot" => {
                let mut out = format!("P6\n{w} {h}\n255\n").into_bytes();
                display.iter().for_each(|p| out.extend([(p >> 16) as u8, (p >> 8) as u8, *p as u8]));
                std::fs::write(rest, out).unwrap();
            }
            _ => panic!("unknown command {command}"),
        }
        let changes = kernel().console.changes;
        if desk.watching() && changes != seen {
            desk.console_changed();
        }
        seen = changes;
        desk.tick();
        desk.flush(&mut layers);
        pixels += show(&layers, &mut display, w as usize);
        for line in std::mem::take(&mut kernel().lines) {
            println!("{line}");
        }
        println!("ok {pixels}");
    }
}

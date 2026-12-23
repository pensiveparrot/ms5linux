//! Host harness. The same desktop runs over a stand-in kernel with overflow
//! checks on. It reads one command per line and answers on standard output.
#![allow(dead_code)]
mod abi;
mod apps;
#[path = "../boot/crc.rs"]
mod crc;
mod date;
mod decimal;
mod desk;
mod document;
mod emblem;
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
mod listing;
mod path;
mod picture;
mod rt;
mod shared;
mod sky;
#[path = "../boot/sheet.rs"]
mod sheet;
#[path = "../boot/term.rs"]
mod term;
mod tty;
mod typeface;
mod ui;
#[path = "../boot/text.rs"]
mod utf8;
#[path = "../boot/search.rs"]
mod search;
#[path = "../boot/vfs.rs"]
mod vfs;
#[path = "../boot/names.rs"]
mod names;
#[path = "../boot/volume.rs"]
mod volume;
mod wallpaper;

use utf8 as text;

/// Pages of the storage code come from the host's memory.
mod page {
    pub struct Page(Box<[u8; 4096]>);
    impl Page {
        pub fn new() -> Option<Self> { Some(Self(Box::new([0; 4096]))) }
    }
    /// Neighboring pages as one buffer.
    pub struct Run(Vec<u8>);
    impl Run {
        pub fn take(bytes: usize) -> Option<Self> { Some(Self(vec![0; bytes.div_ceil(4096).max(1) * 4096])) }
        pub fn view(&self) -> &[u8] { &self.0 }
        pub fn bytes(&mut self) -> &mut [u8] { &mut self.0 }
    }
    impl std::ops::Deref for Page {
        type Target = [u8; 4096];
        fn deref(&self) -> &[u8; 4096] { &self.0 }
    }
    impl std::ops::DerefMut for Page {
        fn deref_mut(&mut self) -> &mut [u8; 4096] { &mut self.0 }
    }
}

/// Same interface as sys.rs. Folders use the kernel's own storage code. Keep
/// the rules for settings files in step with boot/fs.rs.
mod sys {
    use crate::{
        abi::{self, File, Info, Request, FILE_COUNT},
        gfx::Rect,
        sheet::Sheet,
        path::Path,
        shared::{name_of, text_bytes, valid_name},
        vfs::{System, Tree},
        volume::{Block, Device, Volume},
    };
    use std::sync::{Mutex, MutexGuard};

    /// Home volume in memory, starting with the files of a new system.
    pub struct Store(std::collections::HashMap<u32, Box<Block>>);
    impl Device for Store {
        fn read(&mut self, block: u32, data: &mut Block) -> bool {
            *data = self.0.get(&block).map_or([0; 4096], |b| **b);
            true
        }
        fn write(&mut self, block: u32, data: &Block) -> bool {
            self.0.insert(block, Box::new(*data));
            true
        }
        fn flush(&mut self) -> bool { true }
        fn discard(&mut self, block: u32) { self.0.remove(&block); }
    }

    impl Store {
        pub fn flip(&mut self, block: u32) { self.0.get_mut(&block).unwrap()[80] ^= 1 }
        pub fn flip_all(&mut self) {
            self.0.iter_mut().filter(|(block, _)| !matches!(block, 0 | 256)).for_each(|(_, data)| data[80] ^= 1);
        }
    }

    pub fn volume() -> Box<Volume<Store>> {
        let mut blocks = std::collections::HashMap::new();
        for record in include_bytes!("../build/home.bin").chunks_exact(4100) {
            blocks.insert(u32::from_le_bytes(record[..4].try_into().unwrap()), Box::new(record[4..].try_into().unwrap()));
        }
        let mut volume = Box::new(Volume::new(Store(blocks)));
        volume.mount(65_536).unwrap();
        volume
    }

    pub const PREVIEW: (i32, i32) = (320, 210);
    pub const PREVIEWS: usize = 8;
    pub const NO_INFO: Info = Info {
        width: 0, height: 0, live: 1, layout: 0, ticks: 0, cycles: 0, idle_cycles: 0,
        // 14:05:09 on 22 December 2026.
        clock: 9 | 5 << 8 | 14 << 16 | 22 << 24 | 12 << 32 | 2026 << 40,
        free_frames: 180_000, total_frames: 250_000, arena_bytes: 25_000_000,
        keyboard_irqs: 12, pointer_irqs: 345, serial_irqs: 6, storage_irqs: 0,
        lost_events: 0, children: 0, pointer: 2, reserved: 0, home: 0,
    };
    const NO_FILE: File = File { name: [0; 16], text: [0; 240] };

    pub struct Kernel {
        pub info: Info,
        pub files: [File; FILE_COUNT],
        pub previous: [File; FILE_COUNT],
        pub generation: u32,
        pub older: bool,
        /// Text size, contrast and the count of changes. The rest comes from the sheet.
        pub console: abi::Console,
        /// The same terminal as in the kernel.
        pub sheet: Sheet,
        pub keys: Vec<u32>,
        pub shown: Vec<Rect>,
        pub lines: Vec<String>,
        pub labels: Option<Vec<(Rect, String)>>,
        pub home: Option<Box<Volume<Store>>>,
        pub wanted: Option<Path>,
        pub tasks: Vec<abi::Task>,
    }
    unsafe impl Send for Kernel {}
    static KERNEL: Mutex<Kernel> = Mutex::new(Kernel {
        info: NO_INFO,
        files: [NO_FILE; FILE_COUNT],
        previous: [NO_FILE; FILE_COUNT],
        generation: 0,
        older: false,
        console: abi::Console { cols: 80, rows: 24, x: 0, y: 0, scale: 1, contrast: 0, changes: 1, flags: 0, back: 0, past: 0 },
        sheet: Sheet::NEW,
        keys: Vec::new(),
        shown: Vec::new(),
        lines: Vec::new(),
        labels: None,
        home: None,
        wanted: None,
        tasks: Vec::new(),
    });

    pub fn kernel() -> MutexGuard<'static, Kernel> {
        KERNEL.lock().unwrap()
    }

    impl Kernel {
        /// Text of the system itself, as the shell prints it.
        pub fn print(&mut self, text: &str) {
            self.sheet.write(text.as_bytes(), true, true, &mut |_| ());
            self.console.changes += 1;
        }

        /// Output of a program. What the terminal answers counts as typed.
        pub fn program(&mut self, text: &str) {
            let mut answer = Vec::new();
            self.sheet.write(text.as_bytes(), false, true, &mut |bytes| answer.extend_from_slice(bytes));
            self.keys.extend(answer.into_iter().map(u32::from));
            self.console.changes += 1;
        }

        /// The shell shows its prompt again and tidies up after a program.
        pub fn calm(&mut self) {
            self.sheet.calm();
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

    impl System for Kernel {
        fn each(&self, older: bool, visit: &mut dyn FnMut(&[u8], &[u8])) {
            let source = if older { &self.previous } else { &self.files };
            for file in source.iter().filter(|f| f.name[0] != 0) {
                visit(name_of(&file.name).as_bytes(), text_bytes(file));
            }
        }
        fn change(&mut self, op: usize, arg: usize, record: &[u8; 256]) -> usize {
            let (name, body) = (name_of(&record[..16]), &record[16..]);
            match op {
                abi::SAVE => self.save(name, &body[..arg & 0xffff], arg & abi::CREATE != 0),
                abi::DELETE => self.delete(name),
                _ => self.rename(name, name_of(&body[..16])),
            }
        }
    }

    pub fn tree(op: usize, request: &mut Request, buffer: &mut [u8]) -> usize {
        let mut kernel = kernel();
        let mut home = kernel.home.take().expect("the home volume is mounted");
        home.now = crate::date::seconds(kernel.info.clock) + kernel.info.ticks / 62;
        let result = Tree { system: &mut *kernel, home: &mut home }.serve(op, request, buffer);
        kernel.home = Some(home);
        result
    }
    pub fn opened() -> Option<Path> { kernel().wanted.take() }
    pub fn tasks() -> [abi::Task; abi::TASK_COUNT] {
        let mut tasks = [abi::NO_TASK; abi::TASK_COUNT];
        tasks.iter_mut().zip(&kernel().tasks).for_each(|(slot, task)| *slot = *task);
        tasks
    }
    pub fn end(number: u32) -> bool {
        let mut kernel = kernel();
        let before = kernel.tasks.len();
        kernel.tasks.retain(|task| task.number != number);
        kernel.lines.push(format!("log end {number}"));
        kernel.tasks.len() != before
    }
    pub fn info() -> Info {
        let mut kernel = kernel();
        kernel.info.home = kernel.home.as_ref().map_or(0, |home| home.generation());
        kernel.info
    }
    pub fn ticks() -> u64 { kernel().info.ticks }
    pub fn present(area: Rect) { kernel().shown.push(area) }
    pub fn drawn(area: Rect, text: &str) {
        if let Some(labels) = &mut kernel().labels {
            labels.push((area, text.into()));
        }
    }
    pub fn console() -> (abi::Console, &'static [u16], &'static [u16]) {
        let kernel = kernel();
        let sheet = &kernel.sheet;
        let cursor = sheet.cursor();
        let (x, y) = cursor.unwrap_or((0, 0));
        let state = abi::Console {
            cols: sheet.cols as u32,
            rows: sheet.rows as u32,
            x: x as u32,
            y: y as u32,
            flags: if cursor.is_none() { abi::CURSOR_HIDDEN } else { 0 } | if sheet.second { abi::WHOLE_SCREEN } else { 0 },
            back: sheet.back() as u32,
            past: sheet.held() as u32,
            ..kernel.console
        };
        // The rows that the view shows, as the kernel copies them.
        let mut cells = vec![0u16; abi::CELL_STRIDE * abi::CELL_ROWS];
        let mut looks = cells.clone();
        for y in 0..sheet.rows {
            let mut row = sheet.seen(y).iter();
            for x in 0..abi::CELL_STRIDE {
                let cell = row.next().copied().unwrap_or(crate::sheet::BLANK);
                cells[y * abi::CELL_STRIDE + x] = cell.glyph;
                looks[y * abi::CELL_STRIDE + x] = u16::from(cell.look.ink) | u16::from(cell.look.paper) << 8;
            }
        }
        (state, cells.leak(), looks.leak())
    }
    pub fn view_console(back: u32) {
        let kernel = &mut *kernel();
        if kernel.sheet.view(back as usize) {
            kernel.console.changes += 1;
        }
    }
    pub fn resize_console(cols: i32, rows: i32) {
        let kernel = &mut *kernel();
        kernel.sheet.reshape(cols as usize, rows as usize);
        kernel.console.changes += 1;
    }
    pub fn send_key(code: u32) {
        let mut kernel = kernel();
        kernel.keys.push(code);
        // Whoever types wants to see where the letters go.
        if kernel.sheet.view(0) {
            kernel.console.changes += 1;
        }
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
    impl Kernel {
        fn save(&mut self, name: &str, text: &[u8], create: bool) -> usize {
            let clean = std::str::from_utf8(text).is_ok_and(|t| t.chars().all(|c| c == '\u{2028}' || crate::utf8::printable(c)));
            let found = self.at(name);
            if !valid_name(name) { return abi::BAD_NAME }
            if text.is_empty() || text.len() > abi::TEXT_BYTES || !clean { return abi::BAD_TEXT }
            if create && found.is_some() { return abi::EXISTS }
            let Some(slot) = found.or_else(|| self.files.iter().position(|f| f.name[0] == 0)) else { return abi::FULL };
            let file = File { name: packed(name.as_bytes()), text: packed(text) };
            self.commit(|files| files[slot] = file)
        }
        fn delete(&mut self, name: &str) -> usize {
            let Some(slot) = self.at(name) else { return abi::ABSENT };
            self.commit(|files| files[slot] = NO_FILE)
        }
        fn rename(&mut self, old: &str, new: &str) -> usize {
            if !valid_name(new) { return abi::BAD_NAME }
            let Some(slot) = self.at(old) else { return abi::ABSENT };
            if self.at(new).is_some() { return abi::EXISTS }
            self.commit(|files| files[slot].name = packed(new.as_bytes()))
        }
    }
    pub fn save(name: &str, text: &[u8], create: bool) -> usize { kernel().save(name, text, create) }
    pub fn delete(name: &str) -> usize { kernel().delete(name) }
    pub fn rename(old: &str, new: &str) -> usize { kernel().rename(old, new) }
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

/// Every item under /home with its text, or folder.
fn home_items(path: path::Path, out: &mut Vec<String>) {
    let mut buffer = vec![0; 1 << 20];
    let mut request = abi::Request { path, ..abi::NO_REQUEST };
    assert_eq!(sys::tree(abi::LIST, &mut request, &mut buffer), abi::OK);
    let mut rest = &buffer[..request.size as usize];
    while let Some((item, name, note, later)) = abi::Item::unpack(rest) {
        let child = path.join(name).unwrap();
        let shown = String::from_utf8_lossy(child.as_bytes()).into_owned();
        if item.kind == abi::DIRECTORY {
            out.push(format!("item {shown}\t{}", String::from_utf8_lossy(note)));
            home_items(child, out);
        } else {
            let mut data = vec![0; item.size as usize + 1];
            let mut request = abi::Request { path: child, ..abi::NO_REQUEST };
            assert_eq!(sys::tree(abi::READ, &mut request, &mut data), abi::OK);
            data.truncate(request.length as usize);
            let text = String::from_utf8_lossy(&data).replace('\\', "\\\\").replace('\n', "\\n").replace('\r', "\\r");
            out.push(format!("item {shown}\t{}\t{text}", String::from_utf8_lossy(note)));
        }
        rest = later;
    }
}

fn main() {
    kernel().home = Some(sys::volume());
    let size: Vec<u32> = std::env::args().skip(1).map(|a| a.parse().unwrap()).collect();
    let (w, h) = (size[0], size[1]);
    (kernel().info.width, kernel().info.height) = (w, h);
    kernel().info.live = size.get(2).copied().unwrap_or(1);
    kernel().info.ticks = 100;
    kernel().sheet.start(80, 24);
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
            if !command.starts_with("seed") {
                desk.start(&mut layers, leak(0, 4 << 20), desk::Documents::new(&mut |bytes| leak(0, bytes)));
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
            // One operation on the file tree, as a shell command would do it.
            "seedtree" | "tree" => {
                let parts: Vec<&str> = rest.split('\t').collect();
                let path = |i: usize| parts.get(i).map_or(path::Path::TOP, |p| path::Path::from(p.as_bytes()));
                let mut data = parts.get(2).unwrap_or(&"").replace("\\n", "\n").replace("\\r", "\r").into_bytes();
                let mut request = abi::Request { path: path(1), other: path(2), ..abi::NO_REQUEST };
                let op = match parts[0] {
                    "write" => abi::WRITE,
                    "bytes" => {
                        data = parts[2].split(' ').map(|n| n.parse().unwrap()).collect();
                        abi::WRITE
                    }
                    "fill" => {
                        data = vec![b'x'; parts[2].parse().unwrap()];
                        abi::WRITE
                    }
                    "folder" => abi::FOLDER,
                    "move" => abi::MOVE,
                    "remove" => abi::REMOVE,
                    other => panic!("{other}"),
                };
                assert_eq!(sys::tree(op, &mut request, &mut data), abi::OK, "{rest}");
                if command == "seedtree" {
                    started = None;
                    println!("ok");
                    continue;
                }
                kernel().print("");
            }
            // Flip one bit of each block and mount again, as after damage on a disk.
            "damage" => {
                let mut home = kernel().home.take().unwrap();
                match rest.parse() {
                    Ok(block) => home.device.flip(block),
                    Err(_) => home.device.flip_all(), // both headers stay whole
                }
                home.mount(65_536).unwrap();
                kernel().home = Some(home);
                started = None;
                println!("ok");
                continue;
            }
            // A crashed desktop starts again over the same files.
            "restart" => {
                started = None;
                println!("ok");
                continue;
            }
            "open" => {
                kernel().wanted = Some(path::Path::from(rest.as_bytes()));
                desk.event(abi::OPEN, &mut layers);
            }
            "home" => {
                let mut items = Vec::new();
                home_items(path::Path::from(b"/home"), &mut items);
                kernel().lines = items;
            }
            "event" => desk.event(rest.parse().unwrap(), &mut layers),
            // The kernel handles F1, F3 and F4 itself.
            "layout" => kernel().info.layout = rest.parse().unwrap(),
            "wait" => {
                let ticks: u64 = rest.parse().unwrap();
                let mut kernel = kernel();
                kernel.info.ticks += ticks;
                kernel.info.cycles += ticks * 1000;
                kernel.info.idle_cycles += ticks * 700;
            }
            "task" => {
                // A program that seems to run: number, megabytes, busy, name.
                let mut words = rest.splitn(4, ' ');
                let mut number = || words.next().unwrap().parse::<u64>().unwrap();
                let (id, bytes, busy) = (number() as u32, number() << 20, number() as u32);
                let mut name = [0; 32];
                name.iter_mut().zip(words.next().unwrap().bytes()).for_each(|(slot, byte)| *slot = byte);
                kernel().tasks.push(abi::Task { number: id, parent: 1, threads: 1, busy, bytes, name });
            }
            "clock" => {
                let (hour, minute) = rest.split_once(' ').unwrap();
                let clock = &mut kernel().info.clock;
                *clock = *clock & !0xffff00 | minute.parse::<u64>().unwrap() << 8 | hour.parse::<u64>().unwrap() << 16;
            }
            "front" => {
                let area = desk.front_area();
                println!("front {} {} {} {}", area.x, area.y, area.w, area.h);
            }
            // Text of the shell, and output of a program with the sequences
            // of a terminal. An escape is written as \e.
            "print" => kernel().print(&rest.replace("\\n", "\r\n").replace("\\e", "\x1b")),
            "program" => kernel().program(&rest.replace("\\n", "\n").replace("\\e", "\x1b")),
            "calm" => kernel().calm(),
            "look" => {
                // Ink and paper of one cell: column and row.
                let (x, y) = rest.split_once(' ').unwrap();
                let cell = kernel().sheet.seen(y.parse().unwrap())[x.parse::<usize>().unwrap()];
                println!("look {} {}", cell.look.ink, cell.look.paper);
            }
            // How many rows the view is moved back, and how many scrolled away.
            "view" => {
                let kernel = kernel();
                println!("view {} {}", kernel.sheet.back(), kernel.sheet.held());
            }
            "files" => kernel().lines = { let k = kernel(); sys::table(&k) },
            "grid" => {
                let kernel = kernel();
                for y in 0..kernel.sheet.rows {
                    let text: String = kernel.sheet.seen(y).iter().map(|cell| char::from_u32(cell.glyph.max(32) as u32).unwrap()).collect();
                    println!("row {}", text.trim_end());
                }
            }
            "keys" => {
                let keys = std::mem::take(&mut kernel().keys);
                println!("keys {keys:?}");
            }
            "labels" => {
                // A full repaint must also reproduce what is on the display,
                // with every line of the note laid out again.
                desk.apps.notes.doc.forget_lines();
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

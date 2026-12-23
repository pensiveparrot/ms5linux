//! State and services that every application window can use.
use crate::{
    abi::{self, File, Info, FILE_COUNT, NAME_BYTES},
    edit::Text,
    icons::Icon,
    path::Path,
    sys,
    typeface::text_of,
};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum App {
    Files,
    Notes,
    Terminal,
    Machines,
    Calculator,
    Settings,
    Monitor,
    Welcome,
}

pub const APP_COUNT: usize = 8;

pub struct About {
    pub app: App,
    pub name: &'static str,
    pub hint: &'static str,
    pub icon: Icon,
    /// Preferred and smallest content sizes before interface scaling.
    pub size: (i32, i32),
    pub least: (i32, i32),
}

pub const APPS: [About; APP_COUNT] = [
    About { app: App::Files, name: "Files", hint: "Browse, search and organize your files", icon: Icon::Files, size: (900, 540), least: (560, 330) },
    About { app: App::Notes, name: "Notepad", hint: "Write notes and edit text files", icon: Icon::Notes, size: (680, 480), least: (480, 280) },
    About { app: App::Terminal, name: "Terminal", hint: "The full ms5linux command shell", icon: Icon::Terminal, size: (742, 556), least: (380, 200) },
    About { app: App::Machines, name: "Virtual Machines", hint: "Plan machines and check resources", icon: Icon::Machines, size: (780, 480), least: (620, 400) },
    About { app: App::Calculator, name: "Calculator", hint: "Exact decimals and programmer mode", icon: Icon::Calculator, size: (340, 470), least: (320, 430) },
    About { app: App::Settings, name: "Settings", hint: "Wallpaper, text size, pointer, keyboard", icon: Icon::Settings, size: (760, 560), least: (560, 380) },
    About { app: App::Monitor, name: "Task Manager", hint: "Monitor programs, processor and memory", icon: Icon::Monitor, size: (620, 460), least: (500, 380) },
    About { app: App::Welcome, name: "Welcome", hint: "Tour and keyboard shortcuts", icon: Icon::Dragon, size: (640, 470), least: (560, 430) },
];

impl App {
    pub fn about(self) -> &'static About {
        APPS.iter().find(|a| a.app == self).unwrap_or(&APPS[0])
    }
}

pub type Name = [u8; NAME_BYTES];

pub fn name_of(name: &[u8]) -> &str {
    text_of(name.split(|&b| b == 0).next().unwrap_or_default())
}

pub fn pack(name: &str) -> Name {
    let mut out = [0; NAME_BYTES];
    for (slot, byte) in out.iter_mut().zip(name.bytes()) {
        *slot = byte;
    }
    out
}

#[derive(Clone, Copy, PartialEq)]
pub enum Tone {
    Good,
    Bad,
}

#[derive(Clone, Copy)]
pub enum Request {
    None,
    Open(App),
    Close(App),
    /// Open a file in Notepad.
    Edit(Path),
    /// Start an empty note for this folder, or for the documents.
    Compose(Option<Path>),
    /// Show a folder in Files, or the folder of a file.
    Show(Path),
    /// Show one plan in Virtual Machines.
    Plan(Name),
    /// Type a command into the terminal and show it.
    Command(&'static str),
    /// Run a program made for another system in the terminal.
    Run(Path),
    Toast(Text, Tone),
    /// Rebuild fonts, colors and the wallpaper after a settings change.
    Restyle,
    /// Show the next wallpaper.
    Background,
    Repaint,
    Layout(usize),
    Power,
    Console,
}

#[derive(Clone, Copy, PartialEq)]
pub struct Settings {
    pub wallpaper: usize,
    pub percent: i32,
    pub contrast: bool,
    pub speed: i32,
    pub swap: bool,
    pub seconds: bool,
    pub icons: bool,
    /// Installed systems open the desktop at startup. The kernel reads this.
    pub start: bool,
}

/// Interface sizes in percent.
pub const SCALES: [i32; 4] = [100, 125, 150, 200];
pub const SETTINGS_FILE: &str = "desktop.cfg";
const SETTINGS_TAG: &str = "MS5DESKTOP1";

impl Settings {
    pub const DEFAULT: Self = Self { wallpaper: 5, percent: 100, contrast: false, speed: 5, swap: false, seconds: false, icons: true, start: false };

    pub fn encode(&self) -> Text {
        let mut out = Text::EMPTY;
        out.push(SETTINGS_TAG);
        for (key, value) in [
            (" wallpaper=", self.wallpaper as u64), (" scale=", self.percent as u64),
            (" contrast=", self.contrast as u64), (" speed=", self.speed as u64),
            (" swap=", self.swap as u64), (" seconds=", self.seconds as u64),
            (" icons=", self.icons as u64), (" start=", self.start as u64),
        ] {
            out.push(key).number(value);
        }
        out
    }

    /// Reject the whole record if any field is unknown or out of range.
    pub fn decode(text: &str) -> Option<Self> {
        let mut settings = Self::DEFAULT;
        let mut words = text.as_bytes().split(|&b| b == b' ');
        if words.next()? != SETTINGS_TAG.as_bytes() {
            return None;
        }
        for word in words {
            let mut pair = word.splitn(2, |&b| b == b'=');
            let (key, digits) = (pair.next()?, pair.next()?);
            let value = number(digits)?;
            let flag = || if value < 2 { Some(value == 1) } else { None };
            match key {
                b"wallpaper" if value < crate::wallpaper::NAMES.len() as u32 => settings.wallpaper = value as usize,
                b"scale" if SCALES.contains(&(value as i32)) => settings.percent = value as i32,
                b"speed" if (1..=10).contains(&value) => settings.speed = value as i32,
                b"contrast" => settings.contrast = flag()?,
                b"swap" => settings.swap = flag()?,
                b"seconds" => settings.seconds = flag()?,
                b"icons" => settings.icons = flag()?,
                b"start" => settings.start = flag()?,
                _ => return None,
            }
        }
        Some(settings)
    }
}

pub fn number(digits: &[u8]) -> Option<u32> {
    if digits.is_empty() || digits.len() > 9 || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    Some(digits.iter().fold(0, |n, &b| n * 10 + (b - b'0') as u32))
}

/// What a file holds, judged by its versioned prefix.
#[derive(Clone, Copy, PartialEq)]
pub enum Content {
    Text,
    Plan,
    Disk,
    Config,
}

pub fn content(text: &[u8]) -> Content {
    if text.starts_with(b"MS5VM001 ") {
        Content::Plan
    } else if text.starts_with(b"MS5RAM01") || text.starts_with(b"MS5RAM02") {
        Content::Disk
    } else if text.starts_with(b"MS5DISPLAY1 ") || text.starts_with(b"MS5LAYOUT1 ") || text.starts_with(b"MS5DESKTOP1") {
        Content::Config
    } else {
        Content::Text
    }
}

impl Content {
    pub fn describe(self) -> (&'static str, Icon) {
        match self {
            Self::Text => ("Text note", Icon::Document),
            Self::Plan => ("Virtual machine plan", Icon::Plan),
            Self::Disk => ("Disk archive part", Icon::DiskImage),
            Self::Config => ("Settings", Icon::Config),
        }
    }
}

/// Kind of an item under /home, judged by its name.
pub fn sort_of(folder: bool, name: &str) -> (&'static str, Icon) {
    if folder {
        return ("Folder", Icon::Folder);
    }
    let dot = name.bytes().rposition(|b| b == b'.').filter(|&i| i != 0);
    let suffix = dot.and_then(|i| name.get(i + 1..)).unwrap_or_default();
    let known = |list: &[&str]| list.iter().any(|s| s.eq_ignore_ascii_case(suffix));
    if dot.is_none() || known(&["txt", "md", "log", "cfg", "csv", "ini", "json", "xml", "html", "rs", "py", "c", "h", "sh"]) {
        ("Text file", Icon::Document)
    } else {
        ("File", Icon::Blank)
    }
}

/// What went wrong with a file, in words the user can act on.
pub fn problem(result: usize) -> &'static str {
    match result {
        abi::BAD_NAME => "That name is not allowed. Avoid slashes and spaces at the ends.",
        abi::EXISTS => "That name is already in use.",
        abi::ABSENT => "The item no longer exists.",
        abi::FULL => "There is not enough free space. Empty the trash or delete something.",
        abi::BAD_TEXT => "A settings file needs 1 to 240 bytes of text.",
        abi::NOT_FOLDER => "Part of that path is not a folder.",
        abi::IS_FOLDER => "That name belongs to a folder.",
        abi::NOT_EMPTY => "The folder is not empty.",
        abi::INSIDE => "A folder cannot go into itself.",
        abi::LONG_PATH => "The path would be too long.",
        abi::TOO_LARGE => "The contents are too large for that place.",
        abi::READ_ONLY => "The files are read-only right now.",
        abi::DAMAGED => "The stored data is damaged, so nothing was opened.",
        abi::NO_MEMORY => "There is not enough free memory.",
        abi::CHANGED => "Another program changed the file.",
        abi::SETTINGS_ONLY => "This place only holds settings files of up to 240 bytes.",
        abi::NO_VOLUME => "This session has no home folder.",
        _ => "The system refused the request.",
    }
}

const NO_FILE: File = File { name: [0; NAME_BYTES], text: [0; abi::TEXT_BYTES] };
pub const HISTORY: usize = 90;

pub struct Shared {
    pub info: Info,
    pub files: [File; FILE_COUNT],
    pub previous: [File; FILE_COUNT],
    pub generation: u32,
    pub has_previous: bool,
    pub settings: Settings,
    pub cpu_load: [u8; HISTORY],
    pub memory_load: [u8; HISTORY],
    pub busy: u32,
    /// The program that is selected in the Task Manager.
    pub task: u32,
    /// Small copies of the wallpapers, painted when Settings first opens.
    pub thumbs: &'static mut [u32],
    pub painted: bool,
    /// Tsukiyo for the welcome window.
    pub face: &'static mut [u32],
    pub faced: bool,
    requests: [Request; 8],
    waiting: usize,
}

impl Shared {
    pub const fn new() -> Self {
        Self {
            info: sys::NO_INFO,
            files: [NO_FILE; FILE_COUNT],
            previous: [NO_FILE; FILE_COUNT],
            generation: 0,
            has_previous: false,
            settings: Settings::DEFAULT,
            cpu_load: [0; HISTORY],
            memory_load: [0; HISTORY],
            busy: 0,
            task: 0,
            thumbs: &mut [],
            painted: false,
            face: &mut [],
            faced: false,
            requests: [const { Request::None }; 8],
            waiting: 0,
        }
    }

    /// Largest interface size up to the wanted one that this display can show.
    /// Every window works in 640 by 400 units.
    pub fn fit(&self, percent: i32) -> i32 {
        let most = (self.info.width as i32 * 100 / 640).min(self.info.height as i32 * 100 / 400);
        SCALES.iter().rev().copied().find(|&s| s <= percent && s <= most).unwrap_or(100)
    }

    pub fn hour(&self) -> u32 {
        (self.info.clock >> 16 & 255) as u32
    }

    pub fn ask(&mut self, request: Request) {
        if let Some(slot) = self.requests.get_mut(self.waiting) {
            *slot = request;
            self.waiting += 1;
        }
    }

    pub fn take(&mut self) -> Option<Request> {
        if self.waiting == 0 {
            return None;
        }
        let first = self.requests[0];
        for i in 1..self.requests.len() {
            if let (Some(next), true) = (self.requests.get(i).copied(), i < self.waiting) {
                if let Some(slot) = self.requests.get_mut(i - 1) {
                    *slot = next;
                }
            }
        }
        self.waiting -= 1;
        Some(first)
    }

    pub fn toast(&mut self, tone: Tone, parts: &[&str]) {
        let mut text = Text::EMPTY;
        for part in parts {
            text.push(part);
        }
        self.ask(Request::Toast(text, tone));
    }

    /// Where a save ends up, in words the user can act on.
    pub fn kept(&self) -> &'static str {
        if self.info.live != 0 { "Kept in RAM until shutdown" } else { "Written to disk" }
    }

    /// Copy the current settings tables and note changes under /home.
    pub fn refresh(&mut self) {
        self.generation = sys::files(&mut self.files, &mut self.previous, &mut self.has_previous);
        self.info = sys::info();
    }

    /// Where a new note goes unless the user picks another folder.
    pub fn documents(&self) -> Path {
        let folder = Path::from(b"/home/Documents");
        let mut request = abi::Request { path: folder, ..abi::NO_REQUEST };
        if sys::tree(abi::STAT, &mut request, &mut []) == abi::OK && request.kind == abi::DIRECTORY {
            folder
        } else {
            Path::from(if self.info.home != 0 { b"/home" } else { b"/" })
        }
    }

    /// Report a failed file operation.
    pub fn complain(&mut self, result: usize) {
        self.toast(Tone::Bad, &[problem(result)]);
    }

    pub fn find(&self, name: &str) -> Option<&File> {
        self.files.iter().find(|f| f.name[0] != 0 && name_of(&f.name) == name)
    }

    pub fn settings_used(&self) -> (u32, u32) {
        let files = self.files.iter().filter(|f| f.name[0] != 0);
        files.fold((0, 0), |(count, bytes), f| (count + 1, bytes + text_bytes(f).len() as u32))
    }

    /// Report a file call to the user. Returns true on success.
    pub fn outcome(&mut self, result: usize, done: &str, name: &str) -> bool {
        self.refresh();
        if result == abi::OK {
            let kept = self.kept();
            self.toast(Tone::Good, &[done, " ", name, ". ", kept, "."]);
            return true;
        }
        self.toast(Tone::Bad, &[match result {
            abi::BAD_NAME => "Use 1 to 16 letters, digits, dots, dashes or underscores.",
            abi::FULL => "All 32 settings files are in use. Delete one first.",
            _ => problem(result),
        }]);
        false
    }
}

pub fn text_bytes(file: &File) -> &[u8] {
    file.text.split(|&b| b == 0).next().unwrap_or_default()
}

/// Names that settings files and machine plans can have.
pub fn valid_name(name: &str) -> bool {
    crate::path::setting_ok(name.as_bytes())
}

/// Names that a new item in this folder can have.
pub fn allowed(folder: &Path, name: &str) -> bool {
    if folder.in_home() { crate::path::name_ok(name.as_bytes()) } else { valid_name(name) }
}

//! Shell commands for folders and files. Names resolve against the current
//! folder. The shell offers every line here first and falls back to the
//! commands for settings files.
use crate::{
    abi::{self, Item, Request},
    date,
    foreign::{self, Program},
    frames::Run,
    fs::{lines, Root},
    handles::{self, Text, NO_TEXT},
    loader,
    path::Path,
    schedule,
    serial::print,
    text,
    vfs::{self, decimal, tally},
};

/// Bytes of text one pipeline can hold, and rows shown before it stops.
const TEXT: usize = 4 << 20;
const SHOWN: usize = 500;
const COMMANDS: &[u8] = b"cd mkdir rmdir touch tree trash open check";
/// Commands whose arguments complete as names in the current folder.
const NAMED: &[u8] = b"cd mkdir rmdir touch tree trash open ls cat cp mv rm stat du find head tail wc sort grep edit new write append";

/// Commands of the shell itself. They come before programs with the same name.
const OWN: &[u8] = b"menu files deleted recover new edit xargs preview replace previous restore revert rollback repair vm apps run pair calc \
display layout irqs mem ticks trace jobs fg bg probe probe-restart probe-desktop halt shutdown desktop console help pwd clear ls cat cp mv rm stat du df \
head tail wc sort write append find grep";
/// Stages of a pipeline that the shell does itself.
const FILTERS: &[u8] = b"sort head tail paste grep cut wc sed xargs awk uniq";
/// Folders with programs that need no path.
const PLACES: [&[u8]; 6] = [b"/home/Programs", b"/home/Linux/usr/local/bin", b"/home/Linux/usr/bin", b"/home/Linux/bin", b"/home/Linux/usr/sbin", b"/home/Linux/sbin"];

fn listed(list: &[u8], name: &[u8]) -> bool {
    list.split(|&b| b == b' ').any(|own| own == name)
}

/// A pipeline that goes on when its programs have ended: the stages that are
/// left, and the file for the result.
struct Job {
    waiting: bool,
    rest: [u8; 240],
    used: usize,
    target: Option<(Path, bool)>,
}
static mut JOB: Job = Job { waiting: false, rest: [0; 240], used: 0, target: None };

/// Words of a command. Quotes and backslashes keep spaces and signs.
struct Words {
    text: [u8; 240],
    ends: [usize; 32],
    count: usize,
}

/// Follows quoting while a line is read from left to right.
#[derive(Default)]
struct Quotes {
    open: u8,
    escaped: bool,
}

impl Quotes {
    /// Returns true if the byte is ordinary text and false if it is quoting.
    /// The second value tells whether spaces and signs have no meaning here.
    fn feed(&mut self, byte: u8) -> (bool, bool) {
        if core::mem::take(&mut self.escaped) {
            return (true, true);
        }
        match byte {
            b'\\' if self.open != b'\'' => self.escaped = true,
            b'"' | b'\'' if self.open == 0 => self.open = byte,
            _ if self.open == byte => self.open = 0,
            _ => return (true, self.open != 0),
        }
        (false, true)
    }
}

impl Words {
    /// None for an unfinished quote or too many words.
    fn parse(line: &[u8]) -> Option<Self> {
        let mut words = Self { text: [0; 240], ends: [0; 32], count: 0 };
        let (mut used, mut inside, mut quotes) = (0usize, false, Quotes::default());
        for &byte in line {
            let (plain, kept) = quotes.feed(byte);
            if byte == b' ' && !kept {
                if core::mem::take(&mut inside) {
                    words.end(used)?;
                }
                continue;
            }
            inside = true;
            if plain {
                *words.text.get_mut(used)? = byte;
                used = used.wrapping_add(1);
            }
        }
        if inside {
            words.end(used)?;
        }
        (quotes.open == 0 && !quotes.escaped).then_some(words)
    }

    fn end(&mut self, at: usize) -> Option<()> {
        *self.ends.get_mut(self.count)? = at;
        self.count = self.count.wrapping_add(1);
        Some(())
    }

    fn get(&self, index: usize) -> Option<&[u8]> {
        if index >= self.count {
            return None;
        }
        let start = if index == 0 { 0 } else { *self.ends.get(index.wrapping_sub(1))? };
        self.text.get(start..*self.ends.get(index)?)
    }

    /// Words after the command that are not options.
    fn args(&self) -> impl Iterator<Item = &[u8]> {
        (1..32).map_while(|i| self.get(i)).filter(|w| !w.starts_with(b"-") || w.len() == 1)
    }

    fn has(&self, option: u8) -> bool {
        (1..32).map_while(|i| self.get(i)).any(|w| w.starts_with(b"-") && w.iter().skip(1).any(|&b| b == option))
    }
}

/// Paths that a command names, one per line. A name with * or ? stands for
/// every match in its folder, in name order.
struct Targets {
    run: Run,
    used: usize,
    count: usize,
}

impl Targets {
    fn add(&mut self, path: &Path) -> Option<()> {
        let size = path.as_bytes().len().wrapping_add(1);
        let room = self.run.bytes().get_mut(self.used..self.used.wrapping_add(size))?;
        for (slot, byte) in room.iter_mut().zip(path.as_bytes().iter().chain(b"\n")) {
            *slot = *byte;
        }
        self.used = self.used.wrapping_add(size);
        self.count = self.count.wrapping_add(1);
        Some(())
    }

    fn paths(&self) -> impl Iterator<Item = Path> + '_ {
        let text = self.run.view().get(..self.used).unwrap_or_default();
        text.split(|&b| b == b'\n').filter(|line| !line.is_empty()).map(Path::from)
    }
}

/// Match a name against a pattern where * is any text and ? one character.
fn fits(name: &[u8], pattern: &[u8]) -> bool {
    let (mut name, mut pattern) = (name, pattern);
    let mut retry: Option<(&[u8], &[u8])> = None;
    loop {
        match (pattern.split_first(), name.split_first()) {
            (Some((b'*', rest)), _) => {
                retry = Some((rest, name));
                pattern = rest;
            }
            (Some((b'?', rest)), Some((_, later))) => {
                let more = later.iter().take_while(|&&b| b & 0xc0 == 0x80);
                name = later.get(tally(more)..).unwrap_or_default();
                pattern = rest;
            }
            (Some((a, rest)), Some((b, later))) if a == b => (pattern, name) = (rest, later),
            (None, None) => return true,
            _ => {
                // Let the last star take one more byte.
                let Some((rest, [_, later @ ..])) = retry else { return false };
                retry = Some((rest, later));
                (pattern, name) = (rest, later);
            }
        }
    }
}

/// Split at the first sign outside quotes.
fn cut(line: &[u8], sign: u8) -> (&[u8], Option<&[u8]>) {
    let mut quotes = Quotes::default();
    for (at, &byte) in (0..line.len()).zip(line) {
        let (_, kept) = quotes.feed(byte);
        if byte == sign && !kept {
            if let Some((left, right)) = line.split_at_checked(at) {
                return (left.trim_ascii(), right.get(1..));
            }
        }
    }
    (line.trim_ascii(), None)
}

fn is_path(word: &[u8]) -> bool {
    word == b"~" || word.iter().any(|&b| b == b'/')
}

type Reply = Result<(), &'static [u8]>;

pub fn explain(result: usize) -> &'static [u8] {
    match result {
        abi::BAD_NAME => b"error: invalid name\r\n",
        abi::EXISTS => b"error: exists\r\n",
        abi::ABSENT => b"error: absent\r\n",
        abi::FULL => b"error: full\r\n",
        abi::BAD_TEXT => b"error: expected nonempty text\r\n",
        abi::NOT_FOLDER => b"error: not a folder\r\n",
        abi::IS_FOLDER => b"error: is a folder\r\n",
        abi::NOT_EMPTY => b"error: folder not empty, use rm -r\r\n",
        abi::INSIDE => b"error: destination is inside the folder\r\n",
        abi::LONG_PATH => b"error: path too long\r\n",
        abi::TOO_LARGE => b"error: too large\r\n",
        abi::READ_ONLY => b"error: read-only\r\n",
        abi::DAMAGED => b"error: damaged data\r\n",
        abi::NO_MEMORY => b"error: not enough memory\r\n",
        abi::SETTINGS_ONLY => b"error: / holds only settings, use a folder under /home\r\n",
        abi::NO_VOLUME => b"error: no home volume\r\n",
        _ => b"error: not allowed\r\n",
    }
}

pub fn number(value: u64) {
    print(decimal(value, &mut [0; 20]));
}

fn saved() {
    print(if cfg!(live) { b"saved in RAM only\r\n" } else { b"flushed\r\n" });
}

/// Builds one line of a listing in a fixed buffer.
struct Row {
    text: [u8; 320],
    used: usize,
}

impl Row {
    const EMPTY: Self = Self { text: [0; 320], used: 0 };

    fn push(&mut self, bytes: &[u8]) -> &mut Self {
        for &byte in bytes {
            if let Some(slot) = self.text.get_mut(self.used) {
                *slot = byte;
                self.used = self.used.wrapping_add(1);
            }
        }
        self
    }

    fn number(&mut self, value: u64, width: usize) -> &mut Self {
        let mut digits = [0; 20];
        let text = decimal(value, &mut digits);
        for _ in text.len()..width {
            self.push(b" ");
        }
        self.push(text)
    }

    /// Date and time, or as many spaces.
    fn date(&mut self, seconds: u64) -> &mut Self {
        if seconds == 0 {
            return self.push(b"                ");
        }
        let [year, month, day, hour, minute] = date::fields(seconds);
        self.number(year, 4);
        for (sign, value) in [(b'-', month), (b'-', day), (b' ', hour), (b':', minute)] {
            self.push(&[sign, b'0'.wrapping_add((value / 10) as u8), b'0'.wrapping_add((value % 10) as u8)]);
        }
        self
    }

    fn bytes(&self) -> &[u8] {
        self.text.get(..self.used).unwrap_or_default()
    }
}

/// Lines of listings and files, collected before a pipeline runs.
struct Lines<'b> {
    free: &'b mut [u8],
    full: bool,
    /// Bytes used and line breaks seen.
    used: usize,
    rows: usize,
}

impl Lines<'_> {
    fn add(&mut self, parts: &[&[u8]]) -> bool {
        let size = parts.iter().fold(0usize, |n, part| n.wrapping_add(part.len()));
        let Some(room) = self.free.get_mut(self.used..self.used.wrapping_add(size)) else {
            self.full = true;
            return false;
        };
        for (slot, byte) in room.iter_mut().zip(parts.iter().copied().flatten()) {
            *slot = *byte;
        }
        self.used = self.used.wrapping_add(size);
        self.rows = self.rows.wrapping_add(1);
        true
    }
}

/// Files that a pipeline can show or change.
fn plain(bytes: &[u8]) -> bool {
    bytes.split(|b| matches!(b, b'\n' | b'\t' | b'\r')).all(text::valid)
}

/// Print one row. Tabs become spaces because the console has no tab stops.
fn show(row: &[u8]) {
    let mut first = true;
    for part in row.split(|&b| b == b'\t') {
        if !core::mem::take(&mut first) {
            print(b"    ");
        }
        print(part);
    }
    print(b"\r\n");
}

impl Root {
    /// Current folder in front of the prompt. Settings keep the short prompt.
    pub fn prompt(&self) {
        if self.folder.is_top() {
            return;
        }
        match self.folder.below(vfs::HOME) {
            Some(b"") => print(b"~"),
            Some(rest) => {
                print(b"~/");
                // Keep the end of a long path, starting at a whole name.
                let mut tail = rest;
                while tail.len() > 36 {
                    let mut parts = tail.splitn(2, |&b| b == b'/');
                    parts.next();
                    let Some(shorter) = parts.next() else { break };
                    tail = shorter;
                }
                if tail.len() < rest.len() {
                    print(b".../");
                }
                print(tail);
            }
            None => print(self.folder.as_bytes()),
        }
        print(b" ");
    }

    /// The shell starts in the home folder if this boot has one.
    pub fn go_home(&mut self) {
        let home = Path::from(vfs::HOME);
        if self.tree().stat(&home).is_ok() {
            self.folder = home;
        }
    }

    pub fn print_folder(&self) {
        print(self.folder.as_bytes());
        print(if cfg!(live) { b" (live RAM only)\r\n" } else { b" (ahci)\r\n" });
    }

    fn resolve(&self, word: &[u8]) -> Result<Path, &'static [u8]> {
        Path::resolve(&self.folder, word).ok_or(explain(abi::LONG_PATH))
    }

    /// Run a command on folders. Returns false if the line is none of them.
    pub fn folders(&mut self, line: &[u8]) -> bool {
        let (body, destination) = cut(line, b'>');
        let (first, _) = cut(body, b'|');
        let op = first.split(|&b| b == b' ').next().unwrap_or_default();
        let words = Words::parse(first);
        let named = |from: usize| {
            words.as_ref().is_some_and(|w| (from..32).map_while(|i| w.get(i)).any(is_path))
                || destination.is_some_and(is_path)
        };
        let here = !self.folder.is_top();
        let ours = listed(COMMANDS, op) || match op {
            b"ls" | b"cat" | b"cp" | b"mv" | b"rm" | b"stat" | b"du" | b"df" | b"head" | b"tail" | b"wc" | b"sort" | b"edit" | b"new" => here || named(1),
            b"write" | b"append" | b"find" => here || words.as_ref().and_then(|w| w.get(1)).is_some_and(is_path),
            b"grep" => here || named(2),
            // Only the name decides. Arguments may well contain a slash.
            b"run" => words.as_ref().and_then(|w| w.get(1)).is_some_and(|name| {
                is_path(name) || Path::resolve(&self.folder, name).is_some_and(|path| path.in_home() && self.tree().stat(&path).is_ok())
            }),
            _ => !listed(OWN, op) && words.as_ref().and_then(|w| w.get(0)).is_some_and(|name| self.program(name).is_some()),
        };
        if ours {
            let result = match words {
                Some(words) => self.obey(op, &words, line, body, destination),
                None => Err(&b"error: unfinished quote\r\n"[..]),
            };
            if let Err(message) = result {
                print(message);
            }
        }
        ours
    }

    fn obey(&mut self, op: &[u8], words: &Words, line: &[u8], body: &[u8], destination: Option<&[u8]>) -> Reply {
        match op {
            b"cd" => {
                let path = self.resolve(words.get(1).unwrap_or(b"~"))?;
                let item = self.tree().stat(&path).map_err(explain)?;
                if item.kind != abi::DIRECTORY {
                    return Err(explain(abi::NOT_FOLDER));
                }
                self.folder = path;
                Ok(())
            }
            b"mkdir" | b"rmdir" | b"touch" | b"rm" => self.each(op, words),
            b"cp" | b"mv" => self.transfer(op == b"mv", words),
            b"write" | b"append" => self.record(op == b"append", words, line),
            b"stat" => self.describe(words),
            b"df" => self.capacity(),
            b"tree" => {
                let path = self.resolve(words.args().next().unwrap_or(b"."))?;
                print(path.as_bytes());
                print(b"\r\n");
                let mut left = SHOWN;
                self.branch(&path, 1, &mut left)?;
                if left == 0 {
                    print(b"... more items not shown\r\n");
                }
                Ok(())
            }
            b"trash" => self.trash(words),
            b"open" | b"edit" | b"new" => self.open(op, words),
            b"check" => {
                let mut request = Request { path: Path::from(vfs::HOME), ..abi::NO_REQUEST };
                let result = self.tree().serve(abi::CHECK, &mut request, &mut []);
                if result != abi::OK {
                    return Err(explain(result));
                }
                if request.count == 0 {
                    print(b"every checksum matches\r\n");
                } else {
                    print(b"damaged items=");
                    number(request.count.into());
                    print(b" first=");
                    print(request.other.as_bytes());
                    print(b"\r\n");
                }
                Ok(())
            }
            _ if op == b"run" || !listed(OWN, op) => {
                let target = self.target(destination)?;
                self.launch(body, target, NO_TEXT)
            }
            _ => self.stream(op, words, body, destination),
        }
    }

    /// The program that a command names: a path, or a name in one of the folders
    /// for programs.
    fn program(&self, name: &[u8]) -> Option<Path> {
        if is_path(name) {
            let plain = Path::resolve(&self.folder, name)?;
            // A path as a Linux program writes it: /bin/ls lies in /home/Linux/bin.
            // Only a file there counts. Every other path keeps its own meaning.
            if name.starts_with(b"/") && !plain.in_home() {
                let there = unsafe { handles::place(&self.folder, true, name).and_then(|path| handles::follow(path, true).ok()) };
                if let Some(path) = there.filter(|path| unsafe { handles::look(path) }.is_ok_and(|node| !node.folder)) {
                    return Some(path);
                }
            }
            return Some(plain);
        }
        PLACES.iter().find_map(|folder| {
            let path = Path::from(folder).join(name)?;
            unsafe { handles::follow(path, true).ok().filter(|path| handles::look(path).is_ok_and(|node| !node.folder)) }
        })
    }

    /// Words of a stage and the place of the program's name, if it is one.
    fn stage(&self, stage: &[u8]) -> Option<(Words, usize, Path)> {
        let words = Words::parse(stage)?;
        let first = (words.get(0) == Some(b"run")) as usize;
        let name = words.get(first)?;
        if first == 0 && listed(FILTERS, name) {
            return None;
        }
        let path = if first == 1 { Path::resolve(&self.folder, name) } else { self.program(name) }?;
        Some((words, first, path))
    }

    /// Load a program that was made for Linux, Windows or macOS.
    unsafe fn load(&mut self, words: &Words, first: usize, path: &Path) -> Result<Program, &'static [u8]> {
        let path = handles::follow(*path, true).map_err(|_| explain(abi::ABSENT))?;
        match handles::look(&path) {
            Ok(node) if node.folder => return Err(b"error: this is a folder. cd enters it\r\n"),
            Ok(_) => {}
            Err(_) if !path.in_home() && self.tree().stat(&path).is_ok() => return Err(b"error: this file is not a program\r\n"),
            Err(_) => return Err(explain(abi::ABSENT)),
        }
        // A zero stays behind each word.
        let mut texts = Row::EMPTY;
        for word in (first..32).map_while(|i| words.get(i)) {
            texts.push(word).push(b"\0");
        }
        let folder = if self.folder.in_home() { self.folder } else { Path::from(vfs::HOME) };
        let mut settings = Text { data: None, used: 0 };
        for part in [loader::SETTINGS, b"PWD=", folder.as_bytes(), b"\0"] {
            settings.add(part).ok_or(explain(abi::NO_MEMORY))?;
        }
        let mut program = loader::load(&path, &folder, texts.bytes(), settings.bytes())?;
        program.id = foreign::number_next(false);
        (program.group, program.parent) = (program.id, foreign::SHELL);
        Ok(program)
    }

    /// Start programs for the first stages, up to one that is a filter. Some
    /// text goes into the first one. What the last one prints comes back if
    /// something follows. The shell then waits and calls resume().
    fn launch(&mut self, stages: &[u8], target: Option<(Path, bool)>, input: Text) -> Reply {
        const USAGE: Reply = Err(b"error: unfinished quote\r\n");
        let mut programs = [const { None }; 8];
        let mut rest = Some(stages);
        unsafe { schedule::begin() };
        for slot in &mut programs {
            let Some(stages) = rest else { break };
            let (stage, later) = cut(stages, b'|');
            let Some((words, first, path)) = self.stage(stage) else { break };
            *slot = Some(unsafe { self.load(&words, first, &path)? });
            rest = later;
        }
        if programs.iter().all(Option::is_none) {
            return USAGE;
        }
        let (feed, catch) = (input.data.is_some(), rest.is_some() || target.is_some());
        // The programs of a command are one job, and that job gets the
        // keyboard. A command can be paused if nothing waits for what it prints.
        let first = programs.iter().flatten().next().map_or(0, |program| program.id);
        for program in programs.iter_mut().flatten() {
            (program.job, program.session) = (first, first);
        }
        unsafe {
            (*core::ptr::addr_of_mut!(handles::TERMINAL)).front = first;
            schedule::parkable(!feed && !catch, stages);
        }
        let job = unsafe { &mut *core::ptr::addr_of_mut!(JOB) };
        let left = rest.unwrap_or_default();
        job.rest.iter_mut().zip(left).for_each(|(slot, byte)| *slot = *byte);
        (job.used, job.target, job.waiting) = (left.len().min(240), target, catch);
        unsafe {
            (handles::INPUT, handles::OUTPUT) = (input, NO_TEXT);
            let mut before: Option<&mut Program> = None;
            for program in programs.iter_mut().flatten() {
                let first = before.is_none();
                let state = before.map(|program| &mut **program);
                program.connect_first(state, first && feed, catch).map_err(|_| explain(abi::NO_MEMORY))?;
                before = Some(program);
            }
            for program in programs.into_iter().flatten() {
                schedule::start(program, None);
            }
        }
        Ok(())
    }

    /// The programs of a command have ended. Go on with what they printed.
    /// Returns true if the shell has to wait for more programs.
    pub fn resume(&mut self) -> bool {
        let job = unsafe { &mut *core::ptr::addr_of_mut!(JOB) };
        let mut text = unsafe {
            handles::INPUT = NO_TEXT;
            core::mem::replace(&mut *core::ptr::addr_of_mut!(handles::OUTPUT), NO_TEXT)
        };
        if !core::mem::take(&mut job.waiting) || unsafe { schedule::cancelled() } {
            return false;
        }
        let (rest, target) = (job.rest, job.target);
        let result = match (rest.get(..job.used).filter(|rest| !rest.is_empty()), target) {
            (Some(stages), _) => self.reread(&mut text).and_then(|()| self.filter(text, b"", Some(stages), target)),
            (None, Some((path, append))) => self.save(&path, append, text.bytes()),
            (None, None) => Ok(()),
        };
        if let Err(message) = result {
            print(message);
        }
        unsafe { schedule::running() }
    }

    /// Make the output of a program fit for the shell's own filters: no control
    /// sequences, and a line break at the end.
    fn reread(&self, text: &mut Text) -> Reply {
        let mut used = 0usize;
        let mut escape = 0u8;
        let size = text.used;
        let bytes = text.data.as_mut().and_then(|run| run.bytes().get_mut(..size)).unwrap_or_default();
        for at in 0..size {
            let byte = bytes.get(at).copied().unwrap_or(0);
            match (escape, byte) {
                (0, 27) => escape = 1,
                (0, b'\n' | b'\t' | 32..) => {
                    if let Some(slot) = bytes.get_mut(used) {
                        *slot = byte;
                        used = used.wrapping_add(1);
                    }
                }
                (1, b'[') => escape = 2,
                (1, _) | (2, 0x40..=0x7e) => escape = 0,
                _ => {}
            }
        }
        text.used = used;
        if text.bytes().last().is_some_and(|&b| b != b'\n') {
            text.add(b"\n").ok_or(explain(abi::NO_MEMORY))?;
        }
        if plain(text.bytes()) { Ok(()) } else { Err(b"error: the program did not print text. > FILE keeps it\r\n") }
    }

    /// The file behind the > sign, and whether text goes to its end.
    fn target(&self, destination: Option<&[u8]>) -> Result<Option<(Path, bool)>, &'static [u8]> {
        let Some(tail) = destination else { return Ok(None) };
        let append = tail.starts_with(b">");
        let name = Words::parse(tail.strip_prefix(b">").unwrap_or(tail));
        let name = name.filter(|w| w.count == 1).ok_or(&b"usage: > FILE or >> FILE\r\n"[..])?;
        Ok(Some((self.resolve(name.get(0).unwrap_or_default())?, append)))
    }

    fn save(&mut self, path: &Path, append: bool, data: &[u8]) -> Reply {
        let mut tree = self.tree();
        if append { tree.append(path, data) } else { tree.write(path, data, false) }.map_err(explain)?;
        saved();
        Ok(())
    }

    /// Resolve the names of a command from one of its words on.
    fn targets(&mut self, words: &Words, first: usize) -> Result<Targets, &'static [u8]> {
        const MANY: &[u8] = b"error: too many names\r\n";
        let run = Run::take(TEXT / 8).ok_or(explain(abi::NO_MEMORY))?;
        let mut targets = Targets { run, used: 0, count: 0 };
        for word in (first..32).map_while(|i| words.get(i)).filter(|w| !w.starts_with(b"-") || w.len() == 1) {
            let path = self.resolve(word)?;
            let pattern = path.name().iter().any(|b| matches!(b, b'*' | b'?'));
            if !pattern || self.tree().stat(&path).is_ok() {
                targets.add(&path).ok_or(MANY)?;
                continue;
            }
            let folder = path.parent();
            let mut names = Run::take(TEXT / 8).ok_or(explain(abi::NO_MEMORY))?;
            let mut lines = Lines { free: names.bytes(), full: false, used: 0, rows: 0 };
            self.tree().list(&folder, &mut |_, name, _| {
                let hidden = name.starts_with(b".") && !path.name().starts_with(b".");
                hidden || !fits(name, path.name()) || lines.add(&[name, b"\n"])
            }).map_err(explain)?;
            let (used, count, full) = (lines.used, lines.rows, lines.full);
            if count == 0 {
                return Err(explain(abi::ABSENT));
            }
            let mut table = Run::take(count.wrapping_mul(32)).ok_or(explain(abi::NO_MEMORY))?;
            let (rows, spare) = split_rows(names.bytes().get(..used).unwrap_or_default(), &mut table, count);
            lines::merge(rows, spare, |a, b| a > b);
            for name in rows {
                let next = folder.join(name).ok_or(explain(abi::LONG_PATH))?;
                targets.add(&next).filter(|_| !full).ok_or(MANY)?;
            }
        }
        Ok(targets)
    }

    /// Commands that treat every name the same way.
    fn each(&mut self, op: &[u8], words: &Words) -> Reply {
        let targets = self.targets(words, 1)?;
        for path in targets.paths() {
            let mut tree = self.tree();
            match op {
                b"mkdir" if words.has(b'p') => {
                    let mut at = Path::TOP;
                    for part in path.as_bytes().split(|&b| b == b'/').filter(|p| !p.is_empty()) {
                        at.push(part);
                        match tree.make_folder(&at) {
                            Err(error) if error != abi::EXISTS => return Err(explain(error)),
                            _ => {}
                        }
                    }
                }
                b"mkdir" => tree.make_folder(&path).map_err(explain)?,
                b"touch" => {
                    if tree.stat(&path) == Err(abi::ABSENT) {
                        tree.write(&path, b"", true).map_err(explain)?;
                    }
                }
                _ => {
                    let item = tree.stat(&path).map_err(explain)?;
                    let folder = item.kind == abi::DIRECTORY;
                    if op == b"rmdir" && !folder {
                        return Err(explain(abi::NOT_FOLDER));
                    }
                    if op == b"rm" && folder && !words.has(b'r') {
                        return Err(b"error: is a folder, use rm -r or trash\r\n");
                    }
                    tree.remove(&path, op == b"rm").map_err(explain)?;
                }
            }
        }
        if targets.count == 0 {
            return Err(match op {
                b"mkdir" => b"usage: mkdir [-p] FOLDER ...\r\n",
                b"rmdir" => b"usage: rmdir FOLDER ...\r\n",
                b"touch" => b"usage: touch FILE ...\r\n",
                _ => b"usage: rm [-r] NAME ...\r\n",
            });
        }
        // Stay in a folder that still exists.
        while self.tree_absent() {
            self.folder.pop();
        }
        saved();
        Ok(())
    }

    fn tree_absent(&mut self) -> bool {
        let folder = self.folder;
        self.tree().stat(&folder).is_err() && !folder.is_top()
    }

    fn transfer(&mut self, moving: bool, words: &Words) -> Reply {
        let targets = self.targets(words, 1)?;
        let count = targets.count;
        let Some(target) = targets.paths().last().filter(|_| count > 1) else {
            return Err(if moving { b"usage: mv [-f] NAME ... DESTINATION\r\n" } else { b"usage: cp [-f] NAME ... DESTINATION\r\n" });
        };
        let into = self.tree().stat(&target).is_ok_and(|item| item.kind == abi::DIRECTORY);
        if !into && count > 2 {
            return Err(explain(abi::NOT_FOLDER));
        }
        for from in targets.paths().take(count.wrapping_sub(1)) {
            let to = if into { target.join(from.name()).ok_or(explain(abi::LONG_PATH))? } else { target };
            self.tree().transfer(&from, &to, moving, words.has(b'f')).map_err(explain)?;
        }
        while self.tree_absent() {
            self.folder.pop();
        }
        saved();
        Ok(())
    }

    /// Save or extend a file with the rest of the line.
    fn record(&mut self, append: bool, words: &Words, line: &[u8]) -> Reply {
        const USAGE: &[u8] = b"usage: write|append FILE TEXT\r\n";
        let path = self.resolve(words.get(1).ok_or(USAGE)?)?;
        // Everything after the name is literal, including quotes and signs.
        let mut quotes = Quotes::default();
        let mut spaces = 0u8;
        let mut rest = line;
        while let Some((&byte, later)) = rest.split_first() {
            let (_, kept) = quotes.feed(byte);
            rest = later;
            if byte == b' ' && !kept {
                spaces = spaces.wrapping_add(1);
                if spaces == 2 {
                    break;
                }
            }
        }
        if rest.is_empty() {
            return Err(USAGE);
        }
        let mut data = [0; 256];
        for (slot, byte) in data.iter_mut().zip(rest.iter().chain(b"\n")) {
            *slot = *byte;
        }
        let data = vfs::ended(&path, data.get(..rest.len().wrapping_add(1)).ok_or(USAGE)?);
        let mut tree = self.tree();
        if append { tree.append(&path, data) } else { tree.write(&path, data, false) }.map_err(explain)?;
        saved();
        Ok(())
    }

    fn describe(&mut self, words: &Words) -> Reply {
        let path = self.resolve(words.args().next().ok_or(&b"usage: stat NAME\r\n"[..])?)?;
        let item = self.tree().stat(&path).map_err(explain)?;
        print(path.as_bytes());
        print(match item.kind {
            abi::DIRECTORY => b" folder bytes=",
            abi::SETTING => b" setting bytes=",
            _ => b" file bytes=",
        });
        number(item.size);
        if item.kind == abi::DIRECTORY {
            print(b" items=");
            number(item.count.into());
        }
        if item.modified != 0 {
            print(b" modified=");
            let mut row = Row::EMPTY;
            print(row.date(item.modified).bytes());
        }
        print(b"\r\n");
        Ok(())
    }

    fn capacity(&mut self) -> Reply {
        let mut request = abi::NO_REQUEST;
        let result = self.tree().serve(abi::SPACE, &mut request, &mut []);
        if result != abi::OK {
            return Err(explain(result));
        }
        print(if cfg!(live) { b"MS5FS003 ram generation=" } else { b"MS5FS003 disk generation=" });
        number(request.tag);
        print(b" items=");
        number(request.count.into());
        print(match request.flags {
            abi::HEALTHY => b"\r\nKiB total=",
            abi::USED_OLDER => b" restored\r\nKiB total=",
            abi::HAS_DAMAGE => b" damaged, read-only\r\nKiB total=",
            _ => b" stopped, read-only\r\nKiB total=",
        });
        number(request.size / 1024);
        print(b" free=");
        number(request.total / 1024);
        print(b"\r\n");
        Ok(())
    }

    fn branch(&mut self, path: &Path, depth: usize, left: &mut usize) -> Reply {
        let mut buffer = Run::take(TEXT / 16).ok_or(explain(abi::NO_MEMORY))?;
        let mut names = Lines { free: buffer.bytes(), full: false, used: 0, rows: 0 };
        self.tree().list(path, &mut |item, name, _| {
            let hidden = name.starts_with(b".");
            hidden || names.add(&[name, if item.kind == abi::DIRECTORY { b"/\n" } else { b"\n" }])
        }).map_err(explain)?;
        let (used, count) = (names.used, names.rows);
        let mut table = Run::take(count.wrapping_mul(32)).ok_or(explain(abi::NO_MEMORY))?;
        let (rows, spare) = split_rows(buffer.bytes().get(..used).unwrap_or_default(), &mut table, count);
        lines::merge(rows, spare, |a, b| a > b);
        for row in rows {
            if *left == 0 {
                return Ok(());
            }
            *left = left.wrapping_sub(1);
            for _ in 0..depth {
                print(b"  ");
            }
            show(row);
            if let Some(name) = row.strip_suffix(b"/").filter(|_| depth < 12) {
                if let Some(folder) = path.join(name) {
                    self.branch(&folder, depth.wrapping_add(1), left)?;
                }
            }
        }
        Ok(())
    }

    fn trash(&mut self, words: &Words) -> Reply {
        let folder = Path::from(b"/home/.trash");
        match (words.get(1), words.get(2)) {
            (None, _) => {
                let mut any = false;
                let result = self.tree().list(&folder, &mut |_, name, origin| {
                    any = true;
                    print(name);
                    print(b"  /home/");
                    print(origin);
                    print(b"\r\n");
                    true
                });
                if !matches!(result, Ok(()) | Err(abi::ABSENT)) {
                    return result.map_err(explain);
                }
                if !any {
                    print(b"the trash is empty\r\n");
                }
                return Ok(());
            }
            (Some(b"empty"), None) => {
                let mut tree = self.tree();
                match tree.remove(&folder, true) {
                    Ok(()) | Err(abi::ABSENT) => {}
                    Err(error) => return Err(explain(error)),
                }
                tree.make_folder(&folder).map_err(explain)?;
            }
            (Some(b"restore"), Some(number)) => {
                let path = folder.join(number).ok_or(explain(abi::ABSENT))?;
                let place = self.tree().recover(&path).map_err(explain)?;
                print(place.as_bytes());
                print(b"\r\n");
            }
            _ => {
                let targets = self.targets(words, 1)?;
                for path in targets.paths() {
                    if !path.in_home() {
                        return Err(b"error: settings have no trash, use rm\r\n");
                    }
                    self.tree().discard(&path).map_err(explain)?;
                }
            }
        }
        while self.tree_absent() {
            self.folder.pop();
        }
        saved();
        Ok(())
    }

    /// Show an item in the desktop.
    fn open(&mut self, op: &[u8], words: &Words) -> Reply {
        let path = self.resolve(words.args().next().ok_or(&b"usage: open|edit|new NAME\r\n"[..])?)?;
        if op == b"new" {
            self.tree().write(&path, b"", true).map_err(explain)?;
        }
        self.tree().stat(&path).map_err(explain)?;
        if unsafe { !crate::desktop::active() } {
            return Err(b"error: open needs the desktop. Type desktop, or use cat, write and append.\r\n");
        }
        unsafe { crate::desktop::reveal(path) };
        Ok(())
    }

    /// Read a source, run its rows through the filters and print or save them.
    fn stream(&mut self, op: &[u8], words: &Words, body: &[u8], destination: Option<&[u8]>) -> Reply {
        const MEMORY: usize = abi::NO_MEMORY;
        let target = self.target(destination)?;

        // The first stage names its input and may carry options for a filter.
        let mut buffer = Run::take(TEXT + 4096).ok_or(explain(MEMORY))?;
        let mut lines = Lines { free: buffer.bytes(), full: false, used: 0, rows: 0 };
        let mut own = Row::EMPTY;
        match op {
            b"ls" | b"du" => self.listing(op, words, &mut lines, target.is_some())?,
            b"find" => {
                let (place, query) = match (words.get(1), words.get(2)) {
                    (Some(place), Some(query)) => (self.resolve(place)?, query),
                    (Some(query), None) => (self.folder, query),
                    _ => return Err(b"usage: find [FOLDER] TEXT\r\n"),
                };
                let inside = place.below(vfs::HOME).ok_or(&b"error: find searches folders under /home\r\n"[..])?;
                let mut tree = self.tree();
                let node = tree.home.stat(inside).map_err(|_| explain(abi::ABSENT))?;
                tree.search(&node, &mut Path::TOP.clone(), 0, query, true, &mut |item, name| {
                    lines.add(&[name, if item.kind == abi::DIRECTORY { b"/\n" } else { b"\n" }])
                }).map_err(explain)?;
            }
            _ => {
                let mut index = 1usize;
                // Options and the pattern belong to the filter of that name.
                own.push(op);
                while let Some(word) = words.get(index).filter(|w| w.starts_with(b"-")) {
                    own.push(b" ").push(word);
                    index = index.wrapping_add(1);
                    if matches!(op, b"head" | b"tail") && word == b"-n" {
                        own.push(b" ").push(words.get(index).unwrap_or_default());
                        index = index.wrapping_add(1);
                    }
                }
                if op == b"grep" {
                    own.push(b" ").push(words.get(index).unwrap_or_default());
                    index = index.wrapping_add(1);
                }
                let targets = self.targets(words, index)?;
                for path in targets.paths() {
                    let room = lines.free.get_mut(lines.used..).unwrap_or_default();
                    let mut tree = self.tree();
                    let size = tree.stat(&path).map_err(explain)?.size;
                    if size >= room.len() as u64 {
                        return Err(b"error: pipelines hold up to 4 MiB of text\r\n");
                    }
                    let used = tree.read(&path, 0, room).map_err(explain)?;
                    let text = room.get(..used).unwrap_or_default();
                    if !plain(text) {
                        return Err(b"error: not a text file\r\n");
                    }
                    lines.rows = lines.rows.wrapping_add(tally(text.iter().filter(|&&b| b == b'\n')));
                    lines.used = lines.used.wrapping_add(used);
                    if text.last().is_some_and(|&b| b != b'\n') {
                        lines.add(&[b"\n"]);
                    }
                }
                if targets.count == 0 {
                    return Err(b"usage: cat|sort|wc FILE ... or head|tail [-n COUNT] FILE or grep [-v] TEXT FILE\r\n");
                }
            }
        }
        if lines.full {
            return Err(b"error: too many names\r\n");
        }
        let used = lines.used;
        let text = Text { data: Some(buffer), used };
        if op == b"wc" && body.iter().all(|&b| b != b'|') && words.get(1).is_some_and(|w| !w.starts_with(b"-")) {
            let text = text.bytes();
            let mut row = Row::EMPTY;
            let count = tally(text.split(|b| b.is_ascii_whitespace()).filter(|w| !w.is_empty()));
            row.number(lines_in(text), 1).push(b" lines, ").number(count as u64, 1).push(b" words, ");
            row.number(text.len() as u64, 1).push(b" bytes");
            show(row.bytes());
            return Ok(());
        }
        let own = if matches!(op, b"cat" | b"ls" | b"du" | b"find") { b"" } else { own.bytes() };
        self.filter(text, own, cut(body, b'|').1, target)
    }

    /// Send text through one filter and then the other stages of a pipeline, up
    /// to the first that is a program. Every line of the text ends with a break.
    fn filter(&mut self, text: Text, own: &[u8], stages: Option<&[u8]>, target: Option<(Path, bool)>) -> Reply {
        const MEMORY: usize = abi::NO_MEMORY;
        let text = text.bytes();
        let count = tally(text.iter().filter(|&&b| b == b'\n'));
        let mut table = Run::take(count.wrapping_add(1).wrapping_mul(32)).ok_or(explain(MEMORY))?;
        let mut memory = Run::take(text.len().wrapping_add(65_536)).ok_or(explain(MEMORY))?;
        let mut scratch = Run::take(16_384).ok_or(explain(MEMORY))?;
        let (rows, spare) = table.rows().split_at_mut_checked(count.wrapping_add(1)).unwrap_or_default();
        let mut filled = 0usize;
        for (slot, row) in rows.iter_mut().zip(text.split(|&b| b == b'\n')).take(count) {
            *slot = row.strip_suffix(b"\r").unwrap_or(row);
            filled = filled.wrapping_add(1);
        }
        let mut work = lines::Work {
            rows,
            count: filled,
            spare,
            free: memory.bytes(),
            scratch: scratch.bytes(),
            separator: None,
            counted: false,
        };
        if !own.is_empty() {
            work.apply(own)?;
        }
        let mut rest = stages;
        while let Some(stages) = rest {
            let (stage, later) = cut(stages, b'|');
            if self.stage(stage).is_some() {
                let size = work.rows.iter().take(work.count).fold(1usize, |n, row| n.wrapping_add(row.len()).wrapping_add(1));
                let mut input = Text { data: Some(Run::take(size).ok_or(explain(MEMORY))?), used: 0 };
                for row in work.rows.iter().take(work.count) {
                    input.add(row).and_then(|()| input.add(b"\n")).ok_or(explain(MEMORY))?;
                }
                return self.launch(stages, target, input);
            }
            // A pattern in quotes means the text between them.
            let mut plain = Row::EMPTY;
            let quoted = match stage.strip_prefix(b"grep ") {
                Some(args) => Words::parse(args).filter(|w| w.count != 0 && args.iter().any(|b| matches!(b, b'"' | b'\''))),
                None => None,
            };
            if let Some(words) = quoted {
                plain.push(b"grep");
                for word in (0..32).map_while(|i| words.get(i)) {
                    plain.push(b" ").push(word);
                }
                work.apply(plain.bytes())?;
            } else {
                work.apply(stage)?;
            }
            rest = later;
        }

        let separator = work.separator;
        let rows = work.rows.get(..work.count).unwrap_or_default();
        let size = rows.iter().fold(1usize, |n, row| n.wrapping_add(row.len()).wrapping_add(1));
        if target.is_none() && separator.is_none() {
            for row in rows.iter().take(SHOWN) {
                show(row);
            }
            if rows.len() > SHOWN {
                print(b"... ");
                number(rows.len().wrapping_sub(SHOWN) as u64);
                print(b" more lines. Add | head, | tail or | grep, or open the file.\r\n");
            }
            return Ok(());
        }
        let mut output = Run::take(size).ok_or(explain(MEMORY))?;
        let mut used = 0usize;
        let mut slots = output.bytes().iter_mut();
        for (index, row) in (0..rows.len()).zip(rows) {
            let last = index.wrapping_add(1) == rows.len();
            let end = if last { b'\n' } else { separator.unwrap_or(b'\n') };
            for byte in row.iter().chain(core::slice::from_ref(&end)) {
                if let Some(slot) = slots.next() {
                    *slot = *byte;
                    used = used.wrapping_add(1);
                }
            }
        }
        let data = output.bytes().get(..used).unwrap_or_default();
        match target {
            Some((path, append)) => self.save(&path, append, vfs::ended(&path, data))?,
            None => show(data.strip_suffix(b"\n").unwrap_or(data)),
        }
        Ok(())
    }

    /// Names in one or more folders, sorted by name.
    fn listing(&mut self, op: &[u8], words: &Words, lines: &mut Lines, bare: bool) -> Reply {
        let mut targets = self.targets(words, 1)?;
        if targets.count == 0 {
            targets.add(&self.folder).ok_or(explain(abi::NO_MEMORY))?;
        }
        for path in targets.paths() {
            let long = words.has(b'l') || op == b"du";
            // The name follows columns of a fixed width, or stands alone.
            let columns = if !long { 0 } else if op == b"du" { 14 } else { 32 };
            let describe = |item: &Item, name: &[u8], lines: &mut Lines| {
                let mut row = Row::EMPTY;
                if op != b"du" && long {
                    row.date(item.modified).push(b"  ");
                }
                if long {
                    row.number(item.size, 12).push(b"  ");
                }
                row.push(name).push(if item.kind == abi::DIRECTORY { b"/\n" } else { b"\n" });
                lines.add(&[row.bytes()])
            };
            let item = self.tree().stat(&path).map_err(explain)?;
            if item.kind != abi::DIRECTORY {
                describe(&item, path.name(), lines);
                continue;
            }
            let (start, before) = (lines.used, lines.rows);
            self.tree().list(&path, &mut |item, name, _| {
                (name.starts_with(b".") && !words.has(b'a')) || describe(item, name, lines)
            }).map_err(explain)?;
            // Sort this folder's rows in place through a copy.
            let count = lines.rows.wrapping_sub(before);
            let mut table = Run::take(count.wrapping_mul(32)).ok_or(explain(abi::NO_MEMORY))?;
            let mut copy = Run::take(lines.used.wrapping_sub(start)).ok_or(explain(abi::NO_MEMORY))?;
            let block = lines.free.get_mut(start..lines.used).unwrap_or_default();
            for (slot, byte) in copy.bytes().iter_mut().zip(&*block) {
                *slot = *byte;
            }
            let size = block.len();
            let (rows, spare) = split_rows(copy.bytes().get(..size).unwrap_or_default(), &mut table, count);
            lines::merge(rows, spare, |a, b| a.get(columns..) > b.get(columns..));
            let mut slots = block.iter_mut();
            for byte in rows.iter().flat_map(|row| row.iter().chain(b"\n")) {
                if let Some(slot) = slots.next() {
                    *slot = *byte;
                }
            }
            if op == b"du" && !bare {
                describe(&Item { kind: abi::FILE, ..item }, b"total", lines);
            }
        }
        Ok(())
    }

    /// Next character shared by every matching name in a folder. A folder
    /// that matches completely gains its slash.
    pub fn complete_path(&mut self, line: &[u8]) -> Option<u32> {
        // Find the start of the last word and whether a quote is still open.
        let (mut quotes, mut start, mut index, mut piped) = (Quotes::default(), 0usize, 0usize, false);
        for &byte in line {
            let (_, kept) = quotes.feed(byte);
            index = index.wrapping_add(1);
            if matches!(byte, b' ' | b'|' | b'>') && !kept {
                start = index;
                piped = byte == b'|' || (piped && byte != b'>');
            }
        }
        let command = line.split(|&b| b == b' ').next()?;
        if piped || !NAMED.split(|&b| b == b' ').any(|name| name == command) {
            return None;
        }
        let word = line.get(start..)?;
        let escaping = quotes.escaped;
        let raw = if escaping { word.strip_suffix(b"\\")? } else { word };
        // Close an open quote so the word parses.
        let mut closed = [0; 242];
        for (slot, byte) in closed.iter_mut().zip(raw.iter().chain([quotes.open].iter().filter(|&&q| q != 0))) {
            *slot = *byte;
        }
        let length = raw.len().wrapping_add((quotes.open != 0) as usize);
        let words = Words::parse(closed.get(..length)?)?;
        let text = words.get(0).unwrap_or_default();
        if start == 0 || (self.folder.is_top() && !is_path(text)) {
            return None;
        }
        let split = text.iter().rposition(|&b| b == b'/').map_or(0, |at| at.wrapping_add(1));
        let (place, prefix) = text.split_at_checked(split)?;
        let folder = Path::resolve(&self.folder, place)?;
        if prefix.is_empty() {
            return None;
        }
        let mut next: Option<Option<char>> = None;
        let mut ambiguous = false;
        self.tree().list(&folder, &mut |item, name, _| {
            let Some(rest) = name.strip_prefix(prefix) else { return true };
            let found = text::first(rest).or((item.kind == abi::DIRECTORY).then_some('/'));
            match next {
                None => next = Some(found),
                Some(before) => ambiguous |= before != found,
            }
            !ambiguous
        }).ok()?;
        let found = next.flatten().filter(|_| !ambiguous)?;
        let special = matches!(found, ' ' | '|' | '>' | '"' | '\'' | '\\');
        if special && !escaping && quotes.open == 0 {
            return Some(u32::from(b'\\'));
        }
        let mut bytes = [0; 4];
        found.encode_utf8(&mut bytes);
        Some(u32::from_le_bytes(bytes))
    }
}

/// Rows of a text that ends in a line break, and as much room for sorting.
fn split_rows<'b, 't>(text: &'b [u8], table: &'t mut Run, count: usize) -> (&'t mut [&'b [u8]], &'t mut [&'b [u8]]) {
    let (rows, spare) = table.rows().split_at_mut_checked(count).unwrap_or_default();
    for (slot, row) in rows.iter_mut().zip(text.split(|&b| b == b'\n')) {
        *slot = row;
    }
    (rows, spare)
}

fn lines_in(text: &[u8]) -> u64 {
    tally(text.iter().filter(|&&b| b == b'\n')) as u64
}

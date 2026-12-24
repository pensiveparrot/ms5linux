//! Ring-3 slots on one CPU. Timer ticks in user mode switch contexts, and the
//! shell and desktop can give up the CPU while they wait for input. The desktop
//! runs between the turns of other tasks so input stays responsive under load.
//! All scheduler state changes run with maskable interrupts off.
use crate::foreign::{Outcome, Program, System, Wait, SHELL as SHELL_NUMBER};
use crate::process::{Space, SLOTS};
use crate::task::{BASE, SHELL_ENTRY};
use core::{
    arch::{asm, global_asm},
    ptr::{addr_of_mut, copy_nonoverlapping, write_bytes},
};

/// Exact stack layout produced by ms5_save below. IRETQ consumes the last 5 words.
#[repr(C, align(16))]
pub struct Context {
    pub fx: [u8; 512],
    /// r15 to r8, rbp, rdi, rsi, rcx, rbx, rax and rdx.
    pub regs: [usize; 15],
    pub rip: usize,
    cs: usize,
    pub flags: usize,
    pub rsp: usize,
    ss: usize,
}
const _: () = assert!(core::mem::size_of::<Context>() == 672);
const EMPTY: Context = Context {
    fx: [0; 512],
    regs: [0; 15],
    rip: 0,
    cs: 0x33,
    flags: 0x202,
    rsp: BASE + 20480 - 40,
    ss: 0x2b,
};

/// Unused slots are all zeros, so that they take no room in the kernel's file.
const UNUSED: Context = Context { fx: [0; 512], regs: [0; 15], rip: 0, cs: 0, flags: 0, rsp: 0, ss: 0 };

static mut SHELL: Context = EMPTY;
/// Memory of a child: a small program of this system or one made for another.
enum Memory {
    Own(Space),
    Foreign(Program),
}

struct Child {
    context: Context,
    space: Option<Memory>,
    mode: usize,
    tls_offset: usize,
    preempted: bool,
    exit: usize,
    result: usize,
    output: [u8; 512],
    used: usize,
}

impl Child {
    const EMPTY_SLOT: Self = Self {
        context: UNUSED,
        space: None,
        mode: 0,
        tls_offset: 0,
        preempted: false,
        exit: 0,
        result: 0,
        output: [0; 512],
        used: 0,
    };
}

/// Programs of other systems and their threads can use all of these. The small
/// ones of this system use the first SLOTS.
pub const TASKS: usize = 32;
static mut CHILDREN: [Child; TASKS] = [const { Child::EMPTY_SLOT }; TASKS];
// Zero denotes the permanently runnable shell. Children use 1..=TASKS.
static mut CURRENT: usize = 0;
static mut SHELL_ROOT: usize = 0;
static mut SHELL_STACK: usize = 0;
static mut SHELL_TLS: usize = 0;
static mut SHELL_OFFSET: usize = 0;
static mut RESTARTING: bool = false;
// The shell sleeps in user context while the desktop owns the screen.
static mut SHELL_WAITING: bool = false;
// The shell waits for the foreign program that it started.
static mut WATCHING: bool = false;
// Input events that it has looked at for Ctrl+C.
static mut SEEN: u16 = 0;
/// The program asked for something with the fast call instruction.
const CALL: usize = 1 << 62;
/// The program ended by itself with the exit code below this bit, or because of
/// a signal.
const EXITED: usize = 1 << 32;
const SIGNALED: usize = 1 << 33;

/// How the last program of a command ended, and what it lacked. Zero in result
/// means that it is still running, one means success.
struct Ending {
    group: usize,
    result: usize,
    note: [u8; 512],
    used: usize,
}
static mut ENDING: Ending = Ending { group: 0, result: 0, note: [0; 512], used: 0 };

/// Programs that ended before their parent asked: number, parent, status and
/// the job that the program belonged to.
static mut ENDED: [(usize, usize, usize, usize); 64] = [(0, 0, 0, 0); 64];
// Most recent task other than the desktop. Keeps round-robin order fair.
static mut LAST: usize = 0;
// Requests a context switch on return from the current system call.
pub static mut YIELD: bool = false;
static mut IDLE: u64 = 0;
/// Count of the processor's cycles when the current task got the processor.
static mut SINCE: u64 = 0;
/// An early tick, and the count of the processor's cycles at that tick.
static mut PACE: (u64, u64) = (0, 0);

/// How many cycles the processor counts in a hundredth of a second. The
/// count began before the system did, so both are measured from one moment.
pub unsafe fn pace() -> u64 {
    let (tick, cycles) = PACE;
    let ticks = crate::task::ticks().saturating_sub(tick).max(1);
    let spent = core::arch::x86_64::_rdtsc().wrapping_sub(cycles);
    ((spent / ticks).saturating_mul(10_000_000) / crate::linux::TICK).max(1)
}

/// The desktop sits after the child slots and outside their batch lifetime.
const DESKTOP: usize = TASKS + 1;
struct Desktop {
    context: Context,
    space: Option<crate::desktop::Space>,
    waiting: bool,
    deadline: u64,
    stop: bool,
}
static mut SEAT: Desktop =
    Desktop { context: EMPTY, space: None, waiting: false, deadline: 0, stop: false };

pub unsafe fn configure(shell: usize, shell_stack: usize, tls: usize) {
    SHELL_ROOT = shell;
    SHELL_STACK = shell_stack;
    SHELL_TLS = tls;
}

// The kernel does not use FS. Load the user data selector before writing
// IA32_FS_BASE, since loading a selector can reset the hidden base.
unsafe fn activate_tls(offset: usize) {
    let base = BASE | (crate::process::TLS_PAGE << 12) | offset;
    asm!(
        "mov fs, {selector:x}", "wrmsr",
        selector = in(reg) 0x2bu16,
        in("eax") base as u32, in("ecx") 0xc0000100u32, in("edx") (base >> 32) as u32,
        options(nostack,preserves_flags)
    );
}

pub unsafe fn reset_shell_tls() {
    SHELL_OFFSET = 0;
    write_bytes(SHELL_TLS as *mut u8, 0, 4096);
    activate_tls(0);
}

// A second shell fault before reaching input means boot is looping.
pub unsafe fn shell_ready() {
    RESTARTING = false;
}

impl Child {
    fn program(&mut self) -> Option<&mut Program> {
        match self.space.as_mut()? {
            Memory::Foreign(program) => Some(program),
            Memory::Own(_) => None,
        }
    }
}

/// The foreign program that is running now.
unsafe fn foreign() -> Option<&'static mut Program> {
    (*addr_of_mut!(CHILDREN)).get_mut(CURRENT.wrapping_sub(1))?.program()
}

/// All threads of foreign programs.
unsafe fn threads() -> impl Iterator<Item = &'static mut Program> {
    // Programs take their slots from the end, so this is the order in which
    // they came: a parent before its children, as lists of programs show them.
    (*addr_of_mut!(CHILDREN)).iter_mut().rev().filter_map(Child::program)
}

/// Number of the foreign program that makes the current call.
pub unsafe fn current() -> Option<usize> {
    foreign().map(|program| program.group)
}

/// Visit every thread of every foreign program.
pub unsafe fn every(visit: &mut dyn FnMut(&mut Program)) {
    for program in threads() {
        visit(program);
    }
}

/// Visit every foreign program once, however many threads it has.
pub unsafe fn each(visit: &mut dyn FnMut(&mut Program)) {
    let mut seen = [0usize; TASKS];
    for (index, program) in (0..TASKS).zip(threads()) {
        if seen.iter().take(index).all(|group| *group != program.group) {
            visit(program);
        }
        if let Some(slot) = seen.get_mut(index) {
            *slot = program.group;
        }
    }
}

/// Change to the kernel's own tables if a foreign program was interrupted.
pub unsafe fn enter() -> usize {
    let tables: usize;
    asm!("mov {}, cr3", out(reg) tables, options(nostack, preserves_flags));
    if tables != SHELL_ROOT && foreign().is_some() {
        asm!("mov cr3, {}", in(reg) SHELL_ROOT, options(nostack));
    }
    tables
}

pub unsafe fn leave(tables: usize) {
    if foreign().is_some() {
        asm!("mov cr3, {}", in(reg) tables, options(nostack));
    }
}

pub unsafe fn is_foreign() -> bool {
    foreign().is_some()
}

/// Forget the programs of the last command. Those of a command that the
/// shell keeps aside stay, with what their children left for them.
pub unsafe fn begin() {
    reset_children();
    let ending = &mut *addr_of_mut!(ENDING);
    (ending.group, ending.result, ending.used) = (0, 0, 0);
    for ended in (*addr_of_mut!(ENDED)).iter_mut() {
        if !threads().any(|program| program.group == ended.1) {
            *ended = (0, 0, 0, 0);
        }
    }
    if !kept() {
        // Numbers start again only when nobody is left who has one.
        crate::foreign::number_next(true);
    }
    PARKABLE = false;
    crate::handles::begin();
}

/// Is there a command that the shell keeps aside?
pub unsafe fn kept() -> bool {
    threads().any(|program| program.aside != 0)
}

/// Let a program or thread run next to the others. One without a first
/// instruction goes on with the registers of its maker. Returns false if there
/// are too many.
pub unsafe fn start(program: Program, maker: Option<&Context>) -> bool {
    // From the end, because the small programs of the system use the first
    // slots, and a command that is kept aside must not be in their way.
    let Some(c) = (*addr_of_mut!(CHILDREN)).iter_mut().rev().find(|c| c.space.is_none()) else {
        return false;
    };
    *c = Child::EMPTY_SLOT;
    match maker {
        Some(context) => {
            copy_nonoverlapping(context, &mut c.context, 1);
            c.context.regs[13] = 0;
        }
        None => initialize(&mut c.context, program.entry),
    }
    if program.stack != 0 {
        c.context.rsp = program.stack;
    }
    c.mode = 6;
    c.space = Some(Memory::Foreign(program));
    true
}

/// End a program with all its threads. The status is what its parent gets to
/// see, the result what the shell tells.
unsafe fn quit(group: usize, status: usize, result: usize) {
    let (mut parent, mut job, mut aside) = (0, 0, 0u8);
    let ending = &mut *addr_of_mut!(ENDING);
    for c in &mut *addr_of_mut!(CHILDREN) {
        let Some(program) = c.program().filter(|program| program.group == group) else { continue };
        (parent, job, aside) = (program.parent, program.job, program.aside);
        if parent == SHELL_NUMBER && aside == 0 && group >= ending.group {
            // The last program of a pipeline speaks for all of them.
            (ending.group, ending.result) = (group, result);
            ending.used = missing(program, &mut ending.note);
        }
        // The kernel's own tables are in use, so the memory can go at once.
        c.space = None;
    }
    let ended = &mut *addr_of_mut!(ENDED);
    ended.iter_mut().filter(|e| e.1 == group).for_each(|e| *e = (0, 0, 0, 0));
    let (mut top, mut known) = (false, false);
    for program in threads() {
        if program.parent == group {
            program.parent = 0;
        }
        top |= program.parent == SHELL_NUMBER && program.aside == aside;
        if program.group == parent {
            program.notify(crate::signal::CHILD, false);
            known = true;
        }
    }
    if parent == SHELL_NUMBER && !top {
        // The command is over, and so is everything that it left behind.
        if aside == 0 {
            reset_children();
        } else {
            for c in &mut *addr_of_mut!(CHILDREN) {
                if c.program().is_some_and(|program| program.aside == aside) {
                    c.space = None;
                }
            }
            // The shell tells at its next prompt.
            if let Some(kept) = (*addr_of_mut!(ASIDE)).get_mut(usize::from(aside).wrapping_sub(1)) {
                (kept.over, kept.result) = (true, result);
            }
        }
    } else if known {
        if let Some(slot) = ended.iter_mut().find(|e| e.0 == 0) {
            *slot = (group, parent, status, job);
        }
    }
}

/// Did Ctrl+C or Ctrl+\ end the last command?
pub unsafe fn cancelled() -> bool {
    matches!(ENDING.result ^ SIGNALED, 2 | 9)
}

/// Is this the child, or one of the job, that a parent asks about? Zero
/// stands for any.
fn wanted(child: usize, job: usize, id: usize, of: usize) -> bool {
    (child == 0 || id == child) && (job == 0 || of == job)
}

/// Does the parent want to hear this: that a child halted (option 2), or
/// that it goes on (option 8)?
fn heard(news: u8, options: usize) -> bool {
    news == 1 && options & 2 != 0 || news == 2 && options & 8 != 0
}

/// The status of a child that has ended, or that halted or went on if the
/// parent asks for that too.
pub unsafe fn reap(parent: usize, child: usize, job: usize, options: usize) -> Option<(usize, usize)> {
    if let Some(slot) = (*addr_of_mut!(ENDED)).iter_mut().find(|e| e.0 != 0 && e.1 == parent && wanted(child, job, e.0, e.3)) {
        let (id, _, status, _) = core::mem::take(slot);
        return Some((id, status));
    }
    let program = threads().find(|program| program.parent == parent && wanted(child, job, program.group, program.job) && heard(program.news, options))?;
    let status = if program.news == 1 { 0x7f | usize::from(program.halted) << 8 } else { 0xffff };
    program.news = 0;
    Some((program.group, status))
}

/// Does a program have such a child that still runs?
pub unsafe fn family(parent: usize, child: usize, job: usize) -> bool {
    threads().any(|program| program.parent == parent && wanted(child, job, program.group, program.job))
}

/// Is there something for a parent that waits for such children?
unsafe fn news(parent: usize, child: usize, job: usize, options: usize) -> bool {
    (*addr_of_mut!(ENDED)).iter().any(|e| e.0 != 0 && e.1 == parent && wanted(child, job, e.0, e.3))
        || threads().any(|program| program.parent == parent && wanted(child, job, program.group, program.job) && heard(program.news, options))
        || !family(parent, child, job)
}

/// The job and the session of a program.
pub unsafe fn membership(group: usize) -> Option<(usize, usize)> {
    threads().find(|program| program.group == group).map(|program| (program.job, program.session))
}

/// Put a program into a job. A program does that to itself or to a child.
pub unsafe fn regroup(caller: usize, group: usize, job: usize) -> bool {
    match threads().find(|program| program.group == group && (group == caller || program.parent == caller)) {
        Some(program) => {
            program.job = job;
            true
        }
        None => false,
    }
}

/// Send a signal to all programs of a job.
pub unsafe fn send_job(job: usize, number: usize) -> bool {
    let mut found = false;
    for program in threads().filter(|program| program.job == job) {
        found = true;
        if number != 0 {
            program.notify(number, false);
        }
    }
    found
}

/// A program halted. Its parent hears of it, unless it asked not to.
unsafe fn halted(parent: usize) {
    if let Some(parent) = threads().find(|program| program.group == parent) {
        if parent.handlers.get(crate::signal::CHILD - 1).is_none_or(|handler| handler.flags & 1 == 0) {
            parent.notify(crate::signal::CHILD, false);
        }
    }
}

/// Send a signal to one program, to one thread, or with zero and less to all.
pub unsafe fn send(target: isize, number: usize, only: bool) -> bool {
    let mut found = false;
    for program in threads() {
        if target <= 0 || target as usize == if only { program.id } else { program.group } {
            found = true;
            if number != 0 {
                program.notify(number, only);
            }
        }
    }
    found
}

/// The terminal has another size. Programs that draw the whole screen ask
/// for this signal and draw again. All others never notice.
pub unsafe fn resized() {
    send(0, 28, false);
}

/// Ctrl+C asks the programs that have the keyboard to end, Ctrl+\ ends them
/// whatever they do, and Ctrl+Z halts them until someone lets them go on.
pub unsafe fn interrupt(key: usize) {
    if key == 26 && !PARKABLE {
        // Only programs of other systems can be paused at all.
        if threads().any(|program| program.aside == 0) {
            crate::serial::print(b"note: this command cannot be paused, because something waits for what it prints\r\n");
        }
        return;
    }
    let front = (*addr_of_mut!(crate::handles::TERMINAL)).front;
    // The job that has the keyboard. Without one, the whole command in front.
    let known = threads().any(|program| program.aside == 0 && program.job == front);
    for program in threads().filter(|program| program.aside == 0 && (!known || program.job == front)) {
        let number = match key {
            26 => crate::signal::PAUSE,
            28 => 9,
            // Programs of other systems know no signals. Ctrl+C ends them.
            _ if program.system != System::Linux => 9,
            _ => crate::signal::INTERRUPT,
        };
        program.notify(number, false);
    }
}

/// Facts about the programs of other systems, for the Task Manager.
pub unsafe fn tasks(out: &mut [crate::abi::Task]) -> usize {
    let mut count = 0usize;
    for program in threads() {
        let group = program.group as u32;
        // position() counts with a check that the kernel must not contain.
        let place = (0..count).zip(out.iter()).find(|(_, task)| task.number == group).map_or(count, |(place, _)| place);
        let Some(task) = out.get_mut(place) else { continue };
        if place == count {
            count = count.wrapping_add(1);
            let mut name = [0u8; 32];
            let path = program.program;
            name.iter_mut().zip(path.name()).for_each(|(slot, byte)| *slot = *byte);
            let bytes = (program.pages as u64).wrapping_mul(4096);
            *task = crate::abi::Task { number: group, parent: program.parent as u32, threads: 0, busy: 0, bytes, name };
        }
        task.threads = task.threads.wrapping_add(1);
        // Two for a program that was halted, one for one that works.
        task.busy = if program.halted != 0 { 2 } else { task.busy | (program.wait == Wait::Nothing) as u32 };
    }
    count
}

/// End a program because the user asked for it.
pub unsafe fn end(number: usize) -> bool {
    number > SHELL_NUMBER && send(number as isize, 9, false)
}

/// Wake threads that wait at an address, or let them wait at another one.
pub unsafe fn wake(group: usize, address: usize, elsewhere: Option<usize>, most: usize) -> usize {
    let mut count = 0usize;
    for program in threads().filter(|program| program.group == group && program.wait == Wait::Word(address)) {
        if count >= most {
            break;
        }
        match elsewhere {
            Some(place) => program.wait = Wait::Word(place),
            None => (program.wait, program.woken) = (Wait::Nothing, true),
        }
        count = count.wrapping_add(1);
    }
    count
}

/// Handle a call. Returns true if another task has to run now.
unsafe fn serve(program: &'static mut Program, frame: &mut Context) -> bool {
    frame.flags = frame.flags & 0xcd5 | 0x202;
    let group = program.group;
    match crate::foreign::answer(program, &mut frame.regs, frame.rsp, &mut frame.flags) {
        Outcome::Done(_) => return YIELD,
        // Step back to the call. The thread sleeps until it can go on.
        Outcome::Again(wait) => {
            frame.rip = frame.rip.wrapping_sub(2);
            program.wait = wait;
        }
        Outcome::New(new) => {
            let id = new.id;
            frame.regs[13] = if start(new, Some(frame)) { id } else { 11usize.wrapping_neg() };
            return false;
        }
        Outcome::Replace(new) => {
            // Other threads end, and the old memory goes with the last one.
            for c in &mut *addr_of_mut!(CHILDREN) {
                if c.program().is_some_and(|other| other.group == group && other.id != program.id) {
                    c.space = None;
                }
            }
            *program = new;
            initialize(frame, program.entry);
            frame.rsp = program.stack;
            return false;
        }
        Outcome::Back => {
            if crate::signal::back(program, frame).is_some() {
                return false;
            }
            quit(group, 11, 14);
        }
        Outcome::Exit(_) if !program.alone() => {
            let clear = program.clear;
            if clear != 0 {
                program.write(clear, &[0; 4]);
                wake(group, clear, None, 1);
            }
            if let Some(c) = (*addr_of_mut!(CHILDREN)).get_mut(CURRENT.wrapping_sub(1)) {
                c.space = None;
            }
        }
        Outcome::Exit(code) | Outcome::End(code) => quit(group, (code & 255) << 8, if code == 0 { 1 } else { EXITED | code }),
    }
    true
}

/// The shell sleeps until its program has ended and then tells why.
pub unsafe fn watch() -> usize {
    if running() {
        crate::input::turn();
        if resting() && set_aside() {
            return 0;
        }
        let terminal = &*addr_of_mut!(crate::handles::TERMINAL);
        if let Some(key) = crate::input::interrupted(terminal.interrupts(), terminal.pauses()) {
            crate::serial::print(match key {
                3 => b"^C\r\n".as_slice(),
                26 => b"^Z\r\n",
                _ => b"^\\\r\n",
            });
            interrupt(key);
        }
        if crate::home::overdue() {
            crate::home::settle();
        }
        SEEN = crate::input::count();
        WATCHING = true;
        YIELD = true;
        return usize::MAX;
    }
    if !crate::handles::end() {
        crate::serial::print(b"error: a program could not save everything\r\n");
    }
    let ending = &*addr_of_mut!(ENDING);
    let result = ending.result;
    crate::serial::print(match result {
        1 => b"",
        6 => b"stopped: this instruction is not allowed\r\n",
        14 => b"stopped: it used memory that does not belong to it\r\n",
        32 => b"stopped: division by zero\r\n",
        fault if fault < EXITED => b"stopped: fault in the program\r\n",
        exit if exit < SIGNALED => b"exit code ",
        // Ctrl+C and a pipe that nobody reads need no words.
        _ if matches!(result ^ SIGNALED, 2 | 9 | 13) => b"",
        _ => b"stopped by signal ",
    });
    if result >= EXITED && !matches!(result ^ SIGNALED, 2 | 9 | 13) {
        crate::folders::number((result & 0xffff_ffff) as u64);
        crate::serial::print(b"\r\n");
    }
    if ending.used != 0 && result != 1 {
        crate::serial::print(b"note: this program needs ");
        crate::serial::print(ending.note.get(..ending.used).unwrap_or_default());
        crate::serial::print(b", which does not exist here yet\r\n");
    }
    0
}

unsafe fn initialize(frame: *mut Context, entry: usize) {
    frame.write(EMPTY);
    (*frame).rip = entry;
    // Initial x87 control word and MXCSR.
    (*frame).fx[0] = 0x7f;
    (*frame).fx[1] = 3;
    (*frame).fx[24] = 0x80;
    (*frame).fx[25] = 0x1f;
}

/// Does the command in front still have programs? Those that the shell keeps
/// aside do not count.
pub unsafe fn running() -> bool {
    (*addr_of_mut!(CHILDREN)).iter().any(|c| match &c.space {
        Some(Memory::Foreign(program)) => program.aside == 0,
        Some(Memory::Own(_)) => true,
        None => false,
    })
}

/// Does anything run besides the shell and the desktop?
pub unsafe fn busy() -> bool {
    (*addr_of_mut!(CHILDREN)).iter().any(|c| c.space.is_some())
}

/// A command that the shell keeps aside: halted, or running behind the prompt.
#[derive(Clone, Copy)]
struct Kept {
    used: bool,
    /// The shell has said that it is halted.
    told: bool,
    /// It has ended, and how. The shell says so at its next prompt.
    over: bool,
    result: usize,
    /// The job that had the keyboard, and the mode of the terminal then.
    front: usize,
    mode: [u8; 36],
    /// What was typed for it, to name it.
    title: [u8; TITLE],
    length: usize,
}

/// Bytes of a command that the shell remembers to name it.
const TITLE: usize = 64;

impl Kept {
    const NONE: Self = Self { used: false, told: false, over: false, result: 0, front: 0, mode: [0; 36], title: [0; TITLE], length: 0 };

    fn title(&self) -> &[u8] {
        self.title.get(..self.length).unwrap_or_default()
    }
}

const ASIDES: usize = 8;
static mut ASIDE: [Kept; ASIDES] = [Kept::NONE; ASIDES];
/// The command in front can be set aside: nothing waits for what it prints.
static mut PARKABLE: bool = false;
/// What was typed for the command in front, and how many bytes of it count.
static mut TYPED: ([u8; TITLE], usize) = ([0; TITLE], 0);

/// The shell says whether the command that it starts now can be paused, and
/// what was typed for it. Programs of every system get their name from this,
/// whatever they keep in their own memory.
pub unsafe fn parkable(yes: bool, typed: &[u8]) {
    PARKABLE = yes;
    let typed = typed.trim_ascii();
    let mut size = typed.len().min(TITLE);
    // As much as fits, but no part of a letter that takes several bytes.
    while size != 0 && typed.get(size).is_some_and(|&byte| byte & 0xc0 == 0x80) {
        size = size.wrapping_sub(1);
    }
    let front = &mut *addr_of_mut!(TYPED);
    front.1 = size;
    for (slot, &byte) in front.0.iter_mut().zip(typed.iter().take(size)) {
        // Nothing that would move the cursor when the name is printed.
        *slot = if byte < 32 || byte == 127 { b' ' } else { byte };
    }
}

/// Has every program that the shell started for the command in front halted?
unsafe fn resting() -> bool {
    let mut tops = threads().filter(|program| program.aside == 0 && program.parent == SHELL_NUMBER);
    tops.next().is_some_and(|first| first.halted != 0) && tops.all(|program| program.halted != 0)
}

fn bracket(number: usize) {
    crate::serial::print(b"[");
    crate::folders::number(number as u64);
    crate::serial::print(b"] ");
}

/// Let a command go on: the programs that the shell started for it and all
/// that share a job with one of them. Jobs that a shell among them halted
/// itself stay halted, because that shell decides about them.
unsafe fn go_on(aside: u8) {
    let mut jobs = [0usize; 8];
    let mut count = 0usize;
    for program in threads().filter(|program| program.aside == aside && program.parent == SHELL_NUMBER) {
        if jobs.iter().take(count).all(|&job| job != program.job) {
            if let Some(slot) = jobs.get_mut(count) {
                *slot = program.job;
                count = count.wrapping_add(1);
            }
        }
    }
    for program in threads().filter(|program| program.aside == aside) {
        if jobs.iter().take(count).any(|&job| job == program.job) {
            program.notify(crate::signal::CONTINUE, false);
        }
    }
}

/// The command in front has halted. The shell keeps it under a number and
/// shows its prompt again. False if that cannot be: then the command goes on.
unsafe fn set_aside() -> bool {
    let table = &mut *addr_of_mut!(ASIDE);
    let place = (0..ASIDES).find(|&place| PARKABLE && table.get(place).is_some_and(|kept| !kept.used));
    let Some((place, slot)) = place.and_then(|place| Some((place, table.get_mut(place)?))) else {
        if PARKABLE {
            crate::serial::print(b"note: this command runs on, because eight others wait already. See jobs\r\n");
        }
        go_on(0);
        return false;
    };
    let terminal = &mut *addr_of_mut!(crate::handles::TERMINAL);
    let (title, length) = *addr_of_mut!(TYPED);
    let kept = Kept { used: true, told: true, front: terminal.front, mode: terminal.mode, title, length, ..Kept::NONE };
    let number = place.wrapping_add(1);
    for program in threads().filter(|program| program.aside == 0) {
        program.aside = number as u8;
    }
    terminal.front = 0;
    *slot = kept;
    bracket(number);
    crate::serial::print(b"paused: ");
    crate::serial::print(slot.title());
    crate::serial::print(b"\r\n    fg goes on with it, bg lets it run behind the prompt\r\n");
    true
}

/// The shell's commands for what it keeps aside: jobs lists it, fg brings one
/// back to the front, bg lets one run on behind the prompt. Returns nothing
/// for other commands, one when all is said, two if the shell has to wait for
/// the command that is in front again.
pub unsafe fn jobs(line: &[u8]) -> Option<usize> {
    let mut words = line.split(|&byte| byte == b' ').filter(|word| !word.is_empty());
    let command = words.next()?;
    if !matches!(command, b"jobs" | b"fg" | b"bg") {
        return None;
    }
    let which = words.next();
    if words.next().is_some() || command == b"jobs" && which.is_some() {
        crate::serial::print(b"usage: jobs, fg [NUMBER] or bg [NUMBER]\r\n");
        return Some(1);
    }
    let table = &mut *addr_of_mut!(ASIDE);
    if command == b"jobs" {
        let mut any = false;
        for (place, kept) in (0..ASIDES).zip(table.iter()).filter(|(_, kept)| kept.used && !kept.over) {
            let number = place.wrapping_add(1);
            let resting = threads().filter(|program| usize::from(program.aside) == number && program.parent == SHELL_NUMBER).all(|program| program.halted != 0);
            bracket(number);
            crate::serial::print(if resting { b"paused   ".as_slice() } else { b"running  " });
            crate::serial::print(kept.title());
            crate::serial::print(b"\r\n");
            any = true;
        }
        if !any {
            crate::serial::print(b"No command is paused or runs behind the prompt.\r\n");
        }
        return Some(1);
    }
    // The number that was given, also as %2, or the newest of them.
    let place = match which.map(|word| word.strip_prefix(b"%").unwrap_or(word)) {
        Some(&[digit @ b'1'..=b'8']) => Some(usize::from(digit.wrapping_sub(b'1'))),
        Some(_) => None,
        None => (0..ASIDES).rev().find(|&place| table.get(place).is_some_and(|kept| kept.used && !kept.over)),
    };
    let Some((place, kept)) = place.and_then(|place| Some((place, table.get_mut(place)?))).filter(|(_, kept)| kept.used && !kept.over) else {
        crate::serial::print(b"error: no such command. jobs lists those that are paused\r\n");
        return Some(1);
    };
    let number = place.wrapping_add(1);
    if command == b"bg" {
        go_on(number as u8);
        kept.told = false;
        bracket(number);
        crate::serial::print(b"runs behind the prompt: ");
        crate::serial::print(kept.title());
        crate::serial::print(b"\r\n");
        return Some(1);
    }
    // It gets the keyboard back, and the terminal as it left it.
    crate::handles::front(kept.front, &kept.mode);
    let ending = &mut *addr_of_mut!(ENDING);
    (ending.group, ending.result, ending.used) = (0, 0, 0);
    PARKABLE = true;
    for program in threads().filter(|program| usize::from(program.aside) == number) {
        program.aside = 0;
    }
    go_on(0);
    crate::serial::print(kept.title());
    crate::serial::print(b"\r\n");
    // It is the command in front again, with its name.
    TYPED = (kept.title, kept.length);
    *kept = Kept::NONE;
    Some(2)
}

/// Before a prompt: what happened to the commands aside since the last one.
pub unsafe fn notes() {
    let table = &mut *addr_of_mut!(ASIDE);
    for (place, kept) in (0..ASIDES).zip(table.iter_mut()).filter(|(_, kept)| kept.used) {
        let number = place.wrapping_add(1);
        if kept.over {
            bracket(number);
            let result = kept.result;
            crate::serial::print(match result {
                1 => b"done: ".as_slice(),
                exit if (EXITED..SIGNALED).contains(&exit) => b"ended with exit code ",
                _ if matches!(result ^ SIGNALED, 2 | 9 | 15) => b"ended: ",
                _ => b"stopped by a fault or signal: ",
            });
            if (EXITED..SIGNALED).contains(&result) {
                crate::folders::number((result & 0xffff_ffff) as u64);
                crate::serial::print(b": ");
            }
            crate::serial::print(kept.title());
            crate::serial::print(b"\r\n");
            *kept = Kept::NONE;
            continue;
        }
        let resting = threads().filter(|program| usize::from(program.aside) == number && program.parent == SHELL_NUMBER).all(|program| program.halted != 0);
        if resting && !kept.told {
            bracket(number);
            crate::serial::print(b"paused: ");
            crate::serial::print(kept.title());
            crate::serial::print(b"\r\n");
        }
        kept.told = resting;
    }
}
/// One bit per occupied child slot.
pub unsafe fn children() -> u32 {
    let slots = &*addr_of_mut!(CHILDREN);
    slots.iter().rev().fold(0, |bits, c| (bits << 1) | c.space.is_some() as u32)
}
pub unsafe fn child() -> bool {
    CURRENT != 0
}

/// True while handling a call or fault from the desktop itself.
pub unsafe fn desktop() -> bool {
    CURRENT == DESKTOP
}
pub unsafe fn desktop_running() -> bool {
    let seat = &*addr_of_mut!(SEAT);
    seat.space.is_some() && !seat.stop
}
pub unsafe fn idle_cycles() -> u64 {
    IDLE
}

pub unsafe fn start_desktop(space: crate::desktop::Space) {
    let seat = &mut *addr_of_mut!(SEAT);
    initialize(&mut seat.context, space.entry);
    seat.context.rsp = crate::desktop::abi::STACK_TOP - 40;
    seat.waiting = false;
    seat.stop = false;
    seat.space = Some(space);
}

/// Mark the desktop for teardown. Its frames are released once another task
/// owns CR3, or here when the shell asked for it.
pub unsafe fn stop_desktop(fault: usize) {
    let seat = &mut *addr_of_mut!(SEAT);
    if !desktop_running() {
        return;
    }
    seat.stop = true;
    // Let the shell run its own idle loop again.
    SHELL_WAITING = false;
    if desktop() {
        YIELD = true;
    } else {
        seat.space = None;
        crate::desktop::stopped(fault);
    }
}

/// Send the desktop to an unmapped address to exercise its recovery.
pub unsafe fn probe_desktop() -> bool {
    let running = desktop_running();
    if running {
        SEAT.context.rip = 0;
        SEAT.waiting = false;
    }
    running
}

pub unsafe fn wait_desktop(ticks: u64) {
    let seat = &mut *addr_of_mut!(SEAT);
    seat.deadline = crate::task::ticks().saturating_add(ticks);
    seat.waiting = true;
    YIELD = true;
}

/// The caller returns no event. The shell repeats its call when it wakes.
pub unsafe fn wait_shell() {
    SHELL_WAITING = true;
    YIELD = true;
}

/// Sleep until an interrupt. The timer uses another stack, so the suspended
/// system call frame stays intact.
pub unsafe fn idle() {
    let start = core::arch::x86_64::_rdtsc();
    asm!("sti", "hlt", "cli");
    IDLE = IDLE.wrapping_add(core::arch::x86_64::_rdtsc().wrapping_sub(start));
}

unsafe fn ready(task: usize) -> bool {
    match task {
        0 if WATCHING => !running() || crate::input::count() != SEEN || crate::home::overdue() || resting(),
        // At its prompt the shell also saves what programs behind it wrote.
        0 => !SHELL_WAITING || running() || crate::input::pending() || busy() && crate::home::overdue(),
        DESKTOP => {
            let seat = &*addr_of_mut!(SEAT);
            desktop_running()
                && (!seat.waiting
                    || crate::desktop::wake() != 0
                    || crate::task::ticks() >= seat.deadline)
        }
        _ => match (*addr_of_mut!(CHILDREN)).get_mut(task.wrapping_sub(1)).and_then(|c| c.space.as_mut()) {
            // A halted program waits for the signal to go on, or for its end.
            Some(Memory::Foreign(program)) if program.halted != 0 => false,
            Some(Memory::Foreign(program)) => {
                program.due() != 0
                    || (program.pending | program.signals) & program.awaited != 0
                    || program.wake != 0 && crate::task::ticks() >= program.wake
                    || match program.wait {
                        Wait::Nothing => true,
                        Wait::Time | Wait::Word(_) => false,
                        Wait::Keys => (*addr_of_mut!(crate::handles::TERMINAL)).ready(),
                        Wait::Take(pipe) => crate::handles::filled(pipe),
                        Wait::Give(pipe) => crate::handles::roomy(pipe),
                        Wait::Child(child, job, options) => news(program.group, child, job, usize::from(options)),
                        Wait::Change(seen, keys) => crate::handles::CHANGES != seen || keys && crate::input::pending(),
                    }
            }
            Some(Memory::Own(_)) => true,
            None => false,
        },
    }
}

/// Clocks of programs whose time has come send their signals. Once a tick
/// this looks at the few that exist.
unsafe fn alarms() {
    static mut LOOKED: u64 = 0;
    let now = crate::task::ticks();
    if (*addr_of_mut!(PACE)).1 == 0 {
        PACE = (now, core::arch::x86_64::_rdtsc());
    }
    if core::mem::replace(&mut *addr_of_mut!(LOOKED), now) == now {
        return;
    }
    // Program, thread and signal of those that are due. What does not fit
    // stays due until the next tick.
    let mut due = [(0usize, 0usize, 0usize); 32];
    let mut count = 0usize;
    for program in threads() {
        for index in 0..crate::foreign::TIMERS {
            let Some(timer) = program.timers.get(index).copied() else { continue };
            let Some(place) = due.get_mut(count) else { break };
            if timer.due == 0 || now < timer.due {
                continue;
            }
            if let Some(slot) = program.timers.get_mut(index) {
                slot.due = if timer.every == 0 { 0 } else { now.saturating_add(timer.every) };
            }
            if !timer.silent {
                *place = (program.group, timer.thread, usize::from(timer.signal));
                count = count.wrapping_add(1);
            }
        }
    }
    for &(group, thread, number) in due.iter().take(count) {
        // The thread that the program named, or the first one for all of them.
        if let Some(program) = threads().find(|program| program.group == group && (thread == 0 || program.id == thread)) {
            program.timed |= 1u64.wrapping_shl((number as u32).wrapping_sub(1));
            program.notify(number, thread != 0);
        }
    }
}

// Alternate the desktop with the others. The rest keep their slot order.
unsafe fn pick(previous: usize) -> Option<usize> {
    alarms();
    if previous != DESKTOP && ready(DESKTOP) {
        return Some(DESKTOP);
    }
    let last = LAST.min(TASKS);
    let mut task = last;
    for _ in 0..DESKTOP {
        task = if task >= TASKS { 0 } else { task.wrapping_add(1) };
        if ready(task) {
            return Some(task);
        }
    }
    ready(DESKTOP).then_some(DESKTOP)
}

pub unsafe fn application() -> bool {
    child() && CURRENT <= TASKS && CHILDREN[CURRENT - 1].mode == 5
}

// Keep each application's fragmented writes together until it exits.
pub unsafe fn print(data: &[u8]) -> usize {
    if !application() {
        return usize::MAX;
    }
    let Some(c) = (*addr_of_mut!(CHILDREN)).get_mut(CURRENT.wrapping_sub(1)) else {
        return usize::MAX;
    };
    let end = c.used.saturating_add(data.len());
    let Some(dest) = c.output.get_mut(c.used..end) else {
        c.exit = 255;
        return usize::MAX;
    };
    copy_nonoverlapping(data.as_ptr(), dest.as_mut_ptr(), data.len());
    c.used = end;
    data.len()
}

// The shell submits a complete batch while interrupts are masked. A failed
// load releases every unpublished space before the next timer can select it.
unsafe fn reset_children() {
    for c in &mut *addr_of_mut!(CHILDREN) {
        // A command that the shell keeps aside is no part of the one in front.
        if !c.program().is_some_and(|program| program.aside != 0) {
            *c = Child::EMPTY_SLOT;
        }
    }
}

unsafe fn load(
    index: usize,
    mode: usize,
    program: Option<(&mut crate::fs::Root, usize)>,
    args: &[u8],
) -> bool {
    if index >= SLOTS {
        reset_children();
        return false;
    }
    if (*addr_of_mut!(CHILDREN)).get(index).is_none_or(|c| c.space.is_some()) {
        // A program that the shell keeps aside sits here.
        reset_children();
        return false;
    }
    let Some(space) = Space::load(program, args) else {
        reset_children();
        return false;
    };
    let c = &mut CHILDREN[index];
    initialize(&mut c.context, space.entry);
    c.mode = mode;
    c.space = Some(Memory::Own(space));
    true
}

pub unsafe fn launch(root: &mut crate::fs::Root, op: usize, data: &[u8]) -> usize {
    if child() || running() {
        return usize::MAX;
    }
    let mut commands = data.split(|&b| b == b'|');
    let pair = if op == 15 {
        let first = commands.next().unwrap_or_default();
        let Some(second) = commands.next() else {
            return usize::MAX;
        };
        if commands.next().is_some() {
            return usize::MAX;
        }
        [first.trim_ascii(), second.trim_ascii()]
    } else {
        [data, &[]]
    };
    reset_children();
    for (index, command) in pair.iter().take(if op == 15 { 2 } else { 1 }).enumerate() {
        let (name, args) = if op == 9 {
            (&b"calc"[..], data)
        } else {
            let mut fields = command.splitn(2, |&c| c == b' ');
            (
                fields.next().unwrap_or_default(),
                fields.next().unwrap_or_default(),
            )
        };
        let Some(slot) = root.disk.lookup(name) else {
            reset_children();
            return usize::MAX;
        };
        if !load(index, 5, Some((root, slot)), args) {
            return usize::MAX;
        }
    }
    0
}

pub unsafe fn operation(op: usize, arg: usize) -> usize {
    if op == 20 {
        if arg >= 4096 || arg % 8 != 0 || CURRENT > TASKS {
            return usize::MAX;
        }
        let offset = if child() {
            &mut CHILDREN[CURRENT - 1].tls_offset
        } else {
            &mut *addr_of_mut!(SHELL_OFFSET)
        };
        activate_tls(arg);
        return core::mem::replace(offset, arg);
    }
    if child() {
        if CURRENT > TASKS {
            crate::halt();
        }
        let c = &mut CHILDREN[CURRENT - 1];
        return match op {
            5 => c.mode,
            16 | 17 | 19 => match &mut c.space {
                Some(Memory::Own(space)) => space.page(arg, op).unwrap_or(usize::MAX),
                _ => usize::MAX,
            },
            7 => {
                // Arm only after the worker has set its register sentinels.
                if arg == 1 {
                    c.preempted = false;
                }
                c.preempted as usize
            }
            8 => {
                c.exit = if arg == 0 && c.exit == 0 { 1 } else { 255 };
                0
            }
            _ => usize::MAX,
        };
    }
    match op {
        5 => 0,
        6 if !running() && (1..=4).contains(&arg) => {
            reset_children();
            if load(0, arg, None, &[]) {
                0
            } else {
                usize::MAX
            }
        }
        7 if arg < SLOTS => CHILDREN[arg].result,
        14 if !running() => {
            reset_children();
            for i in 0..SLOTS {
                if !load(i, i + 1, None, &[]) {
                    return usize::MAX;
                }
            }
            0
        }
        _ => usize::MAX,
    }
}

// A shell fault cancels its entire batch without remounting storage. A desktop
// fault closes only the desktop and returns the screen to the console.
unsafe extern "win64" fn switch(frame: *mut Context, fault: usize) {
    enter();
    turn(frame, fault);
    // Still on the kernel's tables: turn() left them, or never changed them.
    // The notes about a program can only be read there.
    while let Some(program) = foreign() {
        match crate::signal::deliver(program, &mut *frame) {
            Ok(()) if program.halted != 0 => {
                // It rests where it is until someone lets it go on.
                halted(program.parent);
                turn(frame, 0);
            }
            Ok(()) => {
                let (fs, gs) = program.bases;
                set_bases(fs, gs);
                asm!("mov cr3, {}", in(reg) program.root(), options(nostack));
                return;
            }
            Err(number) => {
                quit(program.group, number, SIGNALED | number);
                turn(frame, 0);
            }
        }
    }
}

/// Let the program use thread data through FS and GS.
unsafe fn set_bases(fs: usize, gs: usize) {
    for (register, value) in [(0xc000_0100u32, fs), (0xc000_0101, gs)] {
        asm!("wrmsr", in("ecx") register, in("eax") value as u32, in("edx") (value >> 32) as u32, options(nostack, preserves_flags));
    }
}

unsafe fn turn(frame: *mut Context, fault: usize) {
    const PAGE_FAULT: usize = 1 << 63;
    let mut finished = None;
    let (mut fault, mut address) = (fault, 0usize);
    let known = fault & 1 != 0;
    if fault & PAGE_FAULT != 0 {
        asm!("mov {}, cr2",out(reg) address,options(nostack,preserves_flags));
        if child() && CURRENT <= TASKS {
            if let Some(space) = &mut CHILDREN[CURRENT - 1].space {
                let solved = match space {
                    Memory::Own(space) => space.resolve(address, fault & !PAGE_FAULT),
                    Memory::Foreign(program) => program.fault(address, fault & !PAGE_FAULT),
                };
                if solved.is_some() {
                    return;
                }
            }
        }
        fault = 14;
    }
    if let Some(program) = foreign() {
        let frame = &mut *frame;
        if fault == CALL {
            if !serve(program, frame) {
                return;
            }
        } else if fault != 0 {
            match crate::signal::fault(program, frame, fault, address, known) {
                Ok(()) => return,
                Err(number) => quit(program.group, number, fault),
            }
        }
        // Whatever happened, the program sleeps or has ended by now.
        fault = 0;
    } else if fault == CALL {
        fault = 6;
    }
    if fault == 0 {
        crate::input::check();
    }
    if fault != 0 && !child() {
        if RESTARTING {
            crate::serial::print(b"FAIL shell-restart-loop\r\n");
            crate::halt();
        }
        RESTARTING = true;
        SHELL_WAITING = false;
        reset_children();
        crate::task::cancel_review();
        reset_shell_tls();
        write_bytes(SHELL_STACK as *mut u8, 0, 4096);
        initialize(frame, SHELL_ENTRY);
        crate::serial::print(match fault {
            6 => b"MS5 shell restart fault=6\r\n",
            13 => b"MS5 shell restart fault=13\r\n",
            _ => b"MS5 shell restart fault=14\r\n",
        });
        return;
    }
    let yielding = core::mem::take(&mut *addr_of_mut!(YIELD));
    let previous = CURRENT;
    let slots = &mut *addr_of_mut!(CHILDREN);
    // The time since it got the processor counts for the thread that had it.
    if let Some(program) = slots.get_mut(previous.wrapping_sub(1)).and_then(Child::program) {
        program.spent = program.spent.wrapping_add(core::arch::x86_64::_rdtsc().wrapping_sub(SINCE));
    }
    match previous {
        0 => {
            if !yielding && !busy() && !desktop_running() {
                return;
            }
            copy_nonoverlapping(frame, addr_of_mut!(SHELL), 1);
        }
        DESKTOP => {
            if fault != 0 {
                stop_desktop(fault);
                YIELD = false;
            } else {
                copy_nonoverlapping(frame, addr_of_mut!(SEAT.context), 1);
            }
        }
        _ => {
            let Some(c) = slots.get_mut(previous.wrapping_sub(1)) else {
                crate::halt();
            };
            if c.space.is_none() {
                // This program has ended already.
            } else if fault != 0 || c.exit != 0 {
                c.result = if fault != 0 { fault } else { c.exit };
                if c.mode == 5 && c.result == 1 && c.used != 0 {
                    if let Some(bytes) = c.output.get(..c.used) {
                        crate::serial::print(bytes);
                    }
                }
                // Release the pages only after leaving them. ready() must not
                // choose this slot again in the meantime.
                finished = c.space.take();
            } else {
                copy_nonoverlapping(frame, &mut c.context, 1);
                c.preempted = true;
            }
        }
    }
    if previous != DESKTOP {
        LAST = previous;
    }
    let next = loop {
        if let Some(task) = pick(previous) {
            break task;
        }
        idle(); // every task sleeps
    };
    let (root, tls_offset) = match next {
        DESKTOP => {
            SEAT.waiting = false;
            copy_nonoverlapping(addr_of_mut!(SEAT.context), frame, 1);
            let space = &*addr_of_mut!(SEAT.space);
            (space.as_ref().map(crate::desktop::Space::root), 0)
        }
        0 => {
            SHELL_WAITING = false;
            WATCHING = false;
            copy_nonoverlapping(addr_of_mut!(SHELL), frame, 1);
            (Some(SHELL_ROOT), SHELL_OFFSET)
        }
        _ => {
            let Some(c) = slots.get_mut(next.wrapping_sub(1)) else {
                crate::halt();
            };
            copy_nonoverlapping(&c.context, frame, 1);
            if let Some(program) = c.program() {
                program.wait = Wait::Nothing;
            }
            // switch() changes to the memory of a foreign program at the very end,
            // because the kernel may still have to call one of its handlers.
            let root = match &c.space {
                Some(Memory::Own(space)) => Some(space.root()),
                Some(Memory::Foreign(_)) => Some(SHELL_ROOT),
                None => None,
            };
            (root, c.tls_offset)
        }
    };
    let Some(root) = root else {
        crate::halt();
    };
    CURRENT = next;
    SINCE = core::arch::x86_64::_rdtsc();
    let stopped = if SEAT.stop { (*addr_of_mut!(SEAT.space)).take() } else { None };
    if finished.is_some() || stopped.is_some() {
        // Only the kernel's tables show all memory. Nothing uses the old ones now.
        asm!("mov cr3, {}",in(reg) SHELL_ROOT,options(nostack));
        drop(finished);
        if stopped.is_some() {
            drop(stopped);
            crate::desktop::stopped(fault);
            crate::input::refresh();
        }
    }
    // A program of another system may have pages of its own at the addresses
    // where the kernel keeps its notes about it. Only the kernel's tables show
    // those, so the tables of such a program come last, in switch().
    asm!("mov cr3, {}", in(reg) if foreign().is_some() { SHELL_ROOT } else { root }, options(nostack));
    activate_tls(tls_offset);
}

/// What a program wanted that does not exist here, in words.
unsafe fn missing(program: &mut Program, out: &mut [u8; 512]) -> usize {
    let call = program.missing;
    let mut used = 0usize;
    let mut add = |text: &[u8]| {
        for &byte in text {
            if let Some(slot) = out.get_mut(used) {
                *slot = byte;
                used = used.wrapping_add(1);
            }
        }
    };
    if call == 0 {
        return 0;
    }
    if program.system == System::Windows {
        let mut text = [0u8; 512];
        let place = program.image.wrapping_add(call & 0x7fff_ffff).wrapping_add(2);
        add(b"the Windows function ");
        add(program.text(place, &mut text).unwrap_or(b"without a name"));
    } else {
        add(b"system call ");
        for divisor in [100, 10, 1] {
            let digit = (call & 0xffff) / divisor % 10;
            if call & 0xffff >= divisor || divisor == 1 {
                add(&[b'0' + digit as u8]);
            }
        }
    }
    used
}

// Both stacks are 16-byte aligned. 40 bytes of hardware frame and 120 bytes of
// GPRs leave FXSAVE64 aligned. The temporary image stays in supervisor RAM.
// Recoverable page faults enter ms5_save with RDX already saved by the trap.
global_asm!(r#"
.text
.global ms5_preempt
.global ms5_discard
.global ms5_save
ms5_preempt:
    push rdx
    xor edx, edx
    jmp ms5_save
ms5_discard:
    push rdx
ms5_save:
    push rax
    push rbx
    push rcx
    push rsi
    push rdi
    push rbp
    push r8
    push r9
    push r10
    push r11
    push r12
    push r13
    push r14
    push r15
    cld
    sub rsp, 512
    fxsave64 [rsp]
    # Interrupts and faults come in on a stack that the next one uses again, but
    # the kernel may have to sleep here. So move the frame to the stack for
    # calls. It is free, because the interrupted code was not in a call.
    lea r8, [rip + {stack}]
    mov rax, rsp
    sub rax, r8
    cmp rax, 0x11000
    jb 2f
    lea rdi, [r8 + 0x11000 - 672]
    mov rsi, rsp
    mov rsp, rdi
    mov ecx, 84
    rep movsq
2:
    mov rcx, rsp
    sub rsp, 32
    call {switch}
    add rsp, 32
    fxrstor64 [rsp]
    add rsp, 512
    pop r15
    pop r14
    pop r13
    pop r12
    pop r11
    pop r10
    pop r9
    pop r8
    pop rbp
    pop rdi
    pop rsi
    pop rcx
    pop rbx
    pop rax
    pop rdx
    iretq
"#, switch = sym switch, stack = sym crate::task::CALL_STACK);

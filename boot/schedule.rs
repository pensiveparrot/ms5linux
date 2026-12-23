//! Ring-3 slots on one CPU. Timer ticks in user mode switch contexts, and the
//! shell and desktop can give up the CPU while they wait for input. The desktop
//! runs between the turns of other tasks so input stays responsive under load.
//! All scheduler state changes run with maskable interrupts off.
use crate::foreign::{Outcome, Program};
use crate::process::{Space, SLOTS};
use crate::task::{BASE, SHELL_ENTRY};
use core::{
    arch::{asm, global_asm},
    ptr::{addr_of_mut, copy_nonoverlapping, write_bytes},
};

// Exact stack layout produced by ms5_save below. IRETQ consumes the last 5 words.
#[repr(C, align(16))]
struct Context {
    fx: [u8; 512],
    regs: [usize; 15],
    rip: usize,
    cs: usize,
    flags: usize,
    rsp: usize,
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

static mut SHELL: Context = EMPTY;
/// Memory of a child: a small program of this system or one made for another.
enum Memory {
    Own(Space),
    Foreign(Program),
}

impl Memory {
    fn root(&self) -> usize {
        match self {
            Self::Own(space) => space.root(),
            Self::Foreign(program) => program.root(),
        }
    }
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
        context: EMPTY,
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

static mut CHILDREN: [Child; SLOTS] = [const { Child::EMPTY_SLOT }; SLOTS];
// Zero denotes the permanently runnable shell. Children use 1..=SLOTS.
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
/// The program asked for something with the fast call instruction.
const CALL: usize = 1 << 62;
/// The program ended by itself with the exit code below this bit.
const EXITED: usize = 1 << 32;
const INTERRUPTED: usize = EXITED | 130;
// Most recent task other than the desktop. Keeps round-robin order fair.
static mut LAST: usize = 0;
// Requests a context switch on return from the current system call.
pub static mut YIELD: bool = false;
static mut IDLE: u64 = 0;

/// The desktop sits after the child slots and outside their batch lifetime.
const DESKTOP: usize = SLOTS + 1;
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

/// The foreign program that is running now.
unsafe fn foreign() -> Option<&'static mut Program> {
    match (*addr_of_mut!(CHILDREN)).get_mut(CURRENT.wrapping_sub(1))?.space.as_mut()? {
        Memory::Foreign(program) => Some(program),
        Memory::Own(_) => None,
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

/// Start a program that was made for another system.
pub unsafe fn start(program: Program) {
    reset_children();
    let c = &mut CHILDREN[0];
    initialize(&mut c.context, program.entry);
    c.context.rsp = program.stack;
    c.mode = 6;
    c.space = Some(Memory::Foreign(program));
}

/// The shell sleeps until its program has ended and then tells why.
pub unsafe fn watch() -> usize {
    if running() {
        if !crate::input::interrupted() {
            WATCHING = true;
            YIELD = true;
            return usize::MAX;
        }
        reset_children();
        crate::serial::print(b"^C\r\n");
        return 0;
    }
    let c = &mut CHILDREN[0];
    crate::serial::print(match c.result {
        // Success, or Ctrl+C while the program was reading.
        1 | INTERRUPTED => b"",
        6 => b"stopped: this instruction is not allowed\r\n",
        14 => b"stopped: it used memory that does not belong to it\r\n",
        32 => b"stopped: division by zero\r\n",
        fault if fault < EXITED => b"stopped: fault in the program\r\n",
        _ => b"exit code ",
    });
    if c.result >= EXITED && c.result != INTERRUPTED {
        crate::folders::number((c.result ^ EXITED) as u64);
        crate::serial::print(b"\r\n");
    }
    if c.used != 0 && c.result != 1 {
        crate::serial::print(b"note: this program needs ");
        crate::serial::print(c.output.get(..c.used).unwrap_or_default());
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

pub unsafe fn running() -> bool {
    (*addr_of_mut!(CHILDREN)).iter().any(|c| c.space.is_some())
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
        0 if WATCHING => !running() || crate::input::pending(),
        0 => !SHELL_WAITING || running() || crate::input::pending(),
        DESKTOP => {
            let seat = &*addr_of_mut!(SEAT);
            desktop_running()
                && (!seat.waiting
                    || crate::desktop::wake() != 0
                    || crate::task::ticks() >= seat.deadline)
        }
        _ => match (*addr_of_mut!(CHILDREN)).get_mut(task.wrapping_sub(1)).and_then(|c| c.space.as_mut()) {
            Some(Memory::Foreign(program)) => {
                let state = program.state();
                !state.reading && state.wake == 0
                    || state.reading && crate::input::pending()
                    || state.wake != 0 && crate::task::ticks() >= state.wake
            }
            Some(Memory::Own(_)) => true,
            None => false,
        },
    }
}

// Alternate the desktop with the others. The rest keep their slot order.
unsafe fn pick(previous: usize) -> Option<usize> {
    if previous != DESKTOP && ready(DESKTOP) {
        return Some(DESKTOP);
    }
    let last = LAST.min(SLOTS);
    let mut task = last;
    for _ in 0..DESKTOP {
        task = if task >= SLOTS { 0 } else { task.wrapping_add(1) };
        if ready(task) {
            return Some(task);
        }
    }
    ready(DESKTOP).then_some(DESKTOP)
}

pub unsafe fn application() -> bool {
    child() && CURRENT <= SLOTS && CHILDREN[CURRENT - 1].mode == 5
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
        *c = Child::EMPTY_SLOT;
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
        if arg >= 4096 || arg % 8 != 0 || CURRENT > SLOTS {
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
        if CURRENT > SLOTS {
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
    if let Some(program) = foreign() {
        // Still on the kernel's tables: turn() left them, or never changed them.
        let (fs, gs) = program.state().bases;
        set_bases(fs, gs);
        asm!("mov cr3, {}", in(reg) program.root(), options(nostack));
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
    let fault = if fault & PAGE_FAULT != 0 {
        let address: usize;
        asm!("mov {}, cr2",out(reg) address,options(nostack,preserves_flags));
        if child() && CURRENT <= SLOTS {
            if let Some(space) = &mut CHILDREN[CURRENT - 1].space {
                let solved = match space {
                    Memory::Own(space) => space.resolve(address, fault & !PAGE_FAULT),
                    Memory::Foreign(program) => program.state().fault(address, fault & !PAGE_FAULT),
                };
                if solved.is_some() {
                    return;
                }
            }
        }
        14
    } else if fault == CALL {
        let Some(program) = foreign() else { return turn(frame, 6) };
        let frame = &mut *frame;
        frame.flags = frame.flags & 0xcd5 | 0x202;
        match crate::foreign::answer(program.state(), &mut frame.regs, frame.rsp, &mut frame.flags) {
            Outcome::Done(_) => return,
            // Step back to the call. The task sleeps until it can go on.
            Outcome::Again => {
                frame.rip = frame.rip.wrapping_sub(2);
                YIELD = true;
            }
            Outcome::Exit(code) => {
                let c = &mut CHILDREN[CURRENT.wrapping_sub(1) & (SLOTS - 1)];
                c.exit = if code == 0 { 1 } else { EXITED | code };
                c.used = missing(program, &mut c.output);
            }
        }
        0
    } else {
        fault
    };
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
    match previous {
        0 => {
            if !yielding && !running() && !desktop_running() {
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
            if fault != 0 || c.exit != 0 {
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
        // Every task sleeps. Only a system call can lead here, because an
        // interrupted task is runnable and a stopped desktop wakes the shell.
        idle();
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
            if let Some(Memory::Foreign(program)) = &mut c.space {
                program.state().reading = false;
            }
            (c.space.as_ref().map(Memory::root), c.tls_offset)
        }
    };
    let Some(root) = root else {
        crate::halt();
    };
    CURRENT = next;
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
    let state = program.state();
    let call = state.missing;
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
    if state.system == crate::foreign::System::Windows {
        let mut text = [0u8; 512];
        let place = state.image.wrapping_add(call & 0x7fff_ffff).wrapping_add(2);
        add(b"the Windows function ");
        add(state.text(place, &mut text).unwrap_or(b"without a name"));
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

// IST1 is 16-byte aligned. 40 bytes of hardware frame and 120 bytes of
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
"#,switch=sym switch);

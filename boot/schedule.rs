//! Round-robin ring-3 slots on one CPU. Only timer ticks in user mode switch
//! contexts. All scheduler state changes run with maskable interrupts off.
use crate::process::{Space, SLOTS};
use crate::task::{BASE, IMAGE};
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
struct Child {
    context: Context,
    space: Option<Space>,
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
pub unsafe fn child() -> bool {
    CURRENT != 0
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
    c.space = Some(space);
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
        let Some(slot) = crate::disk::lookup(name) else {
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
            16 | 17 | 19 => c
                .space
                .as_mut()
                .and_then(|space| space.page(arg, op))
                .unwrap_or(usize::MAX),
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

// A shell fault cancels its entire batch without remounting storage.
unsafe extern "win64" fn switch(frame: *mut Context, fault: usize) {
    const PAGE_FAULT: usize = 1 << 63;
    let fault = if fault & PAGE_FAULT != 0 {
        let address: usize;
        asm!("mov {}, cr2",out(reg) address,options(nostack,preserves_flags));
        if child() && CURRENT <= SLOTS {
            if let Some(space) = &mut CHILDREN[CURRENT - 1].space {
                if space.resolve(address, fault & !PAGE_FAULT).is_some() {
                    return;
                }
            }
        }
        14
    } else {
        fault
    };
    if fault != 0 && !child() {
        if RESTARTING {
            crate::serial::print(b"FAIL shell-restart-loop\r\n");
            crate::halt();
        }
        RESTARTING = true;
        reset_children();
        reset_shell_tls();
        write_bytes(SHELL_STACK as *mut u8, 0, 4096);
        initialize(
            frame,
            BASE | u32::from_le_bytes([IMAGE[0], IMAGE[1], IMAGE[2], IMAGE[3]]) as usize,
        );
        crate::serial::print(match fault {
            6 => b"MS5 shell restart fault=6\r\n",
            13 => b"MS5 shell restart fault=13\r\n",
            _ => b"MS5 shell restart fault=14\r\n",
        });
        return;
    }
    let previous = CURRENT;
    if previous > SLOTS {
        crate::halt();
    }
    let slots = &mut *addr_of_mut!(CHILDREN);
    if previous == 0 {
        if !slots.iter().any(|c| c.space.is_some()) {
            return;
        }
        copy_nonoverlapping(frame, addr_of_mut!(SHELL), 1);
    } else {
        let c = &mut slots[previous - 1];
        if fault != 0 || c.exit != 0 {
            c.result = if fault != 0 { fault } else { c.exit };
            if c.result == 1 && c.used != 0 {
                if let Some(bytes) = c.output.get(..c.used) {
                    crate::serial::print(bytes);
                }
            }
        } else {
            copy_nonoverlapping(frame, &mut c.context, 1);
            c.preempted = true;
        }
    }

    // Visit higher slots, then wrap to the shell. Skip finished slots.
    let mut root = SHELL_ROOT;
    let mut tls_offset = SHELL_OFFSET;
    CURRENT = 0;
    for i in previous..SLOTS {
        let c = &slots[i];
        if let Some(space) = &c.space {
            CURRENT = i + 1;
            root = space.root();
            tls_offset = c.tls_offset;
            copy_nonoverlapping(&c.context, frame, 1);
            break;
        }
    }
    if CURRENT == 0 {
        copy_nonoverlapping(addr_of_mut!(SHELL), frame, 1);
    }
    asm!("mov cr3, {}",in(reg) root,options(nostack));
    activate_tls(tls_offset);
    // Never release the active page tables.
    if previous != 0 && slots[previous - 1].result != 0 {
        slots[previous - 1].space = None;
    }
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

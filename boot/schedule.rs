//! Two fixed ring-3 slots on one CPU. Only timer ticks in user mode switch
//! contexts. All scheduler state changes run with maskable interrupts off.
use crate::process::Space;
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
static mut CHILD: Context = EMPTY;
static mut SHELL_ROOT: usize = 0;
static mut SPACE: Option<Space> = None;
static mut SHELL_STACK: usize = 0;
static mut RESTARTING: bool = false;
static mut IN_CHILD: bool = false;
static mut MODE: usize = 0;
static mut PREEMPTED: bool = false;
static mut RESULT: usize = 0;
static mut EXIT: usize = 0;

pub unsafe fn configure(shell: usize, shell_stack: usize) {
    SHELL_ROOT = shell;
    SHELL_STACK = shell_stack;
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
    MODE != 0
}
pub unsafe fn child() -> bool {
    IN_CHILD
}

pub unsafe fn application() -> bool {
    IN_CHILD && MODE == 5
}

pub unsafe fn spawn(
    mode: usize,
    program: Option<(&mut crate::fs::Root, usize)>,
    args: &[u8],
) -> usize {
    if IN_CHILD || MODE != 0 {
        return usize::MAX;
    }
    let Some(space) = Space::load(program, args) else {
        return usize::MAX;
    };
    initialize(addr_of_mut!(CHILD), space.entry);
    SPACE = Some(space);
    PREEMPTED = false;
    RESULT = 0;
    EXIT = 0;
    MODE = mode;
    0
}

pub unsafe fn operation(op: usize, arg: usize) -> usize {
    match op {
        5 => {
            if IN_CHILD {
                MODE
            } else {
                0
            }
        }
        6 if !IN_CHILD && MODE == 0 && (1..=4).contains(&arg) => spawn(arg, None, &[]),
        7 => {
            if IN_CHILD {
                PREEMPTED as usize
            } else {
                RESULT
            }
        }
        8 if IN_CHILD => {
            EXIT = if arg == 0 { 1 } else { 255 };
            0
        }
        _ => usize::MAX,
    }
}

// Discard a faulted worker. If the shell faults, cancel any outstanding
// worker and restart the shell without remounting storage.
unsafe extern "win64" fn switch(frame: *mut Context, fault: usize) {
    if fault != 0 && !IN_CHILD {
        if RESTARTING {
            crate::serial::print(b"FAIL shell-restart-loop\r\n");
            crate::halt();
        }
        RESTARTING = true;
        MODE = 0;
        RESULT = 0;
        SPACE = None;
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
    if MODE == 0 {
        return;
    }
    let root = if IN_CHILD {
        if fault != 0 || EXIT != 0 {
            RESULT = if fault != 0 { fault } else { EXIT };
            MODE = 0;
        } else {
            copy_nonoverlapping(frame, addr_of_mut!(CHILD), 1);
            PREEMPTED = true;
        }
        copy_nonoverlapping(addr_of_mut!(SHELL), frame, 1);
        SHELL_ROOT
    } else {
        copy_nonoverlapping(frame, addr_of_mut!(SHELL), 1);
        copy_nonoverlapping(addr_of_mut!(CHILD), frame, 1);
        let Some(space) = &*addr_of_mut!(SPACE) else {
            crate::halt();
        };
        space.root()
    };
    IN_CHILD = !IN_CHILD;
    asm!("mov cr3, {}",in(reg) root,options(nostack));
    // Release only after switching back to the permanent shell tables.
    if MODE == 0 {
        SPACE = None;
    }
}

// IST1 is 16-byte aligned. 40 bytes of hardware frame and 120 bytes of
// GPRs leave FXSAVE64 aligned. The temporary image stays in supervisor RAM.
// A fault enters with its error code removed and vector in edx.
global_asm!(r#"
.text
.global ms5_preempt
.global ms5_discard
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

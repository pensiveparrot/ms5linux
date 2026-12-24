//! Ring-3 tasks and one boot CPU. Interrupt gates keep kernel calls serialized.
use crate::{fs::Root, serial};
use core::{
    arch::{asm, global_asm},
    ptr::{addr_of_mut, write_volatile},
    sync::atomic::{AtomicU64, Ordering},
};

pub const BASE: usize = 1 << 32;
const IMAGE: &[u8] = include_bytes!("../build/shell.bin");
const SHELL_BASE: usize = BASE + 0x20000;
pub const CODE_PAGES: usize = (IMAGE.len() - 4) / 4096 - 1;
const CONSTANTS: usize = SHELL_BASE + (CODE_PAGES + 1) * 4096;
pub const SHELL_ENTRY: usize =
    SHELL_BASE + u32::from_le_bytes([IMAGE[0], IMAGE[1], IMAGE[2], IMAGE[3]]) as usize;
const _: () = assert!(
    IMAGE.len() == 4 + (CODE_PAGES + 1) * 4096
        && CODE_PAGES >= 1
        && CODE_PAGES <= 5
        && SHELL_ENTRY >= SHELL_BASE + 4096
        && SHELL_ENTRY < CONSTANTS
);

// Each supplied frame must be private, writable through the supervisor
// identity map and retained for the lifetime of this address space.
pub unsafe fn map_shell(
    pt: &mut [u64; 512],
    mut frame: impl FnMut() -> Option<usize>,
) -> Option<()> {
    let first = (SHELL_BASE - BASE) / 4096 + 1;
    let leaves = pt.get_mut(first..=first + CODE_PAGES)?;
    for (i, leaf) in leaves.iter_mut().enumerate() {
        let address = frame()?;
        let source = IMAGE.as_ptr().add(4 + i * 4096);
        core::ptr::copy_nonoverlapping(source, address as *mut u8, 4096);
        *leaf = address as u64 | 5 | if i == CODE_PAGES { 1 << 63 } else { 0 };
    }
    Some(())
}
static TICKS: AtomicU64 = AtomicU64::new(0);
static mut ROOT: Option<Root> = None;

// Called on the boot CPU with interrupts masked before restarting the shell.
pub unsafe fn cancel_review() {
    if let Some(root) = &mut *addr_of_mut!(ROOT) {
        root.reset_shell();
    }
}

/// Kernel calls run here. Nested folders used up to 36 KiB of the 64 KiB in
/// tests. boot/paging.rs leaves the lowest page out, so an overflow stops the
/// system instead of damaging what lies below.
#[repr(align(4096))]
pub(crate) struct CallStack([u8; 17 * 4096]);
pub(crate) static mut CALL_STACK: CallStack = CallStack([0; 17 * 4096]);

pub unsafe fn stack_top() -> usize {
    addr_of_mut!(CALL_STACK.0).add(1) as usize
}

global_asm!(r#"
.text
ms5_call:
    # The hardware frame is 40 bytes on IST2. Supply alignment and shadow space.
    cld
    cmp qword ptr [rsp + 8], 0x33
    jne 2f
    sub rsp, 40
    call {dispatch}
    add rsp, 40
    # A waiting task leaves here with its result saved. The scheduler frame
    # has the same layout on this stack as it does on the interrupt stack.
    cmp byte ptr [rip + {yield_flag}], 0
    jne ms5_preempt
    iretq
2:
    ud2
ms5_tick:
    push rax
    lock inc qword ptr [rip + {ticks}]
    mov eax, 0xfee000b0
    mov dword ptr [rax], 0
    pop rax
    cmp qword ptr [rsp + 8], 0x33
    je ms5_preempt
    iretq
ms5_spurious:
    iretq
"#, dispatch=sym dispatch, ticks=sym TICKS, yield_flag=sym crate::schedule::YIELD);

extern "win64" {
    pub fn ms5_call();
    pub fn ms5_tick();
    pub fn ms5_spurious();
}

unsafe extern "win64" fn dispatch(op: usize, ptr: usize, len: usize) -> usize {
    if crate::schedule::is_foreign() {
        return usize::MAX; // this is the call gate of the system's own programs
    }
    if crate::schedule::desktop() {
        return match &mut *addr_of_mut!(ROOT) {
            Some(root) => crate::desktop::dispatch(root, op, ptr),
            None => usize::MAX,
        };
    }
    if (5..=8).contains(&op) || matches!(op, 14 | 16 | 17 | 19 | 20) {
        return crate::schedule::operation(op, ptr);
    }
    if crate::schedule::child() && op != 3 && !(op == 1 && crate::schedule::application()) {
        return usize::MAX;
    }
    match op {
        0 => loop {
            crate::schedule::shell_ready();
            if let Some(event) = crate::input::next() {
                // Keys that the shell has no use for are left out.
                match crate::input::plain(event) {
                    Some(event) => return event,
                    None => continue,
                }
            }
            if crate::schedule::running() {
                return usize::MAX;
            }
            // The desktop, and programs that run behind the prompt, get the
            // processor while the shell waits for a key.
            if crate::schedule::desktop_running() || crate::schedule::busy() {
                // What a program behind the prompt wrote is saved within a
                // second, as it is while the shell waits for a command.
                if crate::schedule::busy() && crate::home::overdue() {
                    crate::home::settle();
                }
                crate::schedule::wait_shell();
                return usize::MAX;
            }
            crate::schedule::idle();
        },
        18 => crate::frames::free(),
        37 => {
            let result = crate::schedule::watch();
            // The rest of a pipeline goes on with the output of its programs.
            let more = match &mut *addr_of_mut!(ROOT) {
                Some(root) => result == 0 && root.resume(),
                None => false,
            };
            if more { usize::MAX } else { result }
        }
        35 => {
            // Folder in front of the shell's prompt. Whatever the last
            // command did to the terminal ends before it, and the shell tells
            // what became of the commands that it keeps aside.
            crate::console::calm();
            crate::schedule::notes();
            if let Some(root) = &*addr_of_mut!(ROOT) {
                root.prompt();
            }
            0
        }
        23 => cfg!(live) as usize, // Shell-only boot mode query.
        33 => {
            let Some(root) = &mut *addr_of_mut!(ROOT) else {
                return usize::MAX;
            };
            root.registry(ptr, len)
        }
        24..=32 | 34 => {
            // A writable editor record must fit entirely in the private stack page.
            if !(BASE + 16384..=BASE + 20480 - 256).contains(&ptr) || len > 240 {
                return usize::MAX;
            }
            let Some(root) = &mut *addr_of_mut!(ROOT) else {
                return usize::MAX;
            };
            let record = &mut *(ptr as *mut [u8; 256]);
            if op == 34 {
                return root.view_sector(record, len);
            }
            if op == 32 {
                return root.wizard(record, len);
            }
            if op >= 28 {
                return root.browse(record, len, op);
            }
            root.edit_record(record, op >= 26, matches!(op, 25 | 27).then_some(len))
        }
        13 => {
            if let Some(root) = &mut *addr_of_mut!(ROOT) {
                power_off(root);
            }
            usize::MAX
        }
        12 => {
            serial::clear();
            0
        }
        11 => {
            let Some(root) = &*addr_of_mut!(ROOT) else {
                return usize::MAX;
            };
            for name in root.disk.apps() {
                serial::print(name);
                serial::print(b"\r\n");
            }
            0
        }
        1 | 2 | 9 | 10 | 15 | 21 | 22 | 36 => {
            let constants = if crate::schedule::child() {
                BASE + 8192
            } else {
                CONSTANTS
            };
            let Some(end) = ptr.checked_add(len) else {
                return usize::MAX;
            };
            // The shell passes whole lines, small programs up to 112 bytes.
            let limit = if crate::schedule::child() { 112 } else { 240 };
            if len == 0
                || len > limit
                || !((ptr >= constants && end <= constants + 4096)
                    || (ptr >= BASE + 16384 && end <= BASE + 20480))
            {
                return usize::MAX;
            }
            // This task cannot change mappings or execute during this call.
            let data = core::slice::from_raw_parts(ptr as *const u8, len);
            if op == 21 {
                return crate::text::last_group(data).unwrap_or(usize::MAX);
            }
            if op == 1 {
                if crate::schedule::child() {
                    return crate::schedule::print(data);
                }
                serial::print(data);
            } else if crate::text::valid(data) {
                match (op, data) {
                    (22, line) => {
                        let Some(root) = &mut *addr_of_mut!(ROOT) else {
                            return usize::MAX;
                        };
                        if let Some(next) = root.complete_path(line) {
                            return next as usize;
                        }
                        return root.complete(line).map_or(0, usize::from);
                    }
                    (36, line) => {
                        // One if the line was a command on folders.
                        let Some(root) = &mut *addr_of_mut!(ROOT) else {
                            return usize::MAX;
                        };
                        // Commands that are paused or run behind the prompt.
                        if let Some(answer) = crate::schedule::jobs(line) {
                            return answer;
                        }
                        // Two asks the shell to wait for the program it started.
                        let known = root.folders(line);
                        return if crate::schedule::running() { 2 } else { known as usize };
                    }
                    (2, b"help") => serial::print(concat!(
                    "desktop F7  Windows and mouse    console  Back to full-screen text\r\n",
                    "Tab completes names   Up/Down history   Arrows Home End Del Ctrl-U clear\r\n\r\n",
                    "Folders. ~ is /home, names with spaces need quotes, * and ? match any names\r\n",
                    "  cd [FOLDER] pwd ls [-l] [-a] tree mkdir [-p] rmdir touch cp|mv [-f] NAME ... DEST rm [-r]\r\n",
                    "  trash [NAME|restore NUMBER|empty] find [FOLDER] TEXT stat du df check open NAME\r\n",
                    "  write|append FILE TEXT cat head tail wc FILE ... grep [-v] TEXT FILE ...\r\n",
                    "Text. Connect commands with | and save with > FILE or >> FILE\r\n",
                    "  sort [-nru] uniq [-c|-d|-u] head|tail [-n COUNT] grep [-v|-x|--] TEXT wc -l|-w|-c|-m\r\n",
                    "  cut -c RANGE  cut -f RANGE [-d CHAR]  sed s/old/new/[g]  paste -s [-d CHAR]\r\n",
                    "  awk [-F,] '{print NR,$1,$NF,NF}'  awk '{sum += $1} END {print sum}'\r\n",
                    "Settings files and VM plans. Type cd / first\r\n",
                    "  menu F5/Ctrl-G  files [TEXT] F6/Ctrl-L  deleted recover new edit NAME xargs cat|sort|du\r\n",
                    "  In files: C copies, R renames, D asks to delete. Only Y confirms.\r\n",
                    "  Tab then C in the reader copies the old version.\r\n",
                    "  preview|replace NAME /old/new/ changes previous [NAME] restore NAME DEST revert NAME\r\n",
                    "  rollback repair vm  vm wizard NAME  New plan    vm registry  Browse plans\r\n\r\n",
                    "apps run APP ARGS pair APP | APP calc A + B\r\n",
                    "./PROGRAM ARGS  Run a file made for Linux, Windows or macOS. Ctrl+C stops it\r\n",
                    "Ctrl+Z pauses it  jobs lists paused ones  fg [N] goes on  bg [N] runs it behind\r\n",
                    "display [normal|large|contrast|color|save|load]\r\n",
                    "layout [us|uk|dvorak|greek|korean|save [NAME]|load] F1=us F2=Unicode F3=Greek F4=Korean irqs mem ticks trace probe-desktop probe probe-restart halt shutdown\r\n",
                ).as_bytes()),
                    (2, b"pwd") => if let Some(root) = &*addr_of_mut!(ROOT) {
                        root.print_folder();
                    },
                    (2, b"desktop") => crate::desktop::start(),
                    (2, b"console") => {
                        if crate::schedule::desktop_running() {
                            crate::schedule::stop_desktop(0);
                        } else {
                            serial::print(b"already on the full-screen console\r\n");
                        }
                    }
                    (2, b"probe-desktop") => if !crate::schedule::probe_desktop() {
                        serial::print(b"error: desktop is not running\r\n");
                    },
                    (2, b"ticks") => report(ticks() as usize),
                    (2, b"mem") => report(crate::frames::free()),
                    (2, b"trace") => serial::print(if crate::linux::trace() {
                        b"The calls of Linux programs go to the serial line. Type trace again to stop.\r\n".as_slice()
                    } else {
                        b"The calls are no longer listed.\r\n".as_slice()
                    }),
                    (2, b"irqs") => crate::input::report(),
                    _ => {
                        let Some(root) = &mut *addr_of_mut!(ROOT) else {
                            return usize::MAX;
                        };
                        if op != 2 {
                            return crate::schedule::launch(root, op, data);
                        }
                        root.command(data);
                    }
                }
            } else {
                return usize::MAX;
            }
            len
        }
        3 => TICKS.load(Ordering::Relaxed) as usize,
        4 => {
            serial::print(b"MS5 halted\r\n");
            crate::halt()
        }
        _ => usize::MAX,
    }
}

/// Flush storage and request ACPI power-off. Returns only if S5 is missing.
pub unsafe fn power_off(root: &mut Root) {
    root.reset_shell();
    crate::handles::end();
    if root.sync() {
        crate::power::shutdown();
    } else {
        serial::print(b"FAIL shutdown-flush\r\n");
        crate::halt();
    }
}

fn report(value: usize) {
    let mut digits = [0u8; 16];
    for (i, d) in digits.iter_mut().rev().enumerate() {
        *d = b"0123456789abcdef"[(value >> (i * 4)) & 15];
    }
    serial::print(&digits);
    serial::print(b"\r\n");
}

// VirtualBox xAPIC profile only. No claim of a calibrated time source.
pub fn ticks() -> u64 {
    TICKS.load(Ordering::Relaxed)
}

pub unsafe fn timer() {
    let low: u32;
    let high: u32;
    asm!("rdmsr", in("ecx") 0x1bu32, out("eax") low, out("edx") high);
    if high != 0 || low & 0xfffffc00 != 0xfee00800 {
        serial::print(b"FAIL xapic-mode\r\n");
        crate::halt();
    }
    asm!("out 0x21, al", "out 0xa1, al", in("al") 255u8);
    let apic = 0xfee00000usize as *mut u8;
    for (offset, value) in [
        (0x80, 0u32),
        (0xf0, 0x1ff),
        (0x3e0, 3),
        (0x320, 0x20040),
        (0x380, 1000000),
    ] {
        write_volatile(apic.add(offset).cast::<u32>(), value);
    }
}

pub unsafe fn run(root: Root, keyboard: bool) -> ! {
    #[cfg(not(live))]
    {
        root.load_display(true);
        root.load_layout(true);
    }
    #[cfg(not(any(installer, recovery)))]
    let graphical = cfg!(live) || root.starts_desktop();
    ROOT = Some(root);
    if !crate::input::enable(keyboard) {
        serial::print(b"FAIL input-irq\r\n");
        crate::halt();
    }
    serial::print(b"MS5 input=ioapic queue=ok\r\n");
    #[cfg(not(any(installer, recovery)))]
    if graphical {
        crate::desktop::start();
    }
    crate::schedule::reset_shell_tls();
    // IRETQ loads user SS:RSP, enables interrupts with IOPL zero and enters user CS.
    // A synthetic return slot preserves Win64 entry alignment.
    asm!(
        "mov ax, 0x2b", "mov ds, ax", "mov es, ax",
        "push 0x2b", "push rdx", "push 0x202", "push 0x33", "push rcx",
        "xor eax,eax", "xor ebx,ebx", "xor ecx,ecx", "xor edx,edx",
        "xor ebp,ebp", "xor esi,esi", "xor edi,edi",
        "xor r8d,r8d", "xor r9d,r9d", "xor r10d,r10d", "xor r11d,r11d",
        "xor r12d,r12d", "xor r13d,r13d", "xor r14d,r14d", "xor r15d,r15d",
        "iretq", in("rcx") SHELL_ENTRY, in("rdx") BASE+20480-40, options(noreturn)
    )
}

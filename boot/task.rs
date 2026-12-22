//! Ring-3 tasks and one boot CPU. Interrupt gates keep kernel calls serialized.
use crate::{fs::Root, serial};
use core::{
    arch::{asm, global_asm},
    ptr::{addr_of_mut, write_volatile},
    sync::atomic::{AtomicU64, Ordering},
};

pub const BASE: usize = 1 << 32;
pub static IMAGE: &[u8; 8196] = include_bytes!("../build/shell.bin");
static TICKS: AtomicU64 = AtomicU64::new(0);
static mut ROOT: Option<Root> = None;

#[repr(align(16))]
struct CallStack([u8; 32768]);
static mut CALL_STACK: CallStack = CallStack([0; 32768]);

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
"#, dispatch=sym dispatch, ticks=sym TICKS);

extern "win64" {
    pub fn ms5_call();
    pub fn ms5_tick();
    pub fn ms5_spurious();
}

unsafe extern "win64" fn dispatch(op: usize, ptr: usize, len: usize) -> usize {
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
                return event;
            }
            if crate::schedule::running() {
                return usize::MAX;
            }
            // Interrupts are otherwise masked in calls. The timer uses IST1,
            // so the suspended syscall frame on IST2 remains intact.
            asm!("sti", "hlt", "cli");
        },
        18 => crate::frames::free(),
        13 => {
            if let Some(root) = &mut *addr_of_mut!(ROOT) {
                if root.sync() {
                    crate::power::shutdown();
                } else {
                    serial::print(b"FAIL shutdown-flush\r\n");
                    crate::halt();
                }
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
        1 | 2 | 9 | 10 | 15 | 21 | 22 => {
            let Some(end) = ptr.checked_add(len) else {
                return usize::MAX;
            };
            if len == 0
                || len > 112
                || !((ptr >= BASE + 8192 && end <= BASE + 12288)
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
                        let Some(root) = &*addr_of_mut!(ROOT) else {
                            return usize::MAX;
                        };
                        return root.complete(line).map_or(0, usize::from);
                    }
                    (2, b"pwd") => serial::print(if cfg!(live) {
                        b"/ (live RAM only)\r\n"
                    } else {
                        b"/ (ahci)\r\n"
                    }),
                    (2, b"ticks") => report(ticks() as usize),
                    (2, b"mem") => report(crate::frames::free()),
                    (2, b"irqs") => crate::input::report(),
                    (2, b"display") => crate::console::report(),
                    (2, b"layout") => crate::keyboard::layout(data),
                    (2, _) if data.starts_with(b"layout ") => crate::keyboard::layout(data),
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
    ROOT = Some(root);
    if !crate::input::enable(keyboard) {
        serial::print(b"FAIL input-irq\r\n");
        crate::halt();
    }
    serial::print(b"MS5 input=ioapic queue=ok\r\n");
    crate::schedule::reset_shell_tls();
    let entry = BASE | u32::from_le_bytes([IMAGE[0], IMAGE[1], IMAGE[2], IMAGE[3]]) as usize;
    // IRETQ loads user SS:RSP, enables interrupts with IOPL zero and enters user CS.
    // A synthetic return slot preserves Win64 entry alignment.
    asm!(
        "mov ax, 0x2b", "mov ds, ax", "mov es, ax",
        "push 0x2b", "push rdx", "push 0x202", "push 0x33", "push rcx",
        "xor eax,eax", "xor ebx,ebx", "xor ecx,ecx", "xor edx,edx",
        "xor ebp,ebp", "xor esi,esi", "xor edi,edi",
        "xor r8d,r8d", "xor r9d,r9d", "xor r10d,r10d", "xor r11d,r11d",
        "xor r12d,r12d", "xor r13d,r13d", "xor r14d,r14d", "xor r15d,r15d",
        "iretq", in("rcx") entry, in("rdx") BASE+20480-40, options(noreturn)
    )
}

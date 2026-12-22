//! Two ring-3 tasks and one boot CPU. Interrupt gates keep kernel calls serialized.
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
    if (5..=8).contains(&op) {
        return crate::schedule::operation(op, ptr);
    }
    if crate::schedule::child() && op != 3 && !(op == 1 && crate::schedule::application()) {
        return usize::MAX;
    }
    match op {
        0 => loop {
            crate::schedule::shell_ready();
            if let Some(byte) = serial::poll() {
                return usize::from(byte);
            }
            if crate::schedule::running() {
                return usize::MAX;
            }
            // Interrupts are otherwise masked in calls. The timer uses IST1,
            // so the suspended syscall frame on IST2 remains intact.
            asm!("sti", "hlt", "cli");
        },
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
            for name in crate::disk::apps() {
                serial::print(name);
                serial::print(b"\r\n");
            }
            0
        }
        1 | 2 | 9 | 10 => {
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
            if op == 1 {
                serial::print(data);
            } else if data.iter().all(|c| (32..=126).contains(c)) {
                if let Some(root) = &mut *addr_of_mut!(ROOT) {
                    if op == 9 || op == 10 {
                        let (name, args) = if op == 9 {
                            (&b"calc"[..], data)
                        } else {
                            let mut fields = data.splitn(2, |&c| c == b' ');
                            (
                                fields.next().unwrap_or_default(),
                                fields.next().unwrap_or_default(),
                            )
                        };
                        let Some(slot) = crate::disk::lookup(name) else {
                            return usize::MAX;
                        };
                        return crate::schedule::spawn(5, Some((root, slot)), args);
                    }
                    root.command(data);
                } else {
                    return usize::MAX;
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

// VirtualBox xAPIC profile only. No claim of a calibrated time source.
unsafe fn timer() {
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

pub unsafe fn run(root: Root) -> ! {
    ROOT = Some(root);
    timer();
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

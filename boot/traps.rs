//! Single-CPU descriptor tables. All fatal traps use a dedicated IST stack.
use crate::serial::print;
use core::{
    arch::{asm, global_asm},
    ptr::{addr_of_mut, write_unaligned},
};

#[repr(C, packed)]
struct Pointer {
    limit: u16,
    base: usize,
}

#[repr(align(16))]
struct Emergency([u8; 16384]);
static mut EMERGENCY: Emergency = Emergency([0; 16384]);
static mut TSS: [u8; 104] = [0; 104];
static mut GDT: [u64; 7] = [
    0,
    0x00af9a000000ffff,
    0x00cf92000000ffff,
    0,
    0,
    0x00cff2000000ffff,
    0x00affa000000ffff,
];
static mut IDT: [u128; 256] = [0; 256];

fn gate(handler: usize) -> u128 {
    let ip = handler as u128;
    (ip & 0xffff) | (8 << 16) | (1 << 32) | (0x8e << 40) | ((ip & !0xffff) << 32)
}

global_asm!(r#"
.text
ms5_unexpected:
    mov ecx, 255
    jmp ms5_fatal
# Divisions by zero, single steps and other faults of a program end only it.
ms5_divide:
    cmp qword ptr [rsp + 8], 0x33
    jne ms5_unexpected
    mov edx, 32
    jmp ms5_discard
ms5_stray:
    cmp qword ptr [rsp + 8], 0x33
    jne ms5_unexpected
    mov edx, 33
    jmp ms5_discard
ms5_stray_code:
    cmp qword ptr [rsp + 16], 0x33
    jne ms5_unexpected
    add rsp, 8
    mov edx, 33
    jmp ms5_discard

ms5_invalid:
    cmp qword ptr [rsp + 8], 0x33
    jne 6f
    mov edx, 6
    jmp ms5_discard
6:
    mov ecx, 6
    jmp ms5_fatal
ms5_double:
    mov ecx, 8
    jmp ms5_fatal
ms5_protection:
    cmp qword ptr [rsp + 16], 0x33
    jne 6f
    add rsp, 8
    mov edx, 13
    jmp ms5_discard
6:
    mov ecx, 13
    jmp ms5_fatal
ms5_page:
    cmp qword ptr [rsp + 16], 0x33
    jne 6f
    # Reuse the error word for the saved user RDX. Mark the error as
    # a page fault so the scheduler can retry with every register intact.
    xchg [rsp], rdx
    bts rdx, 63
    jmp ms5_save
6:
    # IST frame starts with error code, saved RIP, CS and flags.
    # Match fault address, saved instruction and error code for each probe.
    # WR supervisor protection fault, non-present read, NX fetch respectively.
    mov rax, cr2
    lea rdx, [rip + ms5_probe]
    cmp rax, rdx
    jne 3f
    cmp [rsp + 8], rdx
    jne 2f
    cmp qword ptr [rsp], 3
    jne 2f
    jmp 5f
3:
    lea rdx, [rip + {guard}]
    cmp rax, rdx
    jne 4f
    lea rdx, [rip + ms5_guard_read]
    cmp [rsp + 8], rdx
    jne 2f
    cmp qword ptr [rsp], 0
    jne 2f
    jmp 5f
4:
    lea rdx, [rip + ms5_data]
    cmp rax, rdx
    jne 2f
    cmp [rsp + 8], rdx
    jne 2f
    cmp qword ptr [rsp], 17
    jne 2f
5:
    lea rax, [rip + ms5_resume]
    mov [rsp + 8], rax
    add rsp, 8
    mov eax, 1
    iretq
2:
    mov ecx, 14
ms5_fatal:
    cld
    # What the processor saved tells where the kernel was.
    mov rdx, rsp
    and rsp, -16
    sub rsp, 32
    call {fatal}
    ud2

ms5_guard_read:
    mov al, byte ptr [rip + {guard}]
    xor eax, eax
    ret

ms5_fetch:
    lea rax, [rip + ms5_data]
    jmp rax
.data
ms5_data:
    .byte 0x31, 0xc0, 0xc3  # xor eax,eax and ret if NX failed
.text

ms5_probe:
    # Attempt to write the existing first opcode byte. Failure to trap
    # returns zero and stops boot before AHCI is enabled.
    mov byte ptr [rip + ms5_probe], 0xc6
    xor eax, eax
ms5_resume:
    ret
"#, fatal = sym fatal, guard = sym crate::paging::STACK);

extern "win64" {
    fn ms5_unexpected();
    fn ms5_divide();
    fn ms5_stray();
    fn ms5_stray_code();
    fn ms5_invalid();
    fn ms5_double();
    fn ms5_protection();
    fn ms5_page();
    fn ms5_guard_read() -> u32;
    fn ms5_fetch() -> u32;
    fn ms5_probe() -> u32;
}

extern "win64" fn fatal(vector: u32, saved: *const usize) -> ! {
    print(match vector {
        6 => b"FAIL trap-06 invalid-opcode",
        8 => b"FAIL trap-08 double-fault",
        13 => b"FAIL trap-13 general-protection",
        14 => b"FAIL trap-14 page-fault",
        _ => b"FAIL unexpected-trap",
    });
    // The instruction as the map of the kernel counts, from the start of the
    // image. Three traps put a word about the error in front of it. A page
    // fault also has an address.
    let instruction = unsafe { saved.add(matches!(vector, 8 | 13 | 14) as usize).read() };
    print(b" at image+");
    hex(instruction.wrapping_sub(core::ptr::addr_of!(__ImageBase) as usize));
    if vector == 14 {
        let address: usize;
        unsafe { asm!("mov {}, cr2", out(reg) address, options(nomem, nostack, preserves_flags)) };
        print(b" for ");
        hex(address);
    }
    print(b"\r\n");
    crate::halt()
}

extern "C" {
    /// The linker's name for the first byte of the kernel as it was loaded.
    static __ImageBase: u8;
}

fn hex(value: usize) {
    let mut text = [b'0'; 16];
    for (digit, place) in (0..16u32).zip(text.iter_mut().rev()) {
        *place = b"0123456789abcdef"[value.wrapping_shr(digit.wrapping_mul(4)) & 15];
    }
    print(&text);
}

pub unsafe fn install() {
    let base = addr_of_mut!(TSS) as u64;
    let ist = addr_of_mut!(EMERGENCY.0).add(1) as usize;
    write_unaligned((base as *mut u8).add(36).cast::<usize>(), ist);
    write_unaligned((base as *mut u8).add(102).cast::<u16>(), 104);
    write_unaligned(
        (base as *mut u8).add(44).cast::<usize>(),
        crate::task::stack_top(),
    );
    GDT[3] = 103 | ((base & 0xffffff) << 16) | (0x89 << 40) | (((base >> 24) & 255) << 56);
    GDT[4] = base >> 32;
    let gdt = Pointer {
        limit: 55,
        base: addr_of_mut!(GDT) as usize,
    };
    let idt = Pointer {
        limit: 4095,
        base: addr_of_mut!(IDT) as usize,
    };
    (*addr_of_mut!(IDT)).fill(gate(ms5_unexpected as *const () as usize));
    IDT[64] = gate(crate::task::ms5_tick as *const () as usize);
    IDT[65] = gate(crate::irq::ms5_keyboard as *const () as usize);
    IDT[66] = gate(crate::irq::ms5_uart as *const () as usize);
    IDT[67] = gate(crate::irq::ms5_sata as *const () as usize);
    IDT[68] = gate(crate::irq::ms5_pointer as *const () as usize);
    IDT[255] = gate(crate::task::ms5_spurious as *const () as usize);
    // DPL 3. Use IST2 for calls, keeping the exception stack separate.
    IDT[128] =
        (gate(crate::task::ms5_call as *const () as usize) & !(7 << 32)) | (2 << 32) | (3 << 45);
    IDT[0] = gate(ms5_divide as *const () as usize);
    for vector in [1, 3, 4, 5, 7, 16, 19] {
        IDT[vector] = gate(ms5_stray as *const () as usize);
    }
    for vector in [10, 11, 12, 17] {
        IDT[vector] = gate(ms5_stray_code as *const () as usize);
    }
    IDT[6] = gate(ms5_invalid as *const () as usize);
    IDT[8] = gate(ms5_double as *const () as usize);
    IDT[13] = gate(ms5_protection as *const () as usize);
    IDT[14] = gate(ms5_page as *const () as usize);
    asm!(
        "lgdt [{gdt}]", "push 8", "lea rax, [rip + 2f]", "push rax", "retfq",
        "2:", "mov ax, 16", "mov ds, ax", "mov es, ax", "mov ss, ax",
        "mov ax, 24", "ltr ax", "lidt [{idt}]",
        gdt=in(reg) &gdt, idt=in(reg) &idt, out("rax") _
    );
    if ms5_probe() != 1 {
        print(b"FAIL write-protection\r\n");
        crate::halt();
    }
    print(b"MS5 trap-14 write-protection=ok\r\n");
    if ms5_guard_read() != 1 || ms5_fetch() != 1 {
        print(b"FAIL guard-or-nx\r\n");
        crate::halt();
    }
    print(b"MS5 trap-14 guard=ok nx=ok\r\n");
}

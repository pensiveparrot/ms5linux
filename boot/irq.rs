//! Fixed destination I/O APIC routing for the VirtualBox profile.
use core::{
    arch::global_asm,
    ptr::{read_volatile, write_volatile},
};

pub unsafe fn route(irq: u32, vector: u32, level: bool) -> bool {
    let select = 0xfec00000 as *mut u32;
    let window = select.add(4);
    write_volatile(select, 1);
    let version = read_volatile(window);
    if version == u32::MAX || ((version >> 16) & 255) < irq {
        return false;
    }
    let destination = read_volatile(0xfee00020 as *const u32) & 0xff000000;
    if irq > 23 {
        return false;
    }
    let vector = vector | if level { 1 << 15 } else { 0 };
    let low = 0x10 + 2 * irq;
    write_volatile(select, low);
    write_volatile(window, vector | 0x10000);
    write_volatile(select, low + 1);
    write_volatile(window, destination);
    write_volatile(select, low);
    write_volatile(window, vector);
    if read_volatile(window) & 0x1a0ff != vector {
        return false;
    }
    true
}

unsafe extern "win64" fn interrupt(source: usize) {
    // A foreign program may hide memory that the drivers use.
    let tables = crate::schedule::enter();
    if source == 0 {
        crate::disk::interrupt();
    } else {
        crate::input::interrupt(source);
    }
    write_volatile(0xfee000b0 as *mut u32, 0);
    crate::schedule::leave(tables);
}

// IST1 has a 40-byte return frame. Seven volatile GPR pushes align
// FXSAVE64, followed by Win64 shadow space. Never switch tasks here.
global_asm!(r#"
.text
ms5_keyboard:
    push rcx
    mov ecx, 1
    jmp ms5_device
ms5_uart:
    push rcx
    mov ecx, 4
    jmp ms5_device
ms5_pointer:
    push rcx
    mov ecx, 12
    jmp ms5_device
ms5_sata:
    push rcx
    mov ecx, 0
ms5_device:
    push rax
    push rdx
    push r8
    push r9
    push r10
    push r11
    cld
    sub rsp, 544
    fxsave64 [rsp + 32]
    call {interrupt}
    fxrstor64 [rsp + 32]
    add rsp, 544
    pop r11
    pop r10
    pop r9
    pop r8
    pop rdx
    pop rax
    pop rcx
    iretq
"#, interrupt=sym interrupt);

extern "win64" {
    pub fn ms5_keyboard();
    pub fn ms5_uart();
    pub fn ms5_pointer();
    pub fn ms5_sata();
}

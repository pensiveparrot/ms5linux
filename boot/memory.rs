//! Freestanding compiler helpers. Callers provide valid ranges of n bytes and
//! a clear direction flag, as the x64 calling convention requires.
//! String instructions prevent optimization back into calls to these symbols.
use core::arch::{asm, global_asm};
use core::ffi::c_void;
use core::ptr::read_volatile;

#[no_mangle]
unsafe extern "C" fn memcpy(dst: *mut c_void, src: *const c_void, n: usize) -> *mut c_void {
    // The compiler guarantees non-overlapping ranges for memcpy.
    asm!("rep movsb", inout("rcx") n => _, inout("rdi") dst => _, inout("rsi") src => _,
         options(nostack, preserves_flags));
    dst
}

#[no_mangle]
unsafe extern "C" fn memmove(dst: *mut c_void, src: *const c_void, n: usize) -> *mut c_void {
    // Copy backwards only when the destination starts inside the source.
    if (dst as usize).wrapping_sub(src as usize) >= n {
        return memcpy(dst, src, n);
    }
    asm!("std", "rep movsb", "cld", inout("rcx") n => _,
         inout("rdi") (dst as usize).wrapping_add(n).wrapping_sub(1) => _,
         inout("rsi") (src as usize).wrapping_add(n).wrapping_sub(1) => _, options(nostack));
    dst
}

#[no_mangle]
unsafe extern "C" fn memset(dst: *mut c_void, value: i32, n: usize) -> *mut c_void {
    asm!("rep stosb", inout("rcx") n => _, inout("rdi") dst => _, in("al") value as u8,
         options(nostack, preserves_flags));
    dst
}

#[no_mangle]
unsafe extern "C" fn memcmp(left: *const c_void, right: *const c_void, n: usize) -> i32 {
    let (left, right) = (left.cast::<u8>(), right.cast::<u8>());
    let word = |at: *const u8| -> u64 {
        let value;
        asm!("mov {}, [{}]", out(reg) value, in(reg) at, options(nostack, readonly, preserves_flags));
        value
    };
    let mut i = 0;
    while n.wrapping_sub(i) >= 8 {
        let (a, b) = (word(left.add(i)), word(right.add(i)));
        if a != b {
            // The first differing byte decides, so compare in memory order.
            return if a.swap_bytes() < b.swap_bytes() { -1 } else { 1 };
        }
        i = i.wrapping_add(8);
    }
    while i < n {
        let (a, b) = (read_volatile(left.add(i)), read_volatile(right.add(i)));
        if a != b {
            return i32::from(a) - i32::from(b);
        }
        i = i.wrapping_add(1);
    }
    0
}

// The compiler calls this before it reserves RAX bytes of stack, when that is
// a page or more. Reading every page in order makes an overflow hit the
// unmapped guard page. All registers keep their values.
global_asm!(
    r#"
.globl ___chkstk_ms
___chkstk_ms:
    push rcx
    push rax
    lea rcx, [rsp + 24]
1:
    cmp rax, 4096
    jb 2f
    sub rcx, 4096
    test byte ptr [rcx], 0
    sub rax, 4096
    jmp 1b
2:
    sub rcx, rax
    test byte ptr [rcx], 0
    pop rax
    pop rcx
    ret
"#
);

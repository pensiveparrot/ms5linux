use core::arch::asm;

pub fn call(number: usize, ptr: usize, size: usize) -> usize {
    let result;
    unsafe {
        asm!("int 0x80", in("rcx") number, in("rdx") ptr, in("r8") size,
             lateout("rax") result, clobber_abi("win64"));
    }
    result
}

pub fn print(bytes: &[u8]) {
    call(1, bytes.as_ptr() as usize, bytes.len());
}

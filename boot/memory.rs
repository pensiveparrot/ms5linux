//! Freestanding compiler helpers. Callers provide valid ranges of n bytes.
//! Volatile accesses prevent optimization back into calls to these symbols.
use core::ffi::c_void;
use core::ptr::{read_volatile, write_volatile};

#[no_mangle]
unsafe extern "C" fn memcpy(dst: *mut c_void, src: *const c_void, n: usize) -> *mut c_void {
    // The compiler guarantees non-overlapping ranges for memcpy.
    for i in 0..n {
        write_volatile(
            dst.cast::<u8>().add(i),
            read_volatile(src.cast::<u8>().add(i)),
        );
    }
    dst
}

#[no_mangle]
unsafe extern "C" fn memset(dst: *mut c_void, value: i32, n: usize) -> *mut c_void {
    for i in 0..n {
        write_volatile(dst.cast::<u8>().add(i), value as u8);
    }
    dst
}

#[no_mangle]
unsafe extern "C" fn memcmp(left: *const c_void, right: *const c_void, n: usize) -> i32 {
    for i in 0..n {
        let a = read_volatile(left.cast::<u8>().add(i));
        let b = read_volatile(right.cast::<u8>().add(i));
        if a != b {
            return i32::from(a) - i32::from(b);
        }
    }
    0
}

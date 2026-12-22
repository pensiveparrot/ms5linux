use crate::abi::call;
pub fn exit(status: usize) -> ! {
    call(8, status, 0);
    loop {
        core::hint::spin_loop();
    }
}

// Length-prefixed snapshots. The kernel supplies a zero length for absent files.
pub fn input() -> (&'static [u8], &'static [u8]) {
    let bottom = 0x100004000usize as *const u8;
    let args = unsafe { core::slice::from_raw_parts(bottom, 113) };
    let file = unsafe { core::slice::from_raw_parts(bottom.add(128), 241) };
    (
        args.get(1..=usize::from(args[0])).unwrap_or_default(),
        file.get(1..=usize::from(file[0])).unwrap_or_default(),
    )
}

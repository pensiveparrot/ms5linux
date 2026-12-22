use crate::serial::print;

pub extern "win64" fn start() -> ! {
    print(b"MS5 KERNEL boot-services=off\r\n");
    unsafe {
        crate::traps::install();
    }
    print(b"MS5 paging=owned stack=guarded text=rx data=nx\r\n");
    let Some(disk) = (unsafe { crate::disk::Disk::mount() }) else {
        print(b"FAIL root-ahci\r\n");
        crate::halt();
    };
    let Some(fs) = (unsafe { crate::fs::Root::mount(disk) }) else {
        print(b"FAIL root-fs\r\n");
        crate::halt();
    };
    print(b"MS5 root=ahci ms5fs-v2\r\n");
    unsafe { crate::task::run(fs) }
}

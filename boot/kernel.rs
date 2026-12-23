use crate::serial::print;

pub extern "win64" fn start() -> ! {
    print(b"MS5 KERNEL boot-services=off\r\n");
    unsafe {
        crate::traps::install();
        crate::foreign::enable();
    crate::foreign::enable();
    }
    print(b"MS5 paging=owned stack=guarded text=rx data=nx\r\n");
    print(b"MS5 frames=dynamic partial-oom=ok\r\n");
    if unsafe { crate::fs::handles::probe() }.is_none() {
        print(b"FAIL VM handle isolation\r\n");
        crate::halt();
    }
    print(b"MS5 VM handles=private stale=blocked frames=reclaimed\r\n");
    let keyboard = crate::keyboard::init();
    print(if keyboard {
        b"MS5 keyboard=ps2\r\n"
    } else {
        b"MS5 keyboard=unavailable\r\n"
    });
    if crate::console::init() {
        print(b"MS5 framebuffer=ready\r\n");
    } else {
        print(b"MS5 framebuffer=unavailable\r\n");
    }
    unsafe {
        crate::task::timer();
    }
    let Some(mut disk) = (unsafe { crate::disk::Disk::mount() }) else {
        print(b"FAIL root-ahci\r\n");
        crate::halt();
    };
    unsafe { crate::home::start(&mut disk) };
    let Some(mut fs) = (unsafe { crate::fs::Root::mount(disk) }) else {
        print(b"FAIL root-fs\r\n");
        crate::halt();
    };
    fs.go_home();
    #[cfg(live)]
    print(b"MS5 LIVE root=ram - files disappear on power off or restart\r\n");
    #[cfg(not(live))]
    print(b"MS5 root=ahci ms5fs-v2\r\n");
    unsafe { crate::task::run(fs, keyboard) }
}

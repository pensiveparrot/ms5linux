use crate::serial::{input, print};

pub fn start(map: &[u8], stride: usize) -> ! {
    print(b"MS5 KERNEL boot-services=off\r\n");
    let mut free = 0u64;
    if stride < 40 {
        crate::halt();
    }
    for entry in map.chunks_exact(stride) {
        if entry.get(..4) == Some(&[7, 0, 0, 0]) {
            if let Some(bytes) = entry.get(24..32) {
                if let Ok(pages) = bytes.try_into() {
                    free = free.saturating_add(u64::from_le_bytes(pages));
                }
            }
        }
    }
    if free == 0 {
        print(b"FAIL no-free-pages\r\n");
        crate::halt();
    }
    print(b"MS5 memory-map=ok probing AHCI\r\n");

    let Some(disk) = (unsafe { crate::disk::Disk::mount() }) else {
        print(b"FAIL root-ahci\r\n");
        crate::halt();
    };
    let Some(mut fs) = crate::fs::Root::mount(disk) else {
        print(b"FAIL root-fs\r\n");
        crate::halt();
    };
    print(b"MS5 root=ahci ms5fs-v1\r\n");
    loop {
        print(b"ms5> ");
        let mut line = [0u8; 112];
        let mut n = 0;
        let mut overflow = false;
        loop {
            match input() {
                13 | 10 => break,
                8 | 127 if n > 0 => {
                    n -= 1;
                    print(b"\x08 \x08");
                }
                c @ 32..=126 if n < line.len() => {
                    line[n] = c;
                    n += 1;
                    print(&[c]);
                }
                32..=126 => overflow = true,
                _ => {}
            }
        }
        print(b"\r\n");
        if overflow {
            print(b"error: line too long\r\n");
            continue;
        }
        match line.get(..n).unwrap_or_default() {
            b"" => {}
            b"help" => print(b"pwd ls write NAME TEXT cat NAME rm NAME halt\r\n"),
            b"pwd" => print(b"/ (ahci)\r\n"),
            b"halt" => {
                print(b"MS5 halted\r\n");
                crate::halt();
            }
            command => fs.command(command),
        }
    }
}

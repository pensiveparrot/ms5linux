//! Shell and scheduler test worker. No runtime, direct ports or disk access.
#![no_std]
#![no_main]

use core::arch::asm;

mod abi;
mod korean;
#[path = "../boot/memory.rs"]
mod memory;
use abi::{call, print};

#[panic_handler]
fn stop(_: &core::panic::PanicInfo) -> ! {
    call(4, 0, 0);
    loop {
        core::hint::spin_loop();
    }
}

// All tasks address this unused word at the bottom of their private stack.
const SENTINEL: *mut u64 = 0x100004000usize as *mut u64;

fn map_page(index: usize) -> usize {
    call(16, index, 0)
}

fn worker(mode: usize) -> ! {
    // Fill the remaining quota and leave it mapped through exit or fault.
    for index in 0..15 {
        if map_page(index) != 0x100006000 + index * 4096 {
            call(8, 1, 0);
            loop {
                core::hint::spin_loop();
            }
        }
    }
    let page = map_page(15);
    let heap = page as *mut usize;
    let memory = page == 0x100015000
        && map_page(16) == usize::MAX
        && map_page(15) == usize::MAX
        && call(18, 0, 0) == usize::MAX
        && unsafe { heap.read_volatile() == 0 };
    if memory {
        unsafe {
            heap.write_volatile(mode);
        }
    }
    let clean = unsafe { core::ptr::read_volatile(SENTINEL) == 0 };
    unsafe {
        core::ptr::write_volatile(SENTINEL, mode as u64);
    }
    // Wait for timer preemption and subsequent restoration. The status call
    // never yields, so cooperative scheduling cannot satisfy this test.
    let (gpr, simd): (usize, usize);
    unsafe {
        // Win64 preserves R12 and XMM15 across the status syscall. Keep
        // distinct live values in both until at least one user-mode tick.
        asm!(
            "movq xmm15, r12",
            "mov ecx, 7",
            "mov edx, 1",
            "int 0x80",
            "2:",
            "pause",
            "mov ecx, 7",
            "xor edx, edx",
            "int 0x80",
            "test rax, rax",
            "jz 2b",
            "movq rax, xmm15",
            inout("r12") mode => gpr,
            lateout("rax") simd,
            out("xmm15") _,
            clobber_abi("win64")
        );
    }
    let restored =
        gpr == mode && simd == mode && unsafe { core::ptr::read_volatile(SENTINEL) == mode as u64 };
    let restricted = memory
        && unsafe { heap.read_volatile() == mode }
        && call(17, 15, 0) == page
        && call(17, 15, 0) == usize::MAX
        && map_page(15) == page
        && unsafe { heap.read_volatile() == 0 }
        && call(4, 0, 0) == usize::MAX
        && call(14, 0, 0) == usize::MAX
        && call(13, 0, 0) == usize::MAX
        && call(6, 1, 0) == usize::MAX
        && call(2, b"ls".as_ptr() as usize, 2) == usize::MAX;
    if clean && restored && restricted {
        match mode {
            1 => {
                call(8, 0, 0);
            }
            2 => unsafe {
                asm!("mov rax, [rcx]",in("rcx") 0x100003000usize,out("rax") _);
            },
            3 => unsafe {
                asm!("ud2");
            },
            4 => unsafe {
                asm!("hlt");
            },
            _ => {}
        }
    }
    if mode != 1 || !clean || !restored || !restricted {
        call(8, 1, 0);
    }
    loop {
        core::hint::spin_loop();
    }
}

/// Bytes of a command line, and of a settings file.
const LINE: usize = 240;

/// Completed commands from old to new, one after another. The stack is a single
/// page, so long commands leave room for fewer others.
struct History {
    text: [u8; 720],
    ends: [usize; 7],
    count: usize,
}

impl History {
    fn get(&self, index: usize) -> &[u8] {
        let end = |place: usize| self.ends.get(place).copied().unwrap_or(0);
        self.text.get(end(index.wrapping_sub(1))..end(index)).unwrap_or_default()
    }

    fn push(&mut self, line: &[u8]) {
        let mut used = self.ends.get(self.count.wrapping_sub(1)).copied().unwrap_or(0);
        while self.count >= self.ends.len() || used.wrapping_add(line.len()) > self.text.len() {
            // The oldest makes room.
            let gone = self.ends.first().copied().unwrap_or(0);
            for at in gone..used {
                let byte = self.text.get(at).copied().unwrap_or(0);
                if let Some(slot) = self.text.get_mut(at.wrapping_sub(gone)) {
                    *slot = byte;
                }
            }
            for place in 1..self.count {
                let end = self.ends.get(place).copied().unwrap_or(0).wrapping_sub(gone);
                if let Some(slot) = self.ends.get_mut(place.wrapping_sub(1)) {
                    *slot = end;
                }
            }
            self.count = self.count.wrapping_sub(1);
            used = used.wrapping_sub(gone);
        }
        for (slot, byte) in self.text.iter_mut().skip(used).zip(line) {
            *slot = *byte;
        }
        if let Some(slot) = self.ends.get_mut(self.count) {
            *slot = used.wrapping_add(line.len());
            self.count = self.count.wrapping_add(1);
        }
    }
}

fn launch(args: &[u8], pair: bool) {
    if call(
        if pair { 15 } else { 10 },
        args.as_ptr() as usize,
        args.len(),
    ) != 0
    {
        print(b"error: program unavailable\r\n");
        return;
    }
    let mut failed = false;
    for index in 0..if pair { 2 } else { 1 } {
        loop {
            match call(7, index, 0) {
                0 => core::hint::spin_loop(),
                1 => break,
                _ => {
                    failed = true;
                    break;
                }
            }
        }
    }
    if failed {
        print(b"error: program failed\r\n");
    }
}

fn probe() {
    unsafe {
        core::ptr::write_volatile(SENTINEL, 0x11);
    }
    if call(14, 0, 0) != 0 {
        print(b"FAIL spawn\r\n");
        return;
    }
    for (index, expected) in [1, 14, 6, 13].into_iter().enumerate() {
        let mut result = 0;
        for _ in 0..10000000 {
            result = call(7, index, 0);
            if result != 0 {
                break;
            }
            core::hint::spin_loop();
        }
        if result != expected || unsafe { core::ptr::read_volatile(SENTINEL) } != 0x11 {
            print(b"FAIL scheduler-probe\r\n");
            return;
        }
    }
    print(b"MS5 preemption=ok stacks=private faults=14,6,13 workers=4 registers=ok heap=ok\r\n");
}

fn previous(line: &[u8], end: usize) -> usize {
    call(21, line.as_ptr() as usize, end).min(end)
}

// Walk the same group boundaries as Backspace. Stop on or just after
// the requested byte when an edit joins two previously separate groups.
fn rewind(line: &[u8], mut end: usize, target: usize, erase: bool) -> usize {
    while end > target {
        let start = previous(line, end);
        if start < target || start >= end {
            break;
        }
        print(if erase { b"\x08 \x08" } else { b"\x08" });
        end = start;
    }
    end
}

fn forward(line: &[u8], start: usize, end: usize) {
    if let Some(bytes) = line.get(start..end).filter(|s| !s.is_empty()) {
        print(bytes);
    }
}

fn next_group(line: &[u8], pos: usize, mut end: usize) -> usize {
    while end > pos {
        let start = previous(line, end);
        if start <= pos || start >= end {
            break;
        }
        end = start;
    }
    end
}

fn edit(
    line: &mut [u8; LINE],
    n: &mut usize,
    pos: &mut usize,
    start: usize,
    end: usize,
    insert: &[u8],
) {
    let mut result = [0u8; LINE];
    let prefix = line.get(..start).unwrap_or_default();
    let suffix = line.get(end..*n).unwrap_or_default();
    let target = prefix.len().saturating_add(insert.len());
    let size = target.saturating_add(suffix.len());
    for (out, byte) in result
        .iter_mut()
        .zip(prefix.iter().chain(insert).chain(suffix))
    {
        *out = *byte;
    }
    forward(line, *pos, *n);
    rewind(line, *n, 0, true);
    *line = result;
    *n = size;
    forward(line, 0, size);
    *pos = rewind(line, size, target, false);
}

fn menu_digit(index: u8) -> u8 {
    b'0' + index.wrapping_add(1) % 10
}

fn shortcut(typed: &[u8]) -> &[u8] {
    match typed {
        b"1" => b"apps",
        b"2" => b"calc 6 * 7",
        b"3" => b"ls",
        b"4" => b"df",
        b"5" => b"vm caps",
        b"6" => b"vm media",
        b"7" => b"display large",
        b"8" => b"display normal",
        b"9" => b"display contrast",
        b"0" => b"display color",
        _ => typed,
    }
}

// Destination prompts reuse the command handlers and their collision checks.
const COPY: usize = 32;
const RENAME: usize = 33;
const RESTORE: usize = 34;

fn transfer(action: usize, document: &[u8; 256], dest: &[u8]) {
    let verb: &[u8] = match action {
        COPY => b"cp ",
        RENAME => b"mv ",
        _ => b"restore ",
    };
    let name = document[..16].iter().take_while(|&&b| b != 0);
    let mut command = [0u8; 41]; // longest verb, two 16-byte names and a space
    let mut len = 0usize;
    for (out, byte) in command.iter_mut().zip(
        verb.iter().chain(name).chain(b" ").chain(dest)
    ) {
        *out = *byte;
        len = len.saturating_add(1);
    }
    call(2, command.as_ptr() as usize, len);
}

// The browser supplies a validated, zero-padded name. Keep the query intact
// so cancel can redraw the same selection.
fn confirm_delete(document: &[u8; 256]) -> bool {
    let mut command = [0u8; 19];
    command[..3].copy_from_slice(b"rm ");
    let mut len = 3usize;
    for (out, &byte) in command[3..].iter_mut().zip(&document[..16]) {
        if byte == 0 {
            break;
        }
        *out = byte;
        len = len.saturating_add(1);
    }
    print(b"\r\n  Delete ");
    print(command.get(3..len).unwrap_or_default());
    print(b"?\r\n  Replaces the previous snapshot.\r\n  Y  Delete    Any other key  Cancel\r\n");
    loop {
        match call(0, 0, 0) {
            usize::MAX => continue,
            89 | 121 => {
                call(2, command.as_ptr() as usize, len);
                print(b"Use deleted before the next save.\r\n");
                return true;
            }
            _ => return false,
        }
    }
}

fn browse(document: &mut [u8; 256], query: &[u8], deleted: bool) -> Option<(usize, usize)> {
    document[16..].fill(0);
    for (out, byte) in document[16..].iter_mut().zip(query) {
        *out = *byte;
    }
    let ptr = document.as_mut_ptr() as usize;
    const LIST: usize = 28;
    const CURRENT: usize = 29;
    const PREVIOUS: usize = 30;
    let mut view = if deleted { 31 } else { LIST };
    let mut index = 0usize;
    loop {
        let count = call(view, ptr, index);
        if !(1..=32).contains(&count) {
            return None;
        }
        let last = count.saturating_sub(1);
        loop {
            index = match call(0, 0, 0) {
                1 => 0,
                5 => last,
                16 => if index == 0 { last } else { index.saturating_sub(1) },
                14 => if index == last { 0 } else { index.saturating_add(1) },
                2 => index.saturating_sub(5),
                6 => index.saturating_add(5).min(last),
                68 | 100 if !deleted && view != PREVIOUS => {
                    if confirm_delete(document) {
                        return None;
                    }
                    break;
                }
                67 | 99 if !deleted => {
                    return Some((0, if view == PREVIOUS { RESTORE } else { COPY }));
                }
                82 | 114 if !deleted && view != PREVIOUS => return Some((0, RENAME)),
                32 if !deleted => {
                    view = if view == LIST { CURRENT } else { LIST };
                    break;
                }
                9 if !deleted && view != LIST => {
                    view = if view == CURRENT { PREVIOUS } else { CURRENT };
                    break;
                }
                10 | 13 if deleted => {
                    let mut size = 0usize;
                    for &byte in &document[16..] {
                        if byte == 0 {
                            break;
                        }
                        size = size.saturating_add(1);
                    }
                    return Some((size, 27));
                }
                10 | 13 if view != PREVIOUS => {
                    let size = call(24, ptr, 0);
                    return (size <= 240).then_some((size, 25));
                }
                7 | 12 | 27 | 256..=258 => return None,
                _ => continue,
            };
            break;
        }
    }
}

fn view_sector(document: &mut [u8; 256], command: &[u8]) {
    document.fill(0);
    for (out, byte) in document.iter_mut().zip(command) {
        *out = *byte;
    }
    let mut key = 0;
    while call(34, document.as_mut_ptr() as usize, key) == 0 {
        loop {
            key = call(0, 0, 0);
            if matches!(key | 32, 110 | 112) {
                key |= 32;
                break;
            }
            match key {
                1 | 2 | 5 | 6 | 14 | 16 => break,
                7 | 10 | 13 | 27 | 256..=258 => return,
                _ => continue,
            }
        }
    }
}

fn registry() {
    let mut index = 0usize;
    let mut plan = None;
    let mut source = 0usize;
    loop {
        let count = match plan {
            Some(selected) => call(33, selected, source | 32 | index),
            None => call(33, index, 0),
        };
        if !(1..=32).contains(&count) {
            return;
        }
        let last = count.saturating_sub(1);
        loop {
            let key = call(0, 0, 0);
            if plan.is_none() && matches!(key | 32, 97 | 112) {
                source = if key | 32 == 112 { 128 } else { 0 };
                plan = Some(index);
                index = 0;
                break;
            }
            if plan.is_none() && (key == 79 || key == 111) {
                call(33, index, 2);
                return;
            }
            index = match key {
                1 => 0,
                5 => last,
                16 => if index == 0 { last } else { index.saturating_sub(1) },
                14 => if index == last { 0 } else { index.saturating_add(1) },
                2 => index.saturating_sub(5),
                6 => index.saturating_add(5).min(last),
                10 | 13 => {
                    if let Some(selected) = plan {
                        call(33, selected, source | 64 | index);
                    } else {
                        call(33, index, 1);
                    }
                    return;
                }
                7 | 27 | 256..=258 => return,
                _ => continue,
            };
            break;
        }
    }
}

fn wizard(document: &mut [u8; 256], name: &[u8]) {
    if name.len() > 16 {
        return print(b"usage: vm wizard NAME\r\n");
    }
    document[..16].fill(0);
    for (out, byte) in document.iter_mut().zip(name) {
        *out = *byte;
    }
    let ptr = document.as_mut_ptr() as usize;
    let mut index = 0usize;
    document[16..19].fill(0);
    while call(32, ptr, index) == 0 {
        loop {
            let key = call(0, 0, 0);
            match key | 32 {
                99 => document[16] = document[16].wrapping_add(1) % 5,
                109 => document[17] = document[17].wrapping_add(1) % 7,
                100 if index == 1 || index == 2 => {
                    document[18] = document[18].wrapping_add(1) % 6;
                }
                _ => {
                    index = match key {
                        16 => index.wrapping_add(3) & 3,
                        14 => index.wrapping_add(1) & 3,
                        key @ 49..=52 => key.wrapping_sub(49),
                        10 | 13 => {
                            call(32, ptr, index | 4);
                            return;
                        }
                        7 | 27 | 256..=258 => return print(b"canceled\r\n"),
                        _ => continue,
                    };
                    document[16..19].fill(0);
                }
            }
            break;
        }
    }
}

fn menu() {
    for chunk in concat!(
        "\r\n  QUICK MENU\r\n",
        "  Number or command\r\n",
        "  F5  Commands   F6  Settings\r\n",
        "  F7  Desktop    console  Text\r\n\r\n",
        "  1  Programs       2  Calculator demo\r\n",
        "  3  List files     4  Storage usage\r\n",
        "  5  VM features    6  RAM disks\r\n",
        "  7  Large text     8  Normal text\r\n",
        "  9  Contrast       0  Color\r\n\r\n",
        "  menu  Shortcuts  help  Commands\r\n",
        "  vm wizard NAME   vm registry\r\n",
        "  ls  cat NAME  trash  shutdown\r\n\r\n",
    ).as_bytes().chunks(112) {
        print(chunk);
    }
}

#[no_mangle]
pub extern "win64" fn shell() -> ! {
    let mode = call(5, 0, 0);
    if mode != 0 {
        worker(mode);
    }
    // Check unknown operations, supervisor pointers and a crossing end address.
    let initial: usize;
    unsafe {
        asm!("mov {}, fs:[0]",out(reg) initial,options(nostack,preserves_flags));
        asm!("mov qword ptr fs:[0], 1", options(nostack, preserves_flags));
    }
    if initial != 0
        || call(16, 0, 0) != usize::MAX
        || call(17, 0, 0) != usize::MAX
        || call(7, 4, 0) != usize::MAX
        || call(21, 0x100004fff, 2) != usize::MAX
        || call(21, 0x100002000, 1) != usize::MAX
        || call(21, 0x100021000, 1) != usize::MAX
        || call(21, 0x100004000, 241) != usize::MAX
        || call(32, 0x100004f01, 0) != usize::MAX
        || call(26, 0x100004f01, 0) != usize::MAX
        || call(27, 0x100004000, 241) != usize::MAX
        || call(99, 0, 0) != usize::MAX
        || call(1, 0x100000, 1) != usize::MAX
        || call(2, 0x100004fff, 2) != usize::MAX
        || call(1, usize::MAX, 2) != usize::MAX
        || call(1, 0x100004000, 241) != usize::MAX
        || call(2, 0x100004000, 241) != usize::MAX
        || call(2, 0x100004000, 0) != usize::MAX
    {
        print(b"FAIL syscall-bounds\r\n");
        call(4, 0, 0);
    }
    print(b"MS5 user-shell abi=1 bounds=ok\r\n");
    let before = call(3, 0, 0);
    for _ in 0..1000000 {
        if call(3, 0, 0) != before {
            break;
        }
        core::hint::spin_loop();
    }
    if call(3, 0, 0) == before {
        print(b"FAIL timer-stalled\r\n");
        call(4, 0, 0);
    }
    print(b"MS5 timer=advancing\r\n");
    if call(23, 0, 0) == 1 {
        menu();
    }
    // Seven completed commands and one draft, local to this shell's stack.
    let mut history = History { text: [0; 720], ends: [0; 7], count: 0 };
    let mut draft = [0u8; LINE];
    let mut drafted = 0usize;
    let mut document = [0u8; 256];
    let mut pending = None;
    'prompt: loop {
        let editing = pending.is_some();
        let mut cursor = history.count;
        let mut line = [0u8; LINE];
        let (mut n, save) = pending.take().unwrap_or((0, 0));
        let naming = matches!(save, COPY | RENAME | RESTORE);
        let limit = if naming { 16 } else { LINE };
        if !editing {
            call(35, 0, 0);
        }
        let label: &[u8] = match save {
            _ if !naming => if editing { b"edit> " } else { b"ms5> " },
            COPY => b"Copy as> ",
            RENAME => b"Rename to> ",
            _ => b"Restore as> ",
        };
        if editing && !naming {
            print(b"Enter save, Esc/Ctrl-G cancel (240 B)\r\n");
            print(label);
            line.copy_from_slice(&document[16..]);
            forward(&line, 0, n);
        } else {
            print(label);
        }
        let mut pos = n;
        let mut unsupported = false;
        let mut overflow = false;
        let mut invalid = false;
        let mut completing = false;
        let mut selection: Option<u8> = None;
        let mut active = 0u16;
        loop {
            let c = if completing {
                let byte = call(22, line.as_ptr() as usize, n);
                if !matches!(byte, 32..=126 | 512..=0xffff_ffff) {
                    completing = false;
                    continue;
                }
                byte
            } else {
                call(0, 0, 0)
            };
            if c == usize::MAX {
                core::hint::spin_loop();
                continue;
            }
            if editing && matches!(c, 7 | 27) {
                print(b"\r\ncanceled\r\n");
                continue 'prompt;
            }
            // Navigate the two-column menu only at an empty, valid prompt.
            // The preview never enters the editable line or history.
            if c == 7 || selection.is_some() {
                if n != 0 || invalid || overflow || unsupported {
                    continue;
                }
                let mut index = 0;
                if let Some(current) = selection.take() {
                    let digit = [menu_digit(current)];
                    let width = shortcut(&digit).len().saturating_add(4);
                    for _ in 0..width {
                        print(b"\x08 \x08");
                    }
                    index = match c {
                        2 | 6 => current ^ 1,
                        16 => current.wrapping_add(8) % 10,
                        14 => current.wrapping_add(2) % 10,
                        1 => 0,
                        5 => 9,
                        48..=57 => (c as u8 - b'0' + 9) % 10,
                        10 | 13 => {
                            line[0] = digit[0];
                            n = 1;
                            print(&digit);
                            break;
                        }
                        256 => { overflow = true; continue; }
                        257 => { invalid = true; continue; }
                        258 => { unsupported = true; continue; }
                        7 | 21 | 27 => continue,
                        _ => current,
                    };
                }
                selection = Some(index);
                let digit = [menu_digit(index)];
                print(b"[");
                print(&digit);
                print(b"] ");
                print(shortcut(&digit));
                continue;
            }
            let old = core::mem::take(&mut active);
            match c {
                12 if !editing && n == 0 && !invalid && !overflow && !unsupported => {
                    line[..5].copy_from_slice(b"files");
                    n = 5;
                    print(b"files");
                    break;
                }
                23 if !editing && n == 0 && !invalid && !overflow && !unsupported => {
                    line[..7].copy_from_slice(b"desktop");
                    n = 7;
                    print(b"desktop");
                    break;
                }
                259 => continue,
                260 => {
                    // Kernel text followed the prompt. Show the line again.
                    if !editing {
                        call(35, 0, 0);
                    }
                    print(label);
                    forward(&line, 0, n);
                    pos = rewind(&line, n, pos, false);
                }
                512..=639 => {
                    let Some((fixed, next)) = korean::step(old, (c - 512) as u8) else {
                        invalid = true;
                        continue;
                    };
                    // Every modern jamo and syllable is exactly three UTF-8 bytes.
                    let end = pos;
                    let start = if old == 0 { end } else { end.saturating_sub(3) };
                    let mut bytes = [0; 6];
                    let Some(value) = korean::encode(fixed, next, &mut bytes) else {
                        invalid = true;
                        continue;
                    };
                    let target = start.saturating_add(value.len());
                    if target.saturating_add(n.saturating_sub(end)) > limit {
                        overflow = true;
                        continue;
                    }
                    if end == n {
                        // Only the active cell needs repainting at the end of a line.
                        if let Some(dest) = line.get_mut(start..target) {
                            if old != 0 {
                                print(b"\x08");
                            }
                            for (out, &byte) in dest.iter_mut().zip(value) {
                                *out = byte;
                            }
                            print(value);
                            n = target;
                            pos = target;
                        }
                    } else {
                        edit(&mut line, &mut n, &mut pos, start, end, value);
                    }
                    if pos == target && previous(&line, pos) == pos.saturating_sub(3) {
                        active = next;
                    }
                }
                9 if !editing && n != 0 && pos == n && !invalid && !overflow => completing = true,
                13 | 10 => {
                    forward(&line, pos, n);
                    break;
                }
                1 => pos = rewind(&line, pos, 0, false),
                2 if pos > 0 => {
                    pos = previous(&line, pos);
                    print(b"\x08");
                }
                5 | 6 if pos < n => {
                    let end = if c == 5 { n } else { next_group(&line, pos, n) };
                    forward(&line, pos, end);
                    pos = end;
                }
                4 if pos < n => {
                    let start = pos;
                    let end = next_group(&line, pos, n);
                    edit(&mut line, &mut n, &mut pos, start, end, b"");
                }
                21 => {
                    forward(&line, pos, n);
                    rewind(&line, n, 0, true);
                    n = 0;
                    pos = 0;
                }
                16 | 14 if !editing && !overflow && !invalid => {
                    let next = if c == 16 { cursor.wrapping_sub(1) } else { cursor.wrapping_add(1) };
                    if next > history.count {
                        continue;
                    }
                    if cursor == history.count {
                        (draft, drafted) = (line, n);
                    }
                    forward(&line, pos, n);
                    rewind(&line, n, 0, true);
                    cursor = next;
                    let text = if next == history.count { draft.get(..drafted).unwrap_or_default() } else { history.get(next) };
                    n = text.len();
                    for (slot, byte) in line.iter_mut().zip(text) {
                        *slot = *byte;
                    }
                    pos = n;
                    if n != 0 {
                        print(line.get(..n).unwrap_or_default());
                    }
                }
                8 | 127 if pos > 0 => {
                    let start = previous(&line, pos);
                    if pos < n {
                        let end = pos;
                        edit(&mut line, &mut n, &mut pos, start, end, b"");
                    } else if start < n {
                        n = start;
                        pos = n;
                        print(b"\x08 \x08");
                    }
                }
                256 => overflow = true,
                257 => invalid = true,
                258 => unsupported = true,
                32..=126 | 259..=0xffff_ffff => {
                    let bytes = (c as u32).to_le_bytes();
                    let len = 4 - (c as u32).leading_zeros() as usize / 8;
                    if n.saturating_add(len) > limit {
                        overflow = true;
                        continue;
                    }
                    if pos < n {
                        let start = pos;
                        edit(
                            &mut line,
                            &mut n,
                            &mut pos,
                            start,
                            start,
                            bytes.get(..len).unwrap_or_default(),
                        );
                    } else if let Some(dest) = line.get_mut(n..n.saturating_add(len)) {
                        for (out, byte) in dest.iter_mut().zip(bytes) {
                            *out = byte;
                        }
                        print(dest);
                        n = n.saturating_add(len);
                        pos = n;
                    } else {
                        overflow = true;
                    }
                }
                _ => core::hint::spin_loop(),
            }
        }
        print(b"\r\n");
        if unsupported {
            print(b"error: unsupported escape sequence\r\n");
            continue;
        }
        if invalid {
            print(b"error: invalid UTF-8\r\n");
            continue;
        }
        if overflow {
            print(b"error: line too long\r\n");
            continue;
        }
        if naming {
            transfer(save, &document, line.get(..n).unwrap_or_default());
            continue;
        }
        if editing {
            document[16..].copy_from_slice(&line);
            call(save, document.as_mut_ptr() as usize, n);
            continue;
        }
        if n != 0 {
            history.push(line.get(..n).unwrap_or_default());
        }
        let typed = line.get(..n).unwrap_or_default();
        let command = shortcut(typed);
        if command.len() > typed.len() {
            print(command);
            print(b"\r\n");
        }
        if !command.is_empty() {
            let known = call(36, command.as_ptr() as usize, command.len());
            if known == 2 {
                // Sleep until the program has ended.
                while call(37, 0, 0) == usize::MAX {}
            }
            if known != 0 {
                continue;
            }
        }
        match command {
            b"" => {}
            b"menu" => menu(),
            b"vm registry" => registry(),
            cmd if cmd == b"vm media view" || cmd.starts_with(b"vm media view ")
                || cmd == b"vm media diff" || cmd.starts_with(b"vm media diff ") => {
                view_sector(&mut document, cmd);
            }
            b"vm wizard" => print(b"usage: vm wizard NAME\r\n"),
            cmd if cmd.starts_with(b"vm wizard ") => {
                wizard(&mut document, cmd.get(10..).unwrap_or_default());
            }
            b"files" | b"deleted" => pending = browse(&mut document, b"", command == b"deleted"),
            [b'f', b'i', b'l', b'e', b's', b' ', query @ ..] => {
                pending = browse(&mut document, query, false);
            }
            [b'e', b'd', b'i', b't', b' ', name @ ..]
            | [b'n', b'e', b'w', b' ', name @ ..] if name.len() <= 16 => {
                document[..16].fill(0);
                for (out, byte) in document.iter_mut().zip(name) {
                    *out = *byte;
                }
                let (open, save) = if command.starts_with(b"new ") { (26, 27) } else { (24, 25) };
                let size = call(open, document.as_mut_ptr() as usize, 0);
                if size <= 240 {
                    pending = Some((size, save));
                }
            }
            b"calc" => print(b"usage: calc INTEGER +|-|*|/|% INTEGER\r\n"),
            b"clear" => {
                call(12, 0, 0);
            }
            b"apps" => {
                call(11, 0, 0);
            }
            [b'r', b'u', b'n', b' ', args @ ..] => launch(args, false),
            [b'p', b'a', b'i', b'r', b' ', args @ ..] => launch(args, true),
            cmd @ ([b'c', b'a', b'l', b'c', b' ', ..]
            | [b'w', b'c', b' ', ..]
            | [b'g', b'r', b'e', b'p', b' ', ..]) => launch(cmd, false),
            b"probe" => probe(),
            b"probe-restart" => unsafe {
                call(14, 0, 0);
                asm!("ud2", options(noreturn));
            },
            b"shutdown" => {
                call(13, 0, 0);
            }
            b"halt" => {
                call(4, 0, 0);
            }
            command => {
                call(2, command.as_ptr() as usize, command.len());
            }
        }
    }
}

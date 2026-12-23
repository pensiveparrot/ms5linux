//! System calls and private memory of the desktop task.
use crate::{
    abi::{self, Exchange, File, Info, Request, FILE_COUNT},
    desk::{Documents, Layers},
    gfx::Rect,
    path::Path,
};
use core::arch::{asm, x86_64::__cpuid};

pub const NO_INFO: Info = Info {
    width: 0, height: 0, live: 0, layout: 0, ticks: 0, cycles: 0, idle_cycles: 0, clock: 0,
    free_frames: 0, total_frames: 0, arena_bytes: 0, keyboard_irqs: 0, pointer_irqs: 0,
    serial_irqs: 0, storage_irqs: 0, lost_events: 0, children: 0, pointer: 0, reserved: 0, home: 0,
};

fn call(op: usize, arg: usize) -> usize {
    let result;
    unsafe {
        asm!("int 0x80", in("rcx") op, in("rdx") arg, in("r8") 0usize,
             lateout("rax") result, clobber_abi("win64"));
    }
    result
}

// The kernel writes this block only while handling a call, so a reference
// taken afterwards stays valid until the next call.
fn exchange() -> &'static mut Exchange {
    unsafe { &mut *(abi::ARENA as *mut Exchange) }
}

pub fn info() -> Info {
    call(abi::INFO, 0);
    exchange().info
}

/// The programs of other systems that run now.
pub fn tasks() -> [abi::Task; abi::TASK_COUNT] {
    call(abi::TASKS, 0);
    exchange().tasks
}

/// End one of them. False if it is gone already.
pub fn end(number: u32) -> bool {
    call(abi::END, number as usize) == abi::OK
}

pub fn wait(ticks: u32, console: bool) -> usize {
    call(abi::WAIT, ticks as usize | if console { abi::WATCH_CONSOLE } else { 0 })
}

/// Timer interrupts since boot, about 62 per second on the tested profile.
pub fn ticks() -> u64 {
    call(abi::TICKS, 0) as u64
}

pub fn event() -> u64 {
    call(abi::EVENT, 0) as u64
}

pub fn present(area: Rect) {
    let part = |n: i32, shift: u32| (n.max(0) as usize & 0xffff) << shift;
    call(abi::PRESENT, part(area.x, 0) | part(area.y, 16) | part(area.w, 32) | part(area.h, 48));
}

/// The state of the terminal, the sign of every cell and its colors.
pub fn console() -> (abi::Console, &'static [u16], &'static [u16]) {
    call(abi::CONSOLE, 0);
    (exchange().console, &exchange().cells, &exchange().looks)
}

pub fn resize_console(cols: i32, rows: i32) {
    call(abi::RESIZE, (cols.max(1) as usize & 0xffff) | (rows.max(1) as usize & 0xffff) << 16);
}

pub fn send_key(code: u32) {
    call(abi::KEY, code as usize);
}

/// Show the rows that stand so many rows above the screen of the console.
pub fn view_console(back: u32) {
    call(abi::VIEW, back as usize);
}

/// Copy both tables out and return the current generation.
pub fn files(current: &mut [File; FILE_COUNT], previous: &mut [File; FILE_COUNT], older: &mut bool) -> u32 {
    call(abi::FILES, 0);
    let block = exchange();
    *current = block.files;
    *previous = block.previous;
    *older = block.has_previous != 0;
    block.generation
}

fn record(name: &[u8], rest: &[u8]) {
    let bytes = &mut exchange().record;
    bytes.fill(0);
    let (key, body) = bytes.split_at_mut(abi::NAME_BYTES);
    for (out, &byte) in key.iter_mut().zip(name).chain(body.iter_mut().zip(rest)) {
        *out = byte;
    }
}

pub fn save(name: &str, text: &[u8], create: bool) -> usize {
    if name.len() > abi::NAME_BYTES {
        return abi::BAD_NAME;
    }
    if text.len() > abi::TEXT_BYTES {
        return abi::BAD_TEXT;
    }
    record(name.as_bytes(), text);
    call(abi::SAVE, text.len() | if create { abi::CREATE } else { 0 })
}

pub fn delete(name: &str) -> usize {
    record(name.as_bytes(), b"");
    call(abi::DELETE, 0)
}

pub fn rename(old: &str, new: &str) -> usize {
    if new.len() > abi::NAME_BYTES {
        return abi::BAD_NAME;
    }
    record(old.as_bytes(), new.as_bytes());
    call(abi::RENAME, 0)
}

/// Run one operation on the file tree. The buffer lies in the arena.
pub fn tree(op: usize, request: &mut Request, buffer: &mut [u8]) -> usize {
    (request.buffer, request.length) = (buffer.as_mut_ptr() as u64, buffer.len() as u64);
    exchange().request = *request;
    let result = call(abi::TREE, op);
    *request = exchange().request;
    result
}

/// Item that the shell asked to show.
pub fn opened() -> Option<Path> {
    (call(abi::OPENED, 0) == abi::OK).then(|| exchange().request.path)
}

pub fn exit(kind: usize) {
    call(abi::EXIT, kind);
}

pub fn layout(index: usize) {
    call(abi::LAYOUT, index);
}

/// One line on the serial log, for diagnostics and automated checks.
pub fn log(text: &str) {
    let bytes = &mut exchange().record;
    let used = text.len().min(bytes.len());
    for (out, byte) in bytes.iter_mut().zip(text.bytes()) {
        *out = byte;
    }
    call(abi::LOG, used);
}

/// CPUID vendor string and whether VMX, SVM and a hypervisor are visible.
pub fn processor() -> ([u8; 12], bool, bool, bool) {
    let basic = __cpuid(0);
    let mut vendor = [0; 12];
    for (part, register) in vendor.chunks_exact_mut(4).zip([basic.ebx, basic.edx, basic.ecx]) {
        for (out, byte) in part.iter_mut().zip(register.to_le_bytes()) {
            *out = byte;
        }
    }
    let one = __cpuid(1);
    let svm = __cpuid(0x8000_0000).eax >= 0x8000_0001 && __cpuid(0x8000_0001).ecx & 4 != 0;
    (vendor, one.ecx & 32 != 0, svm, one.ecx >> 31 != 0)
}

/// Largest cached window preview and the number of them.
pub const PREVIEW: (i32, i32) = (320, 210);
pub const PREVIEWS: usize = 8;

/// Host checks replace this to find controls by their visible text.
pub fn drawn(_area: Rect, _text: &str) {}

/// Pixel layers, glyph storage and document buffers after the exchange block.
///
/// # Safety
/// Call once at startup. A second call would alias every buffer.
pub unsafe fn memory(info: &Info) -> (Layers, &'static mut [u8], Documents) {
    let count = info.width as usize * info.height as usize;
    let end = abi::ARENA + info.arena_bytes as usize;
    let mut next = abi::PIXELS;
    let mut words = |count: usize, limit: usize| {
        let start = next;
        next = (start + count * 4).min(limit);
        core::slice::from_raw_parts_mut(start as *mut u32, (next - start) / 4)
    };
    let drawing = end - abi::DOCUMENTS;
    let layers = Layers {
        screen: words(count, drawing),
        wallpaper: words(count, drawing),
        frosted: words(count, drawing),
        work: words(count, drawing),
        previews: words((PREVIEW.0 * PREVIEW.1) as usize * PREVIEWS, drawing),
    };
    let ink = words((drawing - abi::PIXELS) / 4, drawing);
    let ink = core::slice::from_raw_parts_mut(ink.as_mut_ptr().cast(), ink.len() * 4);
    let mut bytes = |count: usize| {
        let part = words(count / 4, end);
        core::slice::from_raw_parts_mut(part.as_mut_ptr().cast::<u8>(), part.len() * 4)
    };
    let documents = Documents::new(&mut bytes);
    (layers, ink, documents)
}

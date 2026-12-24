//! Signals of Linux programs: what happens without a handler, and calls of the
//! handlers that a program has. The frame on its stack has the format of Linux,
//! because programs read and change it.
use crate::{
    foreign::Program,
    schedule::Context,
};

#[derive(Clone, Copy)]
pub struct Handler {
    /// Zero for the usual reaction, one to ignore the signal.
    pub address: usize,
    pub flags: usize,
    /// Code that makes the call back into the kernel.
    pub back: usize,
    pub mask: u64,
}

pub const INTERRUPT: usize = 2;
pub const PIPE: usize = 13;
pub const CHILD: usize = 17;
pub const ALARM: usize = 14;
/// Go on after a halt. The one from the keyboard that halts a program, and the
/// one for a program that reads the keyboard while another one has it.
pub const CONTINUE: usize = 18;
pub const PAUSE: usize = 20;
pub const KEYBOARD: usize = 21;
/// For a program that changes the terminal while another one has it.
pub const SCREEN: usize = 22;
/// What a handler reads as the reason when a clock of the program sent the signal.
pub const TIMED: usize = 0xffff_fffe;
const KILL: u64 = 1 << 8;
/// Signals that do nothing unless a program has a handler: a child has news,
/// go on, urgent data and another size of the terminal.
const QUIET: u64 = 0b11 << 16 | 1 << 22 | 1 << 27;
/// Signals that halt a program unless it has a handler. The first of them
/// always does.
const HALTS: u64 = 0b1111 << 18;
/// Nothing holds these two back: the end, and the halt that cannot be refused.
const FORCED: u64 = KILL | 1 << 18;

const OWN_STACK: usize = 0x0800_0000;
const RESTART: usize = 0x1000_0000;
const NOT_BLOCKED: usize = 0x4000_0000;
const ONCE: usize = 0x8000_0000;

/// Place of each register of Linux' frame in the frame of the scheduler.
const ORDER: [usize; 15] = [7, 6, 5, 4, 3, 2, 1, 0, 9, 10, 8, 12, 14, 13, 11];
const RESULT: usize = 13;
const WORDS: usize = 38;

impl Program {
    /// Send a signal to this thread only, or to the whole program. Programs do
    /// not see the ones that they ignore.
    pub fn notify(&mut self, number: usize, only: bool) {
        let bit = 1u64.wrapping_shl((number as u32).wrapping_sub(1));
        // A halted program goes on the moment it is told to, or told to end,
        // whatever it does about the signal. Going on and halting undo
        // each other while they wait.
        if matches!(number, 9 | CONTINUE) && self.halted != 0 {
            (self.halted, self.news) = (0, 2);
        }
        if number == CONTINUE {
            self.signals &= !HALTS;
            self.pending &= !HALTS;
        } else if HALTS & bit != 0 {
            let going = !(1u64 << (CONTINUE - 1));
            self.signals &= going;
            self.pending &= going;
        }
        let ignored = self.handlers.get(number.wrapping_sub(1)).is_none_or(|h| h.address == 1 || h.address == 0 && QUIET & bit != 0);
        if ignored {
            return;
        }
        if only {
            self.pending |= bit;
        } else {
            self.signals |= bit;
        }
    }

    /// Signals that this thread has to look at now.
    pub fn due(&self) -> u64 {
        (self.pending | self.signals) & (!self.mask | FORCED)
    }
}

/// Call the handlers of all signals that wait. An error is the signal that ends
/// the program. One that halts it is noted in the program, and the rest waits
/// until it goes on.
pub unsafe fn deliver(program: &mut Program, frame: &mut Context) -> Result<(), usize> {
    while program.due() != 0 && program.halted == 0 {
        let index = program.due().trailing_zeros();
        let bit = 1u64.wrapping_shl(index);
        program.pending &= !bit;
        program.signals &= !bit;
        let number = (index as usize).wrapping_add(1);
        let timed = program.timed & bit != 0;
        program.timed &= !bit;
        let handler = *program.handlers.get(index as usize).ok_or(number)?;
        match handler.address {
            0 if QUIET & bit != 0 => {}
            0 if HALTS & bit != 0 => (program.halted, program.news) = (number as u8, 1),
            0 => return Err(number),
            1 => {}
            _ => enter(program, frame, number, handler, if timed { TIMED } else { 0 }, 0).ok_or(11usize)?,
        }
    }
    Ok(())
}

/// The program did something that the processor refused. Returns its number
/// unless the program has a handler for that.
pub unsafe fn fault(program: &mut Program, frame: &mut Context, vector: usize, address: usize, known: bool) -> Result<(), usize> {
    let number: usize = match vector {
        6 => 4,
        1 | 3 => 5,
        16 | 19 | 32 => 8,
        17 => 7,
        _ => 11,
    };
    let bit = 1u64.wrapping_shl(number as u32 - 1);
    let handler = *program.handlers.get(number.wrapping_sub(1)).ok_or(number)?;
    if handler.address <= 1 || program.mask & bit != 0 {
        return Err(number);
    }
    let (code, address) = match vector {
        14 => (if known { 2 } else { 1 }, address),
        32 => (1, frame.rip),
        _ => (128, frame.rip),
    };
    enter(program, frame, number, handler, code, address).ok_or(number)
}

/// Let the thread go on in a handler. Everything it needs to come back is on
/// the stack that the handler uses.
unsafe fn enter(program: &mut Program, frame: &mut Context, number: usize, handler: Handler, code: usize, address: usize) -> Option<()> {
    if core::mem::take(&mut program.repeating) {
        // Reading and waiting for children start again if the program wants
        // that. Everything that waits for a time reports the interruption.
        let again = handler.flags & RESTART != 0 && matches!(frame.regs[RESULT], 0 | 1 | 19 | 20 | 61);
        if !again {
            frame.rip = frame.rip.wrapping_add(2);
            frame.regs[RESULT] = if program.woken { 0 } else { 4usize.wrapping_neg() };
            program.wake = 0;
        }
        program.woken = false;
    }
    let mask = program.before.take().unwrap_or(program.mask);
    let (base, size) = program.spare;
    let inside = size != 0 && frame.rsp > base && frame.rsp.wrapping_sub(base) <= size;
    let top = if handler.flags & OWN_STACK != 0 && size != 0 && !inside { base.wrapping_add(size) } else { frame.rsp.wrapping_sub(128) };
    let image = top.wrapping_sub(512) & !63;
    let at = (image.wrapping_sub(448) & !15).wrapping_add(8);
    let (context, facts) = (at.wrapping_add(8), at.wrapping_add(8 + WORDS * 8));
    let mut words = [0usize; WORDS];
    words[2..5].copy_from_slice(&[base, if size == 0 { 2 } else { inside as usize }, size]);
    for (slot, place) in words[5..20].iter_mut().zip(ORDER) {
        *slot = *frame.regs.get(place)?;
    }
    words[20..24].copy_from_slice(&[frame.rsp, frame.rip, frame.flags, 0x2b_0000_0000_0033]);
    (words[27], words[28], words[37]) = (address, image, mask as usize);
    program.write(image, &frame.fx)?;
    program.write(at, &handler.back.to_le_bytes())?;
    for (index, word) in (0..WORDS).zip(words) {
        program.write(context.wrapping_add(index.wrapping_mul(8)), &word.to_le_bytes())?;
    }
    program.write(facts, &[0; 128])?;
    for (index, word) in (0..3usize).zip([number, code, address]) {
        program.write(facts.wrapping_add(index.wrapping_mul(8)), &word.to_le_bytes())?;
    }
    let bit = 1u64.wrapping_shl(number as u32 - 1);
    program.mask |= handler.mask | if handler.flags & NOT_BLOCKED != 0 { 0 } else { bit };
    if handler.flags & ONCE != 0 {
        program.handlers.get_mut(number.wrapping_sub(1))?.address = 0;
    }
    (frame.regs[9], frame.regs[10], frame.regs[14], frame.regs[RESULT]) = (number, facts, context, 0);
    (frame.rsp, frame.rip, frame.flags) = (at, handler.address, 0x202);
    usable(frame.rip)
}

/// The processor refuses other addresses while it returns to a program, and
/// that would be a fault of the kernel.
fn usable(address: usize) -> Option<()> {
    (address < 1 << 47).then_some(())
}

/// A handler is done. Go back to where the thread was.
pub unsafe fn back(program: &mut Program, frame: &mut Context) -> Option<()> {
    let from = frame.rsp;
    let mut words = [0usize; WORDS];
    for (index, word) in (0..WORDS).zip(words.iter_mut()) {
        *word = program.word(from.wrapping_add(index.wrapping_mul(8)))?;
    }
    for (value, place) in words[5..20].iter().zip(ORDER) {
        *frame.regs.get_mut(place)? = *value;
    }
    (frame.rsp, frame.rip) = (words[20], words[21]);
    frame.flags = words[22] & 0xcd5 | 0x202;
    program.mask = words[37] as u64;
    if words[28] != 0 {
        program.read(words[28], &mut frame.fx)?;
        // Undefined control bits would be a fault of the kernel as well.
        (frame.fx[26], frame.fx[27]) = (0, 0);
    }
    usable(frame.rip)
}

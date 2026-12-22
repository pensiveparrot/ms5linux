//! Bounded software diagnostic. No native execution or hardware port access.
type Error = &'static [u8];
const HEX: Error = b"error: expected pairs of hexadecimal digits\r\n";
const FETCH: Error = b"error: instruction outside VM code range\r\n";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    Fetch,
    Opcode,
    Port,
    OutputByte,
    OutputFull,
    Limit,
}

impl Fault {
    pub fn message(self) -> Error {
        match self {
            Self::Fetch => FETCH,
            Self::Opcode => b"error: unsupported VM instruction\r\n",
            Self::Port => b"error: unsupported virtual port\r\n",
            Self::OutputByte => b"error: nonprintable virtual COM1 byte\r\n",
            Self::OutputFull => b"error: virtual COM1 output full\r\n",
            Self::Limit => b"error: VM instruction limit\r\n",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    Halt,
    Stop,
    Close,
    Reset,
    Fault(Fault),
}

impl Reason {
    pub fn label(self) -> &'static [u8] {
        match self {
            Self::Halt => b"halt",
            Self::Stop => b"stop",
            Self::Close => b"close",
            Self::Reset => b"shell-reset",
            Self::Fault(Fault::Fetch) => b"fetch",
            Self::Fault(Fault::Opcode) => b"opcode",
            Self::Fault(Fault::Port) => b"port",
            Self::Fault(Fault::OutputByte) => b"nonprintable",
            Self::Fault(Fault::OutputFull) => b"output-full",
            Self::Fault(Fault::Limit) => b"limit",
        }
    }
}

// Store only numeric metadata and a closed set of reasons. Never retain a
// reference to a session, source file, guest memory or console buffers.
#[derive(Clone, Copy)]
pub struct Record {
    pub id: u32,
    pub reason: Reason,
    pub offset: u32,
    pub completed: u32,
}

pub struct History([Option<Record>; 8]);

impl History {
    pub const fn new() -> Self {
        Self([None; 8])
    }

    pub fn record(&mut self, id: u32, session: &Session, reason: Reason) {
        let mut entry = Some(Record {
            id,
            reason,
            offset: session.last_ip as u32,
            completed: 256u32.saturating_sub(session.remaining),
        });
        for slot in &mut self.0 {
            core::mem::swap(slot, &mut entry);
            if entry.is_none() {
                break;
            }
        }
    }

    pub fn entries(&self, id: Option<u32>) -> impl Iterator<Item = &Record> {
        self.0
            .iter()
            .flatten()
            .filter(move |r| id.is_none_or(|i| i == r.id))
    }
}

pub fn decode<'a>(text: &[u8], out: &'a mut [u8]) -> Result<&'a [u8], Error> {
    fn digit(c: u8) -> Result<u8, Error> {
        match c {
            b'0'..=b'9' => Ok(c - b'0'),
            b'a'..=b'f' => Ok(c - b'a' + 10),
            b'A'..=b'F' => Ok(c - b'A' + 10),
            _ => Err(HEX),
        }
    }
    if text.is_empty() || text.len() % 2 != 0 {
        return Err(HEX);
    }
    let bytes = out.get_mut(..text.len() / 2).ok_or(HEX)?;
    for (pair, byte) in text.chunks_exact(2).zip(bytes.iter_mut()) {
        let [hi, lo] = pair else { return Err(HEX) };
        *byte = digit(*hi)? << 4 | digit(*lo)?;
    }
    Ok(bytes)
}

#[derive(Default)]
struct Cpu {
    ip: usize,
    dx: u16,
    al: u8,
    zero: bool,
}

enum Exit {
    Continue,
    In(u16),
    Out(u16, u8),
    Halt,
}

impl Cpu {
    fn fetch(&mut self, code: &[u8]) -> Result<u8, Fault> {
        let byte = *code.get(self.ip).ok_or(Fault::Fetch)?;
        self.ip = self.ip.checked_add(1).ok_or(Fault::Fetch)?;
        Ok(byte)
    }

    fn step(&mut self, code: &[u8]) -> Result<Exit, Fault> {
        match self.fetch(code)? {
            0x90 => {}
            0xba => self.dx = u16::from_le_bytes([self.fetch(code)?, self.fetch(code)?]),
            0xb0 => self.al = self.fetch(code)?,
            0xec => return Ok(Exit::In(self.dx)),
            0xee => return Ok(Exit::Out(self.dx, self.al)),
            0x3c => self.zero = self.al == self.fetch(code)?,
            0xa8 => self.zero = self.al & self.fetch(code)? == 0,
            op @ (0x74 | 0x75 | 0xeb) => {
                let delta = self.fetch(code)? as i8;
                if op == 0xeb || (op == 0x74) == self.zero {
                    self.ip = self
                        .ip
                        .checked_add_signed(delta as isize)
                        .ok_or(Fault::Fetch)?;
                }
            }
            0xf4 => return Ok(Exit::Halt),
            _ => return Err(Fault::Opcode),
        }
        Ok(Exit::Continue)
    }
}

const INPUT_FULL: Error = b"error: virtual COM1 input full\r\n";

struct Queue<const N: usize> {
    bytes: [u8; N],
    head: usize,
    len: usize,
}

impl<const N: usize> Default for Queue<N> {
    fn default() -> Self {
        Self { bytes: [0; N], head: 0, len: 0 }
    }
}

impl<const N: usize> Queue<N> {
    fn append(&mut self, byte: u8) -> Result<(), Error> {
        if self.len >= N {
            return Err(INPUT_FULL);
        }
        let tail = self.head.wrapping_add(self.len) % N;
        self.bytes[tail] = byte;
        self.len = self.len.saturating_add(1);
        Ok(())
    }

    fn push(&mut self, text: &[u8]) -> Result<(), Error> {
        if text.is_empty() || !text.iter().all(|b| (0x20..=0x7e).contains(b)) {
            return Err(b"error: expected printable ASCII input\r\n");
        }
        if text.len() > self.bytes.len().saturating_sub(self.len) {
            return Err(INPUT_FULL);
        }
        // Validate the complete request before appending any bytes.
        for &byte in text {
            self.append(byte)?;
        }
        Ok(())
    }

    fn pop(&mut self) -> Option<u8> {
        self.len = self.len.checked_sub(1)?;
        let byte = *self.bytes.get(self.head)?;
        self.head = self.head.wrapping_add(1) % self.bytes.len();
        Some(byte)
    }
}

// Polling-only COM1. Divisor writes configure the latch without transmitting
// data. No virtual register is forwarded to the host UART.
#[derive(Default)]
struct Registers {
    line: u8,
    divisor_low: u8,
    divisor_high: u8,
    fifo_enabled: bool,
    modem: u8,
    scratch: u8,
    echo: Queue<16>,
    overrun: bool,
}

impl Registers {
    fn loopback(&self) -> bool {
        self.modem & 0x10 != 0
    }

    fn reset_echo(&mut self) {
        self.echo = Queue::default();
        self.overrun = false;
    }

    fn transmit_local(&mut self, byte: u8) {
        if (!self.fifo_enabled && self.echo.len != 0) || self.echo.append(byte).is_err() {
            self.overrun = true;
        }
    }

    fn dlab(&self) -> bool {
        self.line & 0x80 != 0
    }
}

pub struct Session {
    uart: Registers,
    cpu: Cpu,
    last_ip: usize,
    code: [u8; 120],
    len: usize,
    input: Queue<64>,
    waiting: bool,
    output: [u8; 64],
    used: usize,
    remaining: u32,
}

impl Session {
    pub fn new(code: &[u8]) -> Result<Self, Error> {
        let mut snapshot = [0; 120];
        snapshot
            .get_mut(..code.len())
            .ok_or(FETCH)?
            .copy_from_slice(code);
        Ok(Self {
            uart: Registers::default(),
            cpu: Cpu::default(),
            last_ip: 0,
            code: snapshot,
            len: code.len(),
            input: Queue::default(),
            waiting: false,
            output: [0; 64],
            used: 0,
            remaining: 256,
        })
    }

    pub fn enqueue(&mut self, text: &[u8]) -> Result<(), Error> {
        self.input.push(text)?;
        self.waiting = false;
        Ok(())
    }

    pub fn queued(&self) -> usize {
        self.input.len
    }

    pub fn waiting(&self) -> bool {
        self.waiting
    }

    pub fn remaining(&self) -> u32 {
        self.remaining
    }

    // Only a clean HLT publishes the buffered output. Each instruction,
    // including an OUT or HLT, counts against both limits.
    pub fn advance(&mut self, steps: u32) -> Result<Option<&[u8]>, Fault> {
        let code = self.code.get(..self.len).ok_or(Fault::Fetch)?;
        for _ in 0..steps {
            let next_budget = self.remaining.checked_sub(1).ok_or(Fault::Limit)?;
            let ip = self.cpu.ip;
            self.last_ip = ip;
            match self.cpu.step(code)? {
                Exit::In(0x3f8) if self.uart.dlab() => self.cpu.al = self.uart.divisor_low,
                Exit::In(0x3f9) if self.uart.dlab() => self.cpu.al = self.uart.divisor_high,
                Exit::In(0x3f9) => self.cpu.al = 0, // Interrupts disabled.
                Exit::In(0x3fa) => self.cpu.al = if self.uart.fifo_enabled { 0xc1 } else { 1 },
                Exit::In(0x3fb) => self.cpu.al = self.uart.line,
                Exit::In(0x3fc) => self.cpu.al = self.uart.modem,
                Exit::In(0x3ff) => self.cpu.al = self.uart.scratch,
                Exit::In(0x3f8) if self.uart.loopback() => {
                    self.cpu.al = self.uart.echo.pop().unwrap_or(0);
                }
                Exit::In(0x3f8) => {
                    let Some(byte) = self.input.pop() else {
                        // Retry the same IN on resume. It has not retired yet.
                        self.cpu.ip = ip;
                        self.waiting = true;
                        return Ok(None);
                    };
                    self.cpu.al = byte;
                }
                Exit::In(0x3fd) if self.uart.loopback() => {
                    let ready = u8::from(self.uart.echo.len != 0);
                    self.cpu.al = 0x60 | ready | (u8::from(self.uart.overrun) << 1);
                    self.uart.overrun = false;
                }
                Exit::In(0x3fd) => {
                    // Virtual line status: data ready, holding register and transmitter empty.
                    let ready = u8::from(self.input.len != 0);
                    let transmit = if self.used < self.output.len() { 0x60 } else { 0 };
                    self.cpu.al = transmit | ready;
                }
                Exit::In(_) => return Err(Fault::Port),
                Exit::Continue => {}
                Exit::Halt => {
                    self.remaining = next_budget;
                    return self
                        .output
                        .get(..self.used)
                        .map(Some)
                        .ok_or(Fault::OutputFull);
                }
                Exit::Out(0x3f8, byte) if self.uart.dlab() => self.uart.divisor_low = byte,
                Exit::Out(0x3f9, byte) if self.uart.dlab() => self.uart.divisor_high = byte,
                Exit::Out(0x3f9, 0) => {}
                Exit::Out(0x3fa, value @ 0..=7) => {
                    let enabled = value & 1 != 0;
                    if self.uart.fifo_enabled != enabled || value & 2 != 0 {
                        self.uart.reset_echo();
                    }
                    self.uart.fifo_enabled = enabled;
                    if value & 2 != 0 && !self.uart.loopback() {
                        self.input = Queue::default();
                    }
                    // Transmission is immediate. Bit 2 cannot erase captured output.
                }
                Exit::Out(0x3fb, line @ (0 | 3 | 0x80 | 0x83)) => self.uart.line = line,
                Exit::Out(0x3fc, modem @ 0..=31) => {
                    if (self.uart.modem ^ modem) & 0x10 != 0 {
                        self.uart.reset_echo();
                    }
                    self.uart.modem = modem;
                }
                Exit::Out(0x3f8, byte) if self.uart.loopback() => self.uart.transmit_local(byte),
                Exit::Out(0x3ff, byte) => self.uart.scratch = byte,
                Exit::Out(0x3f8, byte @ 0x20..=0x7e) => {
                    *self.output.get_mut(self.used).ok_or(Fault::OutputFull)? = byte;
                    self.used = self.used.checked_add(1).ok_or(Fault::OutputFull)?;
                }
                Exit::Out(0x3f8, _) => return Err(Fault::OutputByte),
                Exit::Out(_, _) => return Err(Fault::Port),
            }
            self.remaining = next_budget;
        }
        if self.remaining == 0 {
            return Err(Fault::Limit);
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exit_history_is_bounded_and_records_faulting_instruction() {
        let mut history = History::new();
        let mut s = Session::new(&[0x90, 0xba, 0xff]).unwrap();
        assert_eq!(s.advance(1), Ok(None));
        let fault = s.advance(5).unwrap_err();
        assert_eq!(fault.message(), FETCH);
        for id in 1..=10 {
            history.record(id, &s, Reason::Fault(fault));
        }
        let ids: Vec<_> = history.entries(None).map(|r| r.id).collect();
        assert_eq!(ids, [10, 9, 8, 7, 6, 5, 4, 3]);
        assert_eq!(history.entries(Some(2)).count(), 0);
        let r = history.entries(Some(4)).next().unwrap();
        assert_eq!((r.offset, r.completed), (1, 1));
        assert_eq!(r.reason.label(), b"fetch");
        for reason in [Reason::Halt, Reason::Stop, Reason::Close, Reason::Reset] {
            history.record(10, &s, reason);
        }
        assert_eq!(history.entries(Some(10)).count(), 5);
    }

    #[test]
    fn pause_across_output_and_resume() {
        let mut bytes = [0; 120];
        let code = decode(b"BAf803b04fee90b04beef4", &mut bytes).unwrap();
        let mut session = Session::new(code).unwrap();
        bytes.fill(0);
        assert_eq!(session.advance(3), Ok(None));
        assert_eq!(session.remaining(), 253);
        assert_eq!(session.advance(2), Ok(None));
        assert_eq!(session.advance(2), Ok(Some(&b"OK"[..])));
        assert!(Session::new(&[0xee]).unwrap().advance(1).is_err());
        assert_eq!(
            Session::new(&[0xeb, 1, 0xff, 0xf4]).unwrap().advance(2),
            Ok(Some(&b""[..]))
        );
    }

    #[test]
    fn bounded_fetch_and_output() {
        for text in ["", "0", "0z", "abcd"] {
            assert_eq!(decode(text.as_bytes(), &mut [0; 1]), Err(HEX));
        }
        for code in [&[0xba, 1][..], &[0xb0], &[0xeb, 0xfd], &[0xeb, 0], &[0x90]] {
            assert_eq!(Session::new(code).unwrap().advance(256), Err(Fault::Fetch));
        }
        assert!(Session::new(&[0; 121]).is_err());
        assert!(Session::new(&[0xff]).unwrap().advance(1).is_err());
        assert!(Session::new(&[0xba, 0xf8, 3, 0xb0, 27, 0xee, 0xf4])
            .unwrap()
            .advance(4)
            .is_err());
        let mut outputs = Session::new(&[0xba, 0xf8, 3, 0xb0, 65, 0xee, 0xeb, 0xfd]).unwrap();
        assert_eq!(outputs.advance(130), Ok(None));
        assert_eq!(outputs.advance(1), Err(Fault::OutputFull));
    }

    #[test]
    fn polling_preserves_flags_input_and_budget() {
        let mut bytes = [0; 14];
        let code = decode(b"bafd03eca80174fbbaf803eceef4", &mut bytes).unwrap();
        let mut s = Session::new(code).unwrap();
        assert_eq!(s.advance(4), Ok(None));
        assert_eq!(s.cpu.al, 0x60);
        assert!(!s.waiting());
        s.enqueue(b"AB").unwrap();
        assert_eq!(s.advance(2), Ok(None));
        assert_eq!(s.cpu.al, 0x61);
        assert_eq!(s.queued(), 2);
        assert_eq!(s.advance(5), Ok(Some(&b"A"[..])));
        assert_eq!(s.queued(), 1);
        assert_eq!(s.remaining(), 245);
        let mut empty = Session::new(code).unwrap();
        assert_eq!(empty.advance(256), Err(Fault::Limit));
    }

    #[test]
    fn divisor_latch_survives_slices_without_touching_data() {
        let code = [
            0xba, 0xfb, 3, 0xb0, 0x83, 0xee, // Enable divisor access.
            0xba, 0xf8, 3, 0xb0, 0x41, 0xee, 0xec,
            0xba, 0xf9, 3, 0xb0, 0xff, 0xee, 0xec,
            0xba, 0xfb, 3, 0xb0, 3, 0xee,
            0xba, 0xf8, 3, 0xec, 0xee, 0xf4,
        ];
        let mut s = Session::new(&code).unwrap();
        s.enqueue(b"Q").unwrap();
        assert_eq!(s.advance(6), Ok(None));
        s.cpu.al = 0;
        assert_eq!(s.advance(1), Ok(None));
        assert_eq!(s.cpu.al, 0x41);
        assert_eq!(s.advance(3), Ok(None));
        s.cpu.al = 0;
        assert_eq!(s.advance(1), Ok(None));
        assert_eq!(s.cpu.al, 0xff);
        assert_eq!((s.queued(), s.used), (1, 0));
        assert_eq!(s.advance(7), Ok(Some(&b"Q"[..])));
    }

    #[test]
    fn uart_state_is_private_and_fifo_reset_preserves_transmitted_bytes() {
        let mut s = Session::new(&[
            0xba, 0xf8, 3, 0xb0, b'X', 0xee,
            0xba, 0xfa, 3, 0xb0, 5, 0xee, 0xec,
            0xb0, 7, 0xee, 0xec,
            0xba, 0xfc, 3, 0xb0, 3, 0xee,
            0xba, 0xff, 3, 0xb0, b'Y', 0xee, 0xec,
            0xba, 0xf8, 3, 0xee, 0xf4,
        ]).unwrap();
        s.enqueue(b"Q").unwrap();
        assert_eq!(s.advance(7), Ok(None));
        assert_eq!((s.cpu.al, s.queued()), (0xc1, 1));
        assert_eq!(s.advance(3), Ok(None));
        assert_eq!((s.cpu.al, s.queued()), (0xc1, 0));
        assert_eq!(s.advance(6), Ok(None));
        let mut other = Session::new(&[0xba, 0xff, 3, 0xec, 0xf4]).unwrap();
        assert_eq!(other.advance(2), Ok(None));
        assert_eq!((other.cpu.al, other.uart.modem, other.uart.fifo_enabled), (0, 0, false));
        assert_eq!(s.uart.modem, 3);
        s.cpu.al = 0;
        assert_eq!(s.advance(4), Ok(Some(&b"XY"[..])));
    }

    #[test]
    fn loopback_checks_binary_data_and_keeps_keyboard_input_private() {
        let program = [
            0xba, 0xfc, 3, 0xb0, 0x1e, 0xee,
            0xba, 0xf8, 3, 0xb0, 0xae, 0xee, 0xb0, 0, 0xec,
            0x3c, 0xae, 0x74, 1, 0xff,
            0xba, 0xfc, 3, 0xb0, 3, 0xee,
            0xba, 0xf8, 3, 0xec, 0xee, 0xf4,
        ];
        let mut s = Session::new(&program).unwrap();
        s.enqueue(b"Q").unwrap();
        assert_eq!(s.advance(6), Ok(None));
        assert_eq!((s.used, s.queued()), (0, 1));
        assert_eq!(s.advance(3), Ok(None));
        assert_eq!(s.cpu.al, 0xae);
        assert!(s.cpu.zero);
        assert_eq!(s.advance(8), Ok(Some(&b"Q"[..])));
        let mut mismatch = program;
        mismatch[16] = 0;
        assert_eq!(Session::new(&mismatch).unwrap().advance(256), Err(Fault::Opcode));
        assert_eq!(Session::new(&[0x3c]).unwrap().advance(1), Err(Fault::Fetch));
    }

    #[test]
    fn loopback_overrun_is_sticky_until_status_read() {
        let mut s = Session::new(&[
            0xba, 0xfc, 3, 0xb0, 16, 0xee,
            0xba, 0xf8, 3, 0xb0, 0xfe, 0xee, 0xb0, 1, 0xee,
            0xba, 0xfd, 3, 0xec, 0xec, 0xba, 0xf8, 3, 0xec, 0xec, 0xf4,
        ]).unwrap();
        s.enqueue(b"A").unwrap();
        assert_eq!(s.advance(10), Ok(None));
        assert_eq!(s.cpu.al, 0x63);
        assert_eq!(s.advance(1), Ok(None));
        assert_eq!(s.cpu.al, 0x61);
        assert_eq!(s.advance(2), Ok(None));
        assert_eq!(s.cpu.al, 0xfe);
        assert_eq!(s.advance(2), Ok(Some(&b""[..])));
        assert_eq!((s.cpu.al, s.queued()), (0, 1));
    }

    #[test]
    fn loopback_fifo_wrap_reset_and_session_isolation() {
        let mut s = Session::new(&[
            0xba, 0xfc, 3, 0xb0, 16, 0xee, 0xba, 0xfa, 3, 0xb0, 1, 0xee,
            0xb0, 3, 0xee, 0xba, 0xfc, 3, 0xb0, 0, 0xee, 0xf4,
        ]).unwrap();
        s.enqueue(b"B").unwrap();
        assert_eq!(s.advance(6), Ok(None));
        for i in 0..16 { s.uart.transmit_local(i); }
        assert_eq!(s.uart.echo.pop(), Some(0));
        s.uart.transmit_local(16);
        s.uart.transmit_local(17);
        assert!(s.uart.overrun);
        for i in 1..=16 { assert_eq!(s.uart.echo.pop(), Some(i)); }
        s.uart.transmit_local(18);
        let other = Session::new(&[0xf4]).unwrap();
        assert_eq!(other.uart.echo.len, 0);
        assert_eq!(s.advance(2), Ok(None));
        assert_eq!((s.uart.echo.len, s.uart.overrun, s.queued()), (0, false, 1));
        s.uart.transmit_local(19);
        assert_eq!(s.advance(4), Ok(Some(&b""[..])));
        assert_eq!(s.uart.echo.len, 0);
    }

    #[test]
    fn unsupported_uart_modes_still_fault() {
        for (port, value) in [(0xf9, 1), (0xfa, 8), (0xfb, 4), (0xfc, 32), (0xfe, 0)] {
            let mut s = Session::new(&[0xba, port, 3, 0xb0, value, 0xee, 0xf4]).unwrap();
            assert_eq!(s.advance(4), Err(Fault::Port));
        }
    }

    #[test]
    fn line_status_tracks_capacity_and_denies_writes() {
        let mut s = Session::new(&[0xba, 0xfd, 3, 0xec, 0xee]).unwrap();
        s.used = s.output.len();
        assert_eq!(s.advance(2), Ok(None));
        assert_eq!(s.cpu.al, 0);
        assert_eq!(s.advance(1), Err(Fault::Port));
    }

    #[test]
    fn conditional_jumps_fetch_displacements_and_check_targets() {
        for code in [&[0xa8][..], &[0x74], &[0x75, 0xfd], &[0x75, 127]] {
            assert_eq!(Session::new(code).unwrap().advance(3), Err(Fault::Fetch));
        }
        // TEST preserves AL. JNZ skips the invalid opcode.
        let mut s = Session::new(&[0xb0, 1, 0xa8, 1, 0x75, 1, 0xff, 0xf4]).unwrap();
        assert_eq!(s.advance(4), Ok(Some(&b""[..])));
        assert_eq!(s.cpu.al, 1);
    }

    #[test]
    fn reads_wait_without_spending_budget() {
        let mut s = Session::new(&[0xba, 0xf8, 3, 0xec, 0xee, 0xec, 0xee, 0xf4]).unwrap();
        assert_eq!(s.advance(256), Ok(None));
        assert!(s.waiting());
        assert_eq!(s.advance(256), Ok(None));
        assert_eq!(s.remaining(), 255);
        s.enqueue(b"A").unwrap();
        assert!(!s.waiting());
        assert_eq!(s.advance(256), Ok(None));
        assert_eq!(s.remaining(), 253);
        assert_eq!(s.queued(), 0);
        s.enqueue(b"B").unwrap();
        assert_eq!(s.advance(3), Ok(Some(&b"AB"[..])));
        assert!(Session::new(&[0xec]).unwrap().advance(1).is_err());
    }

    #[test]
    fn queue_wrap_and_atomic_rejection() {
        let mut s = Session::new(&[0xf4]).unwrap();
        s.enqueue(&[b'A'; 63]).unwrap();
        assert_eq!(s.enqueue(b"BC"), Err(INPUT_FULL));
        assert!(s.enqueue(b"\n").is_err());
        assert!(s.enqueue(b"").is_err());
        assert_eq!(s.queued(), 63);
        assert_eq!(s.input.pop(), Some(b'A'));
        s.enqueue(b"BC").unwrap();
        assert_eq!(s.queued(), 64);
        for _ in 0..62 {
            assert_eq!(s.input.pop(), Some(b'A'));
        }
        assert_eq!(s.input.pop(), Some(b'B'));
        assert_eq!(s.input.pop(), Some(b'C'));
        assert_eq!(s.input.pop(), None);
    }

    #[test]
    fn resumes_do_not_refresh_budget() {
        let mut session = Session::new(&[0xeb, 0xfe]).unwrap();
        assert_eq!(session.advance(255), Ok(None));
        assert_eq!(session.advance(1), Err(Fault::Limit));
        let mut last = Session::new(&[0xf4]).unwrap();
        last.remaining = 1;
        assert_eq!(last.advance(1), Ok(Some(&b""[..])));
    }
}

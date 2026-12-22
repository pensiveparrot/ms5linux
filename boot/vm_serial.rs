//! Bounded software diagnostic. No native execution or hardware port access.
type Error = &'static [u8];
const HEX: Error = b"error: expected pairs of hexadecimal digits\r\n";
const FETCH: Error = b"error: instruction outside VM code range\r\n";
const FULL: Error = b"error: virtual COM1 output full\r\n";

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
}

enum Exit {
    Continue,
    In(u16),
    Out(u16, u8),
    Halt,
}

impl Cpu {
    fn fetch(&mut self, code: &[u8]) -> Result<u8, Error> {
        let byte = *code.get(self.ip).ok_or(FETCH)?;
        self.ip = self.ip.checked_add(1).ok_or(FETCH)?;
        Ok(byte)
    }

    fn step(&mut self, code: &[u8]) -> Result<Exit, Error> {
        match self.fetch(code)? {
            0x90 => {}
            0xba => self.dx = u16::from_le_bytes([self.fetch(code)?, self.fetch(code)?]),
            0xb0 => self.al = self.fetch(code)?,
            0xec => return Ok(Exit::In(self.dx)),
            0xee => return Ok(Exit::Out(self.dx, self.al)),
            0xeb => {
                let delta = self.fetch(code)? as i8;
                self.ip = self.ip.checked_add_signed(delta as isize).ok_or(FETCH)?;
            }
            0xf4 => return Ok(Exit::Halt),
            _ => return Err(b"error: unsupported VM instruction\r\n"),
        }
        Ok(Exit::Continue)
    }
}

const LIMIT: Error = b"error: VM instruction limit\r\n";

const INPUT_FULL: Error = b"error: virtual COM1 input full\r\n";

struct Input {
    bytes: [u8; 64],
    head: usize,
    len: usize,
}

impl Input {
    fn push(&mut self, text: &[u8]) -> Result<(), Error> {
        if text.is_empty() || !text.iter().all(|b| (0x20..=0x7e).contains(b)) {
            return Err(b"error: expected printable ASCII input\r\n");
        }
        if text.len() > self.bytes.len().saturating_sub(self.len) {
            return Err(INPUT_FULL);
        }
        // Validate the complete request before appending any bytes.
        for &byte in text {
            let tail = self.head.wrapping_add(self.len) % self.bytes.len();
            self.bytes[tail] = byte;
            self.len = self.len.saturating_add(1);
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

pub struct Session {
    cpu: Cpu,
    code: [u8; 120],
    len: usize,
    input: Input,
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
            cpu: Cpu::default(),
            code: snapshot,
            len: code.len(),
            input: Input {
                bytes: [0; 64],
                head: 0,
                len: 0,
            },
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
    pub fn advance(&mut self, steps: u32) -> Result<Option<&[u8]>, Error> {
        let code = self.code.get(..self.len).ok_or(FETCH)?;
        for _ in 0..steps {
            let next_budget = self.remaining.checked_sub(1).ok_or(LIMIT)?;
            let ip = self.cpu.ip;
            match self.cpu.step(code)? {
                Exit::In(0x3f8) => {
                    let Some(byte) = self.input.pop() else {
                        // Retry the same IN on resume. It has not retired yet.
                        self.cpu.ip = ip;
                        self.waiting = true;
                        return Ok(None);
                    };
                    self.cpu.al = byte;
                }
                Exit::In(_) => return Err(b"error: unsupported virtual port\r\n"),
                Exit::Continue => {}
                Exit::Halt => {
                    self.remaining = next_budget;
                    return self.output.get(..self.used).map(Some).ok_or(FULL);
                }
                Exit::Out(0x3f8, byte @ 0x20..=0x7e) => {
                    *self.output.get_mut(self.used).ok_or(FULL)? = byte;
                    self.used = self.used.checked_add(1).ok_or(FULL)?;
                }
                Exit::Out(0x3f8, _) => return Err(b"error: nonprintable virtual COM1 byte\r\n"),
                Exit::Out(_, _) => return Err(b"error: unsupported virtual port\r\n"),
            }
            self.remaining = next_budget;
        }
        if self.remaining == 0 {
            return Err(LIMIT);
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
            assert_eq!(Session::new(code).unwrap().advance(256), Err(FETCH));
        }
        assert!(Session::new(&[0; 121]).is_err());
        assert!(Session::new(&[0xff]).unwrap().advance(1).is_err());
        assert!(Session::new(&[0xba, 0xf8, 3, 0xb0, 27, 0xee, 0xf4])
            .unwrap()
            .advance(4)
            .is_err());
        let mut outputs = Session::new(&[0xba, 0xf8, 3, 0xb0, 65, 0xee, 0xeb, 0xfd]).unwrap();
        assert_eq!(outputs.advance(130), Ok(None));
        assert_eq!(outputs.advance(1), Err(FULL));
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
        assert_eq!(session.advance(1), Err(LIMIT));
        let mut last = Session::new(&[0xf4]).unwrap();
        last.remaining = 1;
        assert_eq!(last.advance(1), Ok(Some(&b""[..])));
    }
}

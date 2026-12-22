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
    Out(u16, u8),
    Halt,
}

impl Cpu {
    fn fetch(&mut self, code: &[u8]) -> Result<u8, Error> {
        let byte = *code.get(self.ip).ok_or(FETCH)?;
        self.ip = self.ip.checked_add(1).ok_or(FETCH)?;
        Ok(byte)
    }

    fn run(&mut self, code: &[u8], budget: &mut u32) -> Result<Exit, Error> {
        loop {
            *budget = budget
                .checked_sub(1)
                .ok_or(&b"error: VM instruction limit\r\n"[..])?;
            match self.fetch(code)? {
                0x90 => {}
                0xba => self.dx = u16::from_le_bytes([self.fetch(code)?, self.fetch(code)?]),
                0xb0 => self.al = self.fetch(code)?,
                0xee => return Ok(Exit::Out(self.dx, self.al)),
                0xeb => {
                    let delta = self.fetch(code)? as i8;
                    self.ip = self.ip.checked_add_signed(delta as isize).ok_or(FETCH)?;
                }
                0xf4 => return Ok(Exit::Halt),
                _ => return Err(b"error: unsupported VM instruction\r\n"),
            }
        }
    }
}

// Resume after each virtual port exit with the same instruction budget.
// Only publish printable output on a clean HLT.
pub fn capture<'a>(code: &[u8], output: &'a mut [u8]) -> Result<&'a [u8], Error> {
    let mut cpu = Cpu::default();
    let mut budget = 256;
    let mut used = 0usize;
    loop {
        match cpu.run(code, &mut budget)? {
            Exit::Halt => return output.get(..used).ok_or(FULL),
            Exit::Out(0x3f8, byte @ 0x20..=0x7e) => {
                *output.get_mut(used).ok_or(FULL)? = byte;
                used = used.checked_add(1).ok_or(FULL)?;
            }
            Exit::Out(0x3f8, _) => return Err(b"error: nonprintable virtual COM1 byte\r\n"),
            Exit::Out(_, _) => return Err(b"error: unsupported virtual port\r\n"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serial_and_fresh_registers() {
        let mut bytes = [0; 120];
        let code = decode(b"BAf803b04fee90b04beef4", &mut bytes).unwrap();
        let mut out = [0; 2];
        assert_eq!(capture(code, &mut out), Ok(&b"OK"[..]));
        assert!(capture(&[0xee], &mut out).is_err());
        assert_eq!(capture(code, &mut [0; 1]), Err(FULL));
        assert_eq!(capture(&[0xeb, 1, 0xff, 0xf4], &mut out), Ok(&b""[..]));
    }

    #[test]
    fn bounded_fetch_and_output() {
        for text in ["", "0", "0z", "abcd"] {
            assert_eq!(decode(text.as_bytes(), &mut [0; 1]), Err(HEX));
        }
        for code in [&[0xba, 1][..], &[0xb0], &[0xeb, 0xfd], &[0xeb, 0], &[0x90]] {
            assert_eq!(capture(code, &mut []), Err(FETCH));
        }
        assert!(capture(&[0xff], &mut []).is_err());
        assert!(capture(&[0xba, 0xf8, 3, 0xb0, 27, 0xee, 0xf4], &mut [0]).is_err());
        assert_eq!(
            capture(&[0xeb, 0xfe], &mut []),
            Err(&b"error: VM instruction limit\r\n"[..])
        );
        let mut code = [0x90; 257];
        code[256] = 0xf4;
        assert!(capture(&code, &mut []).is_err());
        code[255] = 0xf4;
        assert!(capture(&code, &mut []).is_ok());
    }
}

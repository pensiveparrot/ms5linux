//! MS5P draft v1 framing. Payloads are opaque and untrusted.
//! This layer performs no authentication, routing or delivery.
#![no_std]

use core::time::Duration;

pub const HEADER: usize = 38;
pub const MAX_PAYLOAD: usize = 1024;
pub const MAX_FRAGMENTS: u16 = 256;
pub const MAX_SERIAL: usize = 4 + HEADER + MAX_PAYLOAD;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Limit,
    Length,
    Magic,
    Version,
    Kind,
    Flags,
    Fragment,
    Hops,
    Lifetime,
    Expired,
    Buffer,
    Mismatch,
    Conflict,
    Incomplete,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Frame<'a> {
    pub kind: u8,
    pub id: [u8; 16],
    pub hops: u8,
    pub priority: u8,
    pub index: u16,
    pub count: u16,
    pub lifetime: u32,
    pub payload: &'a [u8],
}

fn check_size(size: usize, limit: usize) -> Result<(), Error> {
    if !(1..=MAX_PAYLOAD).contains(&limit) || size > limit {
        return Err(Error::Limit);
    }
    Ok(())
}

/// Plan a new local DATA object. Never split an existing relay frame.
pub fn fragment_count(bytes: usize, limit: usize) -> Result<u16, Error> {
    check_size(0, limit)?;
    let count = bytes.div_ceil(limit).max(1);
    if count > MAX_FRAGMENTS as usize {
        return Err(Error::Fragment);
    }
    Ok(count as u16)
}

/// Borrow the source bytes and validate all shared fields before yielding a frame.
pub fn data_frames(
    payload: &[u8], id: [u8; 16], hops: u8, priority: u8, lifetime: u32, limit: usize,
) -> Result<impl Iterator<Item = Frame<'_>>, Error> {
    let count = fragment_count(payload.len(), limit)?;
    let base = Frame { kind: 4, id, hops, priority, index: 0, count, lifetime, payload: &[] };
    base.validate(limit)?;
    if hops == 0 {
        return Err(Error::Hops);
    }
    let mut chunks = payload.chunks(limit);
    Ok((0..count).map(move |index| Frame {
        index,
        payload: chunks.next().unwrap_or_default(),
        ..base
    }))
}

impl<'a> Frame<'a> {
    fn validate(&self, limit: usize) -> Result<(), Error> {
        check_size(self.payload.len(), limit)?;
        if !(1..=8).contains(&self.kind) {
            return Err(Error::Kind);
        }
        if self.index >= self.count || self.count > MAX_FRAGMENTS {
            return Err(Error::Fragment);
        }
        if self.hops > 8 {
            return Err(Error::Hops);
        }
        match self.lifetime {
            0 => Err(Error::Expired),
            1..=86400 => Ok(()),
            _ => Err(Error::Lifetime),
        }
    }

    /// Parse exactly one datagram without copying its payload.
    pub fn decode(data: &'a [u8], limit: usize) -> Result<Self, Error> {
        let (header, payload) = data.split_at_checked(HEADER).ok_or(Error::Length)?;
        let frame = Self::header(header, payload.len(), limit)?;
        Ok(Self { payload, ..frame })
    }

    fn header(data: &[u8], size: usize, limit: usize) -> Result<Self, Error> {
        check_size(size, limit)?;
        let h: &[u8; HEADER] = data.try_into().map_err(|_| Error::Length)?;
        if &h[..4] != b"MS5P" {
            return Err(Error::Magic);
        }
        if h[4] != 1 {
            return Err(Error::Version);
        }
        if h[6..8] != [0, 0] {
            return Err(Error::Flags);
        }
        if h[8..12] != (size as u32).to_be_bytes() {
            return Err(Error::Length);
        }
        let mut id = [0; 16];
        id.copy_from_slice(&h[12..28]);
        let frame = Self {
            kind: h[5],
            id,
            hops: h[28],
            priority: h[29],
            index: u16::from_be_bytes([h[30], h[31]]),
            count: u16::from_be_bytes([h[32], h[33]]),
            lifetime: u32::from_be_bytes([h[34], h[35], h[36], h[37]]),
            payload: &[],
        };
        frame.validate(limit)?;
        Ok(frame)
    }

    /// Retain incomplete input on Ok(None). On success consume only the first record.
    pub fn serial(data: &'a [u8], limit: usize) -> Result<Option<(Self, &'a [u8])>, Error> {
        check_size(0, limit)?;
        let Some(prefix) = data.first_chunk::<4>() else {
            return Ok(None);
        };
        let length = u32::from_be_bytes(*prefix);
        if length < HEADER as u32 || length > (HEADER + limit) as u32 {
            return Err(Error::Length);
        }
        let Some((header, rest)) = data[4..].split_at_checked(HEADER) else {
            return Ok(None);
        };
        let size = length as usize - HEADER;
        let frame = Self::header(header, size, limit)?;
        Ok(rest
            .split_at_checked(size)
            .map(|(payload, tail)| (Self { payload, ..frame }, tail)))
    }

    /// Validate before changing the caller's buffer, including the optional prefix.
    pub fn encode(&self, out: &mut [u8], limit: usize, serial: bool) -> Result<usize, Error> {
        self.validate(limit)?;
        let length = HEADER + self.payload.len();
        let start = if serial { 4 } else { 0 };
        let dst = out.get_mut(..start + length).ok_or(Error::Buffer)?;
        if serial {
            dst[..4].copy_from_slice(&(length as u32).to_be_bytes());
        }
        let data = &mut dst[start..];
        data[..4].copy_from_slice(b"MS5P");
        data[4..8].copy_from_slice(&[1, self.kind, 0, 0]);
        data[8..12].copy_from_slice(&(self.payload.len() as u32).to_be_bytes());
        data[12..28].copy_from_slice(&self.id);
        data[28] = self.hops;
        data[29] = self.priority;
        data[30..32].copy_from_slice(&self.index.to_be_bytes());
        data[32..34].copy_from_slice(&self.count.to_be_bytes());
        data[34..38].copy_from_slice(&self.lifetime.to_be_bytes());
        data[HEADER..].copy_from_slice(self.payload);
        Ok(dst.len())
    }

    /// Compute a candidate for an authorized relay. Round custody time up to seconds.
    pub fn forwarded(&self, elapsed: Duration, outgoing_limit: usize) -> Result<Self, Error> {
        self.validate(outgoing_limit)?;
        let hops = self.hops.checked_sub(1).ok_or(Error::Hops)?;
        let remaining = Duration::from_secs(self.lifetime.into())
            .saturating_sub(elapsed)
            .as_secs() as u32;
        if remaining == 0 {
            return Err(Error::Expired);
        }
        Ok(Self {
            hops,
            lifetime: remaining,
            ..*self
        })
    }
}

/// One in-memory DATA assembly. The caller supplies the verified sender key,
/// monotonic time and storage for the borrowed fragments. No delivery semantics.
pub struct Assembly<'a, S> {
    sender: S,
    id: [u8; 16],
    count: u16,
    missing: u16,
    bytes: usize,
    expires: Duration,
    parts: [Option<&'a [u8]>; MAX_FRAGMENTS as usize],
}

impl<'a, S: Eq> Assembly<'a, S> {
    pub fn new(sender: S, first: Frame<'a>, now: Duration) -> Result<Self, Error> {
        first.validate(MAX_PAYLOAD)?;
        if first.kind != 4 {
            return Err(Error::Kind);
        }
        let mut parts = [None; MAX_FRAGMENTS as usize];
        parts[first.index as usize] = Some(first.payload);
        Ok(Self {
            sender,
            id: first.id,
            count: first.count,
            missing: first.count - 1,
            bytes: first.payload.len(),
            expires: now.saturating_add(Duration::from_secs(first.lifetime.into())),
            parts,
        })
    }

    /// Return false for an identical retry. Never replace a stored fragment.
    pub fn insert(&mut self, sender: &S, frame: Frame<'a>, now: Duration) -> Result<bool, Error> {
        if now >= self.expires {
            return Err(Error::Expired);
        }
        frame.validate(MAX_PAYLOAD)?;
        if sender != &self.sender
            || frame.kind != 4
            || frame.id != self.id
            || frame.count != self.count
        {
            return Err(Error::Mismatch);
        }
        let slot = &mut self.parts[frame.index as usize];
        if let Some(previous) = slot {
            return if *previous == frame.payload {
                Ok(false)
            } else {
                Err(Error::Conflict)
            };
        }
        self.expires = self
            .expires
            .min(now.saturating_add(Duration::from_secs(frame.lifetime.into())));
        self.bytes += frame.payload.len();
        self.missing -= 1;
        *slot = Some(frame.payload);
        Ok(true)
    }

    pub fn missing(&self) -> u16 {
        self.missing
    }

    /// Write the complete opaque object in index order. Authenticate before use.
    pub fn assemble(&self, now: Duration, out: &mut [u8]) -> Result<usize, Error> {
        if now >= self.expires {
            return Err(Error::Expired);
        }
        if self.missing != 0 {
            return Err(Error::Incomplete);
        }
        if out.len() < self.bytes {
            return Err(Error::Buffer);
        }
        let mut offset = 0;
        for part in self.parts[..self.count as usize].iter().flatten() {
            out[offset..offset + part.len()].copy_from_slice(part);
            offset += part.len();
        }
        Ok(offset)
    }
}

#[cfg(test)]
mod tests;

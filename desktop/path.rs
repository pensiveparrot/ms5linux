//! Absolute paths in the shared file tree. The kernel, the desktop and the
//! host checks compile this file.
use crate::text;

/// "/home/" and the longest path inside the home volume, with a little spare.
pub const LONGEST: usize = 524;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Path {
    used: u32,
    bytes: [u8; LONGEST],
}

impl PartialEq for Path {
    fn eq(&self, other: &Self) -> bool {
        self.as_bytes() == other.as_bytes()
    }
}

impl Path {
    /// The top of the tree. Its text is a single slash.
    pub const TOP: Self = Self { used: 0, bytes: [0; LONGEST] };

    /// Join a typed path to a folder and drop empty, "." and ".." parts.
    /// A leading "~" means the home folder.
    pub fn resolve(base: &Path, text: &[u8]) -> Option<Self> {
        let mut path = *base;
        let mut rest = text;
        if text.starts_with(b"/") {
            path = Self::TOP;
        } else if matches!(text, b"~" | [b'~', b'/', ..]) {
            path = Self::TOP;
            path.push(b"home").then_some(())?;
            rest = text.get(1..)?;
        }
        for part in rest.split(|&b| b == b'/') {
            match part {
                b"" | b"." => {}
                b".." => path.pop(),
                _ => path.push(part).then_some(())?,
            }
        }
        Some(path)
    }

    /// An absolute path that is already in its shortest form.
    pub fn from(text: &[u8]) -> Self {
        Self::resolve(&Self::TOP, text).unwrap_or(Self::TOP)
    }

    pub fn as_bytes(&self) -> &[u8] {
        self.bytes.get(..self.used as usize).filter(|b| !b.is_empty()).unwrap_or(b"/")
    }

    pub fn is_top(&self) -> bool {
        self.used == 0
    }

    /// Append one name. Leaves the path alone if it would be too long.
    pub fn push(&mut self, name: &[u8]) -> bool {
        let start = self.used as usize;
        let mut room = self.bytes.get_mut(start..).unwrap_or_default().iter_mut();
        if room.len() <= name.len() || name.is_empty() {
            return false;
        }
        for (out, byte) in room.by_ref().zip(b"/".iter().chain(name)) {
            *out = *byte;
        }
        self.used = start.wrapping_add(name.len()).wrapping_add(1) as u32;
        true
    }

    pub fn join(&self, name: &[u8]) -> Option<Self> {
        let mut path = *self;
        path.push(name).then_some(path)
    }

    /// Go to the containing folder. The top contains itself.
    pub fn pop(&mut self) {
        let text = self.bytes.get(..self.used as usize).unwrap_or_default();
        self.used = text.iter().rposition(|&b| b == b'/').unwrap_or(0) as u32;
    }

    pub fn parent(&self) -> Self {
        let mut path = *self;
        path.pop();
        path
    }

    /// Last part of the path. Empty at the top.
    pub fn name(&self) -> &[u8] {
        let text = self.bytes.get(..self.used as usize).unwrap_or_default();
        text.rsplit(|&b| b == b'/').next().unwrap_or_default()
    }

    /// What follows a folder's path, or None outside it.
    pub fn below(&self, folder: &[u8]) -> Option<&[u8]> {
        match self.as_bytes().strip_prefix(folder)? {
            b"" => Some(b""),
            rest => rest.strip_prefix(b"/"),
        }
    }

    pub fn in_home(&self) -> bool {
        self.below(b"/home").is_some()
    }
}

/// Names under /home: up to 255 bytes of printable text without a slash.
pub fn name_ok(name: &[u8]) -> bool {
    (1..=255).contains(&name.len())
        && !matches!(name, b"." | b"..")
        && !matches!((name.first(), name.last()), (Some(b' '), _) | (_, Some(b' ')))
        && !name.iter().any(|&b| b == b'/')
        && text::valid(name)
        && !name.windows(3).any(|w| matches!(w, [0xe2, 0x80, 0xa8 | 0xa9]))
}

/// Names of settings files are short and plain.
#[allow(dead_code)] // the kernel checks them in boot/fs.rs
pub fn setting_ok(name: &[u8]) -> bool {
    (1..=16).contains(&name.len())
        && !matches!(name, b"." | b".." | b"home" | b".previous")
        && name.iter().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'_'))
}

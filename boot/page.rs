//! One zeroed page of kernel memory. Dropping it clears and returns the frame.
use crate::frames::Frame;
pub use crate::frames::Run;
use core::ops::{Deref, DerefMut};

pub struct Page(Frame);

impl Page {
    pub fn new() -> Option<Self> {
        // Storage code runs with interrupts masked on the boot CPU.
        unsafe { Frame::take() }.map(Self)
    }
}

impl Deref for Page {
    type Target = [u8; 4096];
    fn deref(&self) -> &Self::Target {
        // The frame is identity mapped and has no other owner.
        unsafe { &*(self.0.address() as *const [u8; 4096]) }
    }
}

impl DerefMut for Page {
    fn deref_mut(&mut self) -> &mut Self::Target {
        unsafe { &mut *(self.0.address() as *mut [u8; 4096]) }
    }
}

//! Test-only memory diagnostics for libghostty-vt 1.0.2 (terminal.h).
use super::{SUCCESS, Terminal, ghostty_terminal_get};
use std::{mem::size_of, ptr};

// GhosttyTerminalMemoryUsage lists these six u64s per screen, in this order.
#[repr(C)]
#[derive(Debug, Default)]
pub(crate) struct ScreenMemory {
    pub(crate) pages: u64,
    pub(crate) virtual_bytes: u64,
    pub(crate) resident_bytes: u64,
    pub(crate) compressed_pages: u64,
    pub(crate) compressed_bytes: u64,
    pub(crate) image_bytes: u64,
}

#[repr(C)]
#[derive(Debug, Default)]
pub(crate) struct MemoryUsage {
    size: usize,
    pub(crate) compression_supported: bool,
    pub(crate) primary: ScreenMemory,
    pub(crate) alternate: ScreenMemory,
}

impl Terminal {
    pub(crate) fn memory_usage(&self) -> MemoryUsage {
        let mut usage = MemoryUsage {
            size: size_of::<MemoryUsage>(),
            ..MemoryUsage::default()
        };
        // SAFETY: live terminal with serialized access; DATA_MEMORY_USAGE (42)
        // writes to the initialized, sized GhosttyTerminalMemoryUsage struct.
        let status = unsafe {
            ghostty_terminal_get(self.handle.as_ptr(), 42, ptr::from_mut(&mut usage).cast())
        };
        assert_eq!(status, SUCCESS);
        usage
    }
}

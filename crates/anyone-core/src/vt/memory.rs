//! Test-only memory diagnostics for libghostty-vt 1.0.2 (terminal.h).
use super::{Handle, SUCCESS, Terminal, c_int, ghostty_terminal_get};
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

unsafe extern "C" {
    fn ghostty_terminal_compression_activity(terminal: Handle, out_activity: *mut u64) -> c_int;
    fn ghostty_terminal_compress(terminal: Handle, mode: c_int, out_result: *mut c_int) -> c_int;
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

    pub(crate) fn compression_activity(&self) -> u64 {
        let mut activity = 0;
        // SAFETY: live terminal with serialized access; activity is writable
        // uint64_t storage, borrowed only for the call (terminal.h).
        let status =
            unsafe { ghostty_terminal_compression_activity(self.handle.as_ptr(), &mut activity) };
        assert_eq!(status, SUCCESS);
        activity
    }

    // Only call after checking compression_supported. True means COMPLETE.
    pub(crate) fn compress_step_complete(&mut self) -> bool {
        let mut result = 0;
        // SAFETY: this borrow serializes compression, writes and renders;
        // INCREMENTAL (0) and the writable C enum match terminal.h.
        let status = unsafe { ghostty_terminal_compress(self.handle.as_ptr(), 0, &mut result) };
        assert_eq!(status, SUCCESS);
        match result {
            1 => false, // PENDING
            2 => true,  // COMPLETE
            _ => panic!("unexpected incremental compression result: {result}"),
        }
    }
}

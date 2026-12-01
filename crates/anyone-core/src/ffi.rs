//! C entry points used by the macOS shell. Environment values never cross the ABI.

mod detect;
mod input;
mod render;
mod runtime;
mod session;

use crate::io;
use std::panic::{UnwindSafe, catch_unwind};
use std::{mem, slice};

pub use detect::*;
pub use input::*;
pub use render::*;
pub use runtime::*;
pub use session::*;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct AnyoneText {
    pub ptr: *const u8,
    pub len: usize,
}

impl AnyoneText {
    fn borrowed(text: &str) -> Self {
        Self {
            ptr: text.as_ptr(),
            len: text.len(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum AnyoneStatus {
    AnyoneOk = 0,
    AnyoneInvalidArgument = 1,
    AnyoneUnknownSession = 2,
    AnyoneQueueFull = 3,
    AnyoneNotRunning = 4,
    AnyoneStopped = 5,
    AnyoneWouldBlock = 6,
    AnyoneSystemError = 7,
    AnyoneUnsafe = 8,
    AnyoneSelectionTooLarge = 9,
    AnyoneDaemonIncompatible = 10,
}

impl From<io::Error> for AnyoneStatus {
    fn from(error: io::Error) -> Self {
        use io::Error::*;
        match error {
            Invalid => Self::AnyoneInvalidArgument,
            Unknown => Self::AnyoneUnknownSession,
            QueueFull => Self::AnyoneQueueFull,
            NotRunning => Self::AnyoneNotRunning,
            Stopped => Self::AnyoneStopped,
            WouldBlock => Self::AnyoneWouldBlock,
            System => Self::AnyoneSystemError,
            Unsafe => Self::AnyoneUnsafe,
            SelectionTooLarge => Self::AnyoneSelectionTooLarge,
            DaemonIncompatible => Self::AnyoneDaemonIncompatible,
        }
    }
}

fn boundary<T>(fallback: T, f: impl FnOnce() -> T + UnwindSafe) -> T {
    match catch_unwind(f) {
        Ok(result) => result,
        Err(payload) => {
            // A user-supplied panic payload may itself panic on drop.
            std::mem::forget(payload);
            fallback
        }
    }
}

fn result_status(result: Result<(), io::Error>) -> AnyoneStatus {
    result.map_or_else(Into::into, |_| AnyoneStatus::AnyoneOk)
}

unsafe fn runtime<'a>(rt: *const AnyoneRuntime) -> Result<&'a io::Runtime, io::Error> {
    if rt.is_null() || !rt.is_aligned() {
        return Err(io::Error::Invalid);
    }
    // SAFETY: the FFI caller keeps the runtime live for the operation.
    Ok(unsafe { &(*rt).0 })
}

unsafe fn input<'a, T>(ptr: *const T, len: usize) -> Result<&'a [T], io::Error> {
    if len == 0 {
        return Ok(&[]);
    }
    let bytes = len
        .checked_mul(mem::size_of::<T>())
        .filter(|&n| n <= isize::MAX as usize);
    if ptr.is_null() || !ptr.is_aligned() || bytes.and_then(|n| ptr.addr().checked_add(n)).is_none()
    {
        return Err(io::Error::Invalid);
    }
    // SAFETY: caller provides initialized, readable storage for this borrow.
    Ok(unsafe { slice::from_raw_parts(ptr, len) })
}

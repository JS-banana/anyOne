//! Bounded output from the synchronous libghostty-vt formatter (formatter.h).
use super::{Handle, SUCCESS, Writer};
use std::ffi::{c_int, c_void};
use std::{ptr, slice};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FormatError {
    TooLarge,
    Engine,
}

unsafe extern "C" {
    fn ghostty_formatter_terminal_new(
        allocator: *const c_void,
        out: *mut Handle,
        terminal: Handle,
    ) -> c_int;
    fn ghostty_formatter_set(formatter: Handle, option: c_int, value: *const c_void) -> c_int;
    fn ghostty_formatter_format(formatter: Handle, writer: Writer) -> c_int;
    fn ghostty_formatter_free(formatter: Handle);
}

pub(super) struct Formatter(Handle);

impl Formatter {
    /// The terminal must outlive the formatter.
    pub(super) unsafe fn new(terminal: Handle) -> Result<Self, FormatError> {
        let mut f = Self(ptr::null_mut());
        // SAFETY: caller lends a live terminal; NULL selects the default allocator.
        result(unsafe { ghostty_formatter_terminal_new(ptr::null(), &mut f.0, terminal) })?;
        Ok(f)
    }

    /// `value` must match the option's C type; selection refs must stay valid through format.
    pub(super) unsafe fn set<T>(&mut self, option: c_int, value: &T) -> Result<(), FormatError> {
        // SAFETY: caller provides the matching type; the formatter copies the value.
        result(unsafe { ghostty_formatter_set(self.0, option, ptr::from_ref(value).cast()) })
    }

    pub(super) fn format(&self, limit: usize, initial: usize) -> Result<Vec<u8>, FormatError> {
        let mut out = Output {
            bytes: Vec::new(),
            limit,
            exceeded: false,
        };
        out.bytes
            .try_reserve_exact(initial.min(limit))
            .map_err(|_| FormatError::Engine)?;
        // SAFETY: the writer lends out for this synchronous call and doesn't reenter the VT.
        let status = unsafe {
            ghostty_formatter_format(
                self.0,
                Writer {
                    write: collect,
                    userdata: ptr::from_mut(&mut out).cast(),
                },
            )
        };
        if out.exceeded {
            return Err(FormatError::TooLarge);
        }
        result(status)?;
        Ok(out.bytes)
    }
}

fn result(status: c_int) -> Result<(), FormatError> {
    (status == SUCCESS).then_some(()).ok_or(FormatError::Engine)
}

impl Drop for Formatter {
    fn drop(&mut self) {
        // SAFETY: this is the sole owning handle; NULL is accepted.
        unsafe { ghostty_formatter_free(self.0) };
    }
}

struct Output {
    bytes: Vec<u8>,
    limit: usize,
    exceeded: bool,
}

unsafe extern "C" fn collect(context: *mut c_void, bytes: *const u8, len: usize) -> bool {
    // SAFETY: Formatter::format lends a live exclusive Output while the
    // formatter runs. Ghostty supplies a readable range for nonzero len.
    let out = unsafe { &mut *context.cast::<Output>() };
    if len > out.limit - out.bytes.len() {
        out.exceeded = true;
        return false;
    }
    if len == 0 {
        return true;
    }
    let needed = out.bytes.len() + len;
    let capacity = out.bytes.capacity();
    if needed > capacity {
        let new_capacity = needed.max(capacity * 2).min(out.limit);
        if out
            .bytes
            .try_reserve_exact(new_capacity - out.bytes.len())
            .is_err()
        {
            return false;
        }
    }
    // SAFETY: the nonempty engine borrow is readable for this call and
    // independent of the collector. The Vec already has capacity for it.
    out.bytes
        .extend_from_slice(unsafe { slice::from_raw_parts(bytes, len) });
    true
}

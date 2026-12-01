//! Copy the active selection through the engine's plain-text formatter.
use super::{Handle, SUCCESS, Terminal, c_int, c_void};
use crate::vt::Writer;
use std::{ptr, slice};

const COPY_LIMIT: usize = 32 * 1024 * 1024;
const INITIAL_CAPACITY: usize = 16 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SelectionError {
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

struct Formatter(Handle);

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
    // SAFETY: selection_text_with_limit lends a live exclusive Output while
    // the formatter runs. Ghostty supplies a readable range for nonzero len.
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

impl Terminal {
    pub(crate) fn selection_text(&self) -> Result<String, SelectionError> {
        self.selection_text_with_limit(COPY_LIMIT)
    }

    fn selection_text_with_limit(&self, limit: usize) -> Result<String, SelectionError> {
        let Some(selection) = self.selection().map_err(|_| SelectionError::Engine)? else {
            return Ok(String::new());
        };
        let mut f = Formatter(ptr::null_mut());
        let mut out = Output {
            bytes: Vec::new(),
            limit,
            exceeded: false,
        };
        out.bytes
            .try_reserve_exact(INITIAL_CAPACITY.min(limit))
            .map_err(|_| SelectionError::Engine)?;
        // SAFETY: the session lock keeps the terminal and selection alive.
        // UNWRAP (2) and SELECTION (4) copy their options. The writer borrows
        // out for this synchronous call and does not call back into the VT.
        let status = unsafe {
            if ghostty_formatter_terminal_new(ptr::null(), &mut f.0, self.handle.as_ptr())
                != SUCCESS
                || ghostty_formatter_set(f.0, 2, ptr::from_ref(&true).cast()) != SUCCESS
                || ghostty_formatter_set(f.0, 4, ptr::from_ref(&selection).cast()) != SUCCESS
            {
                return Err(SelectionError::Engine);
            }
            ghostty_formatter_format(
                f.0,
                Writer {
                    write: collect,
                    userdata: ptr::from_mut(&mut out).cast(),
                },
            )
        };
        if out.exceeded {
            return Err(SelectionError::TooLarge);
        }
        if status != SUCCESS {
            return Err(SelectionError::Engine);
        }
        String::from_utf8(out.bytes).map_err(|_| SelectionError::Engine)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streaming_copy_rejects_overflow_without_returning_partial_text() {
        let mut t = Terminal::new(32, 2).unwrap();
        let text = "α中文beta\r\nlast";
        t.write(text.as_bytes());
        assert!(t.select_all());
        let expected = "α中文beta\nlast";
        assert_eq!(
            t.selection_text_with_limit(expected.len()).unwrap(),
            expected
        );
        assert_eq!(
            t.selection_text_with_limit(expected.len() - 1),
            Err(SelectionError::TooLarge)
        );
        assert_eq!(
            t.selection_text_with_limit(0),
            Err(SelectionError::TooLarge)
        );
        assert_eq!(t.selection_text().unwrap(), expected);
    }
}

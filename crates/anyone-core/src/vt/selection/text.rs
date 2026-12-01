//! Copy the active selection through the engine's plain-text formatter.
use super::{Handle, SUCCESS, Terminal, c_int, c_void};
use std::{ptr, slice, str};

unsafe extern "C" {
    fn ghostty_formatter_terminal_new(
        allocator: *const c_void,
        out: *mut Handle,
        terminal: Handle,
    ) -> c_int;
    fn ghostty_formatter_set(formatter: Handle, option: c_int, value: *const c_void) -> c_int;
    fn ghostty_formatter_format_alloc(
        formatter: Handle,
        allocator: *const c_void,
        ptr: *mut *mut u8,
        len: *mut usize,
    ) -> c_int;
    fn ghostty_formatter_free(formatter: Handle);
    fn ghostty_free(allocator: *const c_void, ptr: *mut u8, len: usize);
}

struct Formatter(Handle);

impl Drop for Formatter {
    fn drop(&mut self) {
        // SAFETY: this is the sole owning handle; NULL is accepted.
        unsafe { ghostty_formatter_free(self.0) };
    }
}

impl Terminal {
    pub(crate) fn selection_text(&self) -> Option<String> {
        let Some(selection) = self.selection().ok()? else {
            return Some(String::new());
        };
        let mut f = Formatter(ptr::null_mut());
        let (mut bytes, mut len) = (ptr::null_mut(), 0);
        // SAFETY: the caller holds the session lock, so the terminal and
        // selection refs stay valid. UNWRAP (2) and SELECTION (4) copy their
        // inputs. All out parameters are writable and every allocation uses
        // the default allocator paired with its matching free routine.
        unsafe {
            if ghostty_formatter_terminal_new(ptr::null(), &mut f.0, self.handle.as_ptr())
                != SUCCESS
                || ghostty_formatter_set(f.0, 2, ptr::from_ref(&true).cast()) != SUCCESS
                || ghostty_formatter_set(f.0, 4, ptr::from_ref(&selection).cast()) != SUCCESS
                || ghostty_formatter_format_alloc(f.0, ptr::null(), &mut bytes, &mut len) != SUCCESS
            {
                return None;
            }
            let text = if len == 0 {
                Some(String::new())
            } else {
                str::from_utf8(slice::from_raw_parts(bytes, len))
                    .ok()
                    .map(str::to_owned)
            };
            ghostty_free(ptr::null(), bytes, len);
            text
        }
    }
}

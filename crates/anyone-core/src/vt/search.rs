//! libghostty-vt 1.0.2 search.h. The match becomes a normal tracked,
//! copyable selection. No terminal output is exported or parsed by the host.
use super::{Handle, NO_VALUE, SUCCESS, Terminal, selection::Selection};
use crate::ffi::{ANYONE_FIND_NEWER, ANYONE_FIND_REFRESH};
use std::ffi::{c_int, c_void};
use std::mem::MaybeUninit;
use std::ptr::{self, NonNull};

#[repr(C)]
struct GhosttyString {
    ptr: *const u8,
    len: usize,
}

unsafe extern "C" {
    fn ghostty_search_new(alloc: Handle, out: *mut Handle, terminal: Handle) -> c_int;
    fn ghostty_search_free(search: Handle);
    fn ghostty_search_feed(search: Handle) -> c_int;
    fn ghostty_search_tick(search: Handle, status: *mut c_int) -> c_int;
    fn ghostty_search_set(search: Handle, option: c_int, value: *const c_void) -> c_int;
    fn ghostty_search_get(search: Handle, data: c_int, out: *mut c_void) -> c_int;
    fn ghostty_search_select_next(search: Handle) -> c_int;
    fn ghostty_search_select_prev(search: Handle) -> c_int;
}

pub(super) struct Search(NonNull<c_void>);

impl Drop for Search {
    fn drop(&mut self) {
        // SAFETY: exclusively owned and released under the owning terminal's lock.
        unsafe { ghostty_search_free(self.0.as_ptr()) }
    }
}

impl Terminal {
    pub(crate) fn start_find(&mut self, text: &str, fresh: bool) -> Result<(), ()> {
        if fresh || text.is_empty() {
            self.search = None;
        }
        if text.is_empty() {
            return Ok(());
        }
        let mut handle = ptr::null_mut();
        if let Some(search) = &self.search {
            handle = search.0.as_ptr();
        } else {
            // SAFETY: NULL selects the default allocator. The search borrows
            // this live terminal, which drops the search before its own handle.
            if unsafe { ghostty_search_new(ptr::null_mut(), &mut handle, self.handle.as_ptr()) }
                != SUCCESS
            {
                return Err(());
            }
            self.search = Some(Search(NonNull::new(handle).ok_or(())?));
        }
        let needle = GhosttyString {
            ptr: text.as_ptr(),
            len: text.len(),
        };
        // SAFETY: OPT_NEEDLE copies the UTF-8 bytes. Setting an identical
        // needle preserves the active match across navigation requests.
        unsafe {
            if ghostty_search_set(handle, 1, ptr::from_ref(&needle).cast()) != SUCCESS
                || ghostty_search_feed(handle) != SUCCESS
            {
                return Err(());
            }
        }
        Ok(())
    }

    /// A bounded step. Release the screen lock between steps, including
    /// between successive loads of scrollback pages.
    pub(crate) fn find_step(&mut self) -> Result<bool, ()> {
        let handle = self.search.as_ref().ok_or(())?.0.as_ptr();
        let mut state = 0;
        // SAFETY: the owning terminal and its search are exclusively held.
        unsafe {
            if ghostty_search_tick(handle, &mut state) != SUCCESS {
                return Err(());
            }
            match state {
                0 => Ok(false), // RUNNING
                1 if ghostty_search_feed(handle) == SUCCESS => Ok(false),
                2 => Ok(true), // COMPLETE
                _ => Err(()),
            }
        }
    }

    pub(crate) fn finish_find(&mut self, action: u32) -> Result<(usize, usize), ()> {
        let handle = self.search.as_ref().ok_or(())?.0.as_ptr();
        // SAFETY: search and terminal are exclusively held until the returned
        // untracked match has been copied into the terminal selection.
        unsafe {
            let status = match action {
                ANYONE_FIND_REFRESH => SUCCESS,
                ANYONE_FIND_NEWER => ghostty_search_select_prev(handle),
                _ => ghostty_search_select_next(handle),
            };
            if status == NO_VALUE {
                self.clear_selection();
                return Ok((0, 0));
            }
            let mut total = 0usize;
            let mut index = 0usize;
            let mut selection = MaybeUninit::<Selection>::uninit();
            // DATA_TOTAL_MATCHES and DATA_SELECTED_INDEX are size_t.
            // DATA_SELECTED_MATCH is a selection on the current screen.
            if status != SUCCESS
                || ghostty_search_get(handle, 3, ptr::from_mut(&mut total).cast()) != SUCCESS
            {
                return Err(());
            }
            let selected = ghostty_search_get(handle, 4, ptr::from_mut(&mut index).cast());
            if selected == NO_VALUE && action == ANYONE_FIND_REFRESH {
                return Ok((0, total));
            }
            if selected != SUCCESS || index >= total {
                return Err(());
            }
            if action != ANYONE_FIND_REFRESH {
                if ghostty_search_get(handle, 5, selection.as_mut_ptr().cast()) != SUCCESS {
                    return Err(());
                }
                self.update_selection(Some(selection.assume_init()));
            }
            Ok((index + 1, total))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find(terminal: &mut Terminal, text: &str, direction: u32) -> (usize, usize) {
        terminal.start_find(text, direction == 0).unwrap();
        for _ in 0..10000 {
            if terminal.find_step().unwrap() {
                return terminal.finish_find(direction).unwrap();
            }
        }
        panic!("find did not finish");
    }

    #[test]
    fn searches_history_in_both_directions_and_preserves_the_hit_after_close() {
        let mut t = Terminal::new(30, 3).unwrap();
        t.write(b"ERROR one\r\nError two\r\nerror three\r\n");
        t.write(&b"line\r\n".repeat(1200));
        assert_eq!(find(&mut t, "error", 0), (1, 3));
        assert_eq!(t.selection_text().unwrap(), "error");
        assert_eq!(find(&mut t, "error", 1), (2, 3));
        assert_eq!(t.selection_text().unwrap(), "Error");
        assert_eq!(find(&mut t, "error", ANYONE_FIND_NEWER), (1, 3));
        assert_eq!(find(&mut t, "error", ANYONE_FIND_NEWER), (3, 3));
        assert_eq!(t.selection_text().unwrap(), "ERROR");
        let offset = t.viewport_offset();
        t.write(b"ERROR four\r\n");
        assert_eq!(find(&mut t, "error", ANYONE_FIND_REFRESH), (4, 4));
        assert_eq!(t.viewport_offset(), offset);
        assert_eq!(t.selection_text().unwrap(), "ERROR");
        t.start_find("", true).unwrap();
        assert!(t.search.is_none());
        t.write(b"later\r\n");
        assert_eq!(t.viewport_offset(), offset);
        assert!(t.screen_text().unwrap().contains("ERROR one"));
        assert_eq!(t.selection_text().unwrap(), "ERROR");
        assert_eq!(find(&mut t, "absent", 0), (0, 0));
        assert_eq!(t.selection_text().unwrap(), "");
    }

    #[test]
    fn selection_extent_is_relative_to_the_viewport_and_ignores_non_matches() {
        let mut t = Terminal::new(16, 6).unwrap();
        t.write(b"0123456789abcdef\r\nshort");
        assert_eq!(find(&mut t, "cdef", 0), (1, 1));
        assert_eq!(t.selection_extent(), Some((1, 16)));
        assert_eq!(find(&mut t, "short", 0), (1, 1));
        assert_eq!(t.selection_extent(), Some((2, 5)));
        assert_eq!(find(&mut t, "absent", 0), (0, 0));
        assert_eq!(t.selection_extent(), None);
    }

    #[test]
    fn finds_unicode_across_soft_wraps_and_only_on_the_active_screen() {
        let mut t = Terminal::new(8, 3).unwrap();
        t.write("123456中文报错".as_bytes());
        assert_eq!(find(&mut t, "中文报错", 0), (1, 1));
        assert_eq!(t.selection_text().unwrap(), "中文报错");
        assert_eq!(t.selection_extent(), Some((1, 8)));
        t.write(b"\x1b[?1049h\x1b[Halternate");
        assert_eq!(find(&mut t, "中文报错", 1), (0, 0));
        assert_eq!(find(&mut t, "alternate", 0), (1, 1));
        t.write(b"\x1b[?1049l");
        assert_eq!(find(&mut t, "alternate", 1), (0, 0));
        assert_eq!(find(&mut t, "中文", 0), (1, 1));
    }
}

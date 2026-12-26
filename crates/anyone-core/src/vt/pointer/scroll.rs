//! Viewport and wheel routing. Input delta convention follows AppKit (up positive).
use super::{Handle, MOUSE_RESERVATION, SUCCESS, Terminal, c_int};
use crate::{
    ffi::{ANYONE_MOUSE_PRESS, AnyoneMouseEvent},
    vt::ghostty_terminal_get,
};
use std::ptr;

pub struct Scroll {
    pub lines: f64,
    pub x_px: f64,
    pub y_px: f64,
    pub modifiers: u16,
}

impl Scroll {
    pub fn reserved(&self) -> usize {
        // Include one extra line for the carried fraction (and rounding
        // near an integer). Both encodings fit MOUSE_RESERVATION per line.
        (self.lines.abs().ceil() as usize + 1) * MOUSE_RESERVATION
    }
}

#[repr(C)]
union ScrollValue {
    delta: isize,
    padding: [u64; 2],
}

#[repr(C)]
struct ScrollBehavior {
    tag: c_int,
    value: ScrollValue,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Scrollbar {
    total: u64,
    offset: u64,
    len: u64,
}

unsafe extern "C" {
    fn ghostty_terminal_scroll_viewport(terminal: Handle, behavior: ScrollBehavior) -> c_int;
    fn ghostty_terminal_compress(terminal: Handle, mode: c_int, out_result: *mut c_int) -> c_int;
}

impl Terminal {
    fn scrollbar(&self) -> Scrollbar {
        let mut bar = Scrollbar::default();
        // SAFETY: DATA_SCROLLBAR (9) writes GhosttyTerminalScrollbar to bar.
        unsafe { ghostty_terminal_get(self.handle.as_ptr(), 9, ptr::from_mut(&mut bar).cast()) };
        bar
    }

    /// A failed query is also a reason to leave the current view alone.
    pub(crate) fn at_live_edge(&self) -> bool {
        let bar = self.scrollbar();
        bar.len > 0 && bar.offset >= bar.total.saturating_sub(bar.len)
    }

    pub(crate) fn at_live_edge_without_selection(&self) -> bool {
        self.at_live_edge() && matches!(self.selection(), Ok(None))
    }

    pub(crate) fn viewport_covers_screen(&self) -> bool {
        let bar = self.scrollbar();
        bar.len > 0 && bar.offset == 0 && bar.total == bar.len
    }

    #[cfg(test)]
    pub(crate) fn history_rows(&self) -> u64 {
        let bar = self.scrollbar();
        bar.total.saturating_sub(bar.len)
    }

    #[cfg(test)]
    pub(crate) fn viewport_offset(&self) -> u64 {
        self.scrollbar().offset
    }

    /// Perform one bounded step. Returns true while more work is pending.
    pub(crate) fn compress_scrollback_step(&mut self) -> bool {
        let mut result = 0;
        // SAFETY: exclusive terminal access; INCREMENTAL (0) and the output
        // enum match terminal.h. The engine restores pages on demand.
        let status = unsafe { ghostty_terminal_compress(self.handle.as_ptr(), 0, &mut result) };
        status == SUCCESS && result == 1
    }

    fn scroll_viewport(&mut self, tag: c_int, delta: isize) -> bool {
        let mut value = ScrollValue { padding: [0; 2] };
        value.delta = delta;
        // SAFETY: live exclusive terminal, initialized by-value argument.
        // The caller chooses BOTTOM (1) or DELTA (2) from terminal.h.
        let status = unsafe {
            ghostty_terminal_scroll_viewport(self.handle.as_ptr(), ScrollBehavior { tag, value })
        };
        status == SUCCESS
    }

    pub(crate) fn reset_input_view(&mut self) -> bool {
        self.scroll_remainder = 0.0;
        let cleared = self.clear_selection();
        let mut active = true;
        // SAFETY: DATA_VIEWPORT_ACTIVE (32) writes a C bool to active.
        let status = unsafe {
            ghostty_terminal_get(self.handle.as_ptr(), 32, ptr::from_mut(&mut active).cast())
        };
        let moved = status == SUCCESS && !active && self.scroll_viewport(1, 0);
        cleared || moved
    }

    pub(crate) fn scroll(&mut self, scroll: Scroll, writable: bool) -> (Vec<u8>, bool) {
        if scroll.lines == 0.0 {
            return (Vec::new(), false);
        }
        let up = scroll.lines > 0.0;
        if self.scroll_remainder.is_sign_positive() != up {
            self.scroll_remainder = 0.0;
        }
        let report = writable && self.mouse_mode().reporting;
        let alternate = writable && !report && self.mode(1007) && self.alternate_screen();
        let viewport = (!report && !alternate).then(|| self.scrollbar());
        let at_edge = |bar: Scrollbar| {
            if up {
                bar.offset == 0
            } else {
                bar.offset >= bar.total.saturating_sub(bar.len)
            }
        };
        if viewport.is_some_and(at_edge) {
            self.scroll_remainder = 0.0;
            return (Vec::new(), false);
        }
        let sum = self.scroll_remainder + scroll.lines;
        let lines = sum.trunc() as isize;
        self.scroll_remainder = sum.fract();
        if lines == 0 {
            return (Vec::new(), false);
        }
        if report {
            let mut buf = [0; MOUSE_RESERVATION];
            let len = self.encode_mouse(
                AnyoneMouseEvent {
                    action: ANYONE_MOUSE_PRESS,
                    button: if up { 4 } else { 5 }, // Ghostty FOUR/FIVE: wheel up/down.
                    x_px: scroll.x_px,
                    y_px: scroll.y_px,
                    modifiers: scroll.modifiers,
                    click_count: 1,
                },
                &mut buf,
            );
            // Identical wheel presses encode identically; the encoder's
            // motion-only deduplication does not apply to buttons.
            return (buf[..len].repeat(lines.unsigned_abs()), false);
        }
        if alternate {
            // Alternate scroll generates cursor sequences, not physical key
            // events. Only DECCKM applies, even if Kitty reports key releases.
            let arrow = match (self.mode(1), up) {
                (true, true) => b"\x1bOA",
                (true, false) => b"\x1bOB",
                (false, true) => b"\x1b[A",
                (false, false) => b"\x1b[B",
            };
            return (arrow.repeat(lines.unsigned_abs()), false);
        }
        let old = viewport.unwrap().offset;
        if !self.scroll_viewport(2, -lines) {
            return (Vec::new(), false);
        }
        let here = self.scrollbar();
        if at_edge(here) {
            self.scroll_remainder = 0.0;
        }
        (Vec::new(), here.offset != old)
    }
}

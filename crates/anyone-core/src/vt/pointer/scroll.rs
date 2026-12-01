//! Viewport and wheel routing. Input delta convention follows AppKit (up positive).
use super::{Handle, MOUSE_RESERVATION, SUCCESS, Terminal, c_int};
use crate::{
    ffi::{ANYONE_MOUSE_PRESS, AnyoneMouseEvent},
    vt::ghostty_terminal_get,
};
use std::ptr;

pub(crate) const MAX_SCROLL_LINES: f64 = 256.0;

pub(crate) struct Scroll {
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
#[derive(Default)]
struct Scrollbar {
    total: u64,
    offset: u64,
    len: u64,
}

unsafe extern "C" {
    fn ghostty_terminal_scroll_viewport(terminal: Handle, behavior: ScrollBehavior) -> c_int;
}

impl Terminal {
    fn alternate_screen(&self) -> bool {
        let mut screen = 0i32;
        // SAFETY: DATA_ACTIVE_SCREEN (6) writes its C enum to writable storage.
        let status = unsafe {
            ghostty_terminal_get(self.handle.as_ptr(), 6, ptr::from_mut(&mut screen).cast())
        };
        status == SUCCESS && screen == 1
    }

    fn scrollbar(&self) -> Scrollbar {
        let mut bar = Scrollbar::default();
        // SAFETY: DATA_SCROLLBAR (9) writes GhosttyTerminalScrollbar to bar.
        unsafe { ghostty_terminal_get(self.handle.as_ptr(), 9, ptr::from_mut(&mut bar).cast()) };
        bar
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
        let bar = self.scrollbar();
        let moved = bar.offset < bar.total.saturating_sub(bar.len) && self.scroll_viewport(1, 0);
        cleared || moved
    }

    pub(crate) fn scroll(&mut self, scroll: Scroll, writable: bool) -> (Vec<u8>, bool) {
        let sum = self.scroll_remainder + scroll.lines;
        let lines = sum.trunc() as isize;
        self.scroll_remainder = sum.fract();
        if lines == 0 {
            return (Vec::new(), false);
        }
        let up = lines > 0;
        if writable && let Some(tracking) = self.mouse_tracking() {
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
                tracking,
                &mut buf,
            );
            // Identical wheel presses encode identically; the encoder's
            // motion-only deduplication does not apply to buttons.
            return (buf[..len].repeat(lines.unsigned_abs()), false);
        }
        if writable && self.mode(1007) && self.alternate_screen() {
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
        let old = self.scrollbar().offset;
        let moved = self.scroll_viewport(2, -lines) && self.scrollbar().offset != old;
        (Vec::new(), moved)
    }
}

//! Mouse reporting using the pinned libghostty-vt mouse/event.h and encoder.h.
mod scroll;
#[cfg(test)]
mod tests;
use super::{Handle, SUCCESS, Size, Terminal, ghostty_terminal_get};
use crate::ffi::{
    ANYONE_MOD_SHIFT, ANYONE_MOUSE_LEFT, ANYONE_MOUSE_MOTION, ANYONE_MOUSE_NONE,
    ANYONE_MOUSE_PRESS, ANYONE_MOUSE_RELEASE, AnyoneMouseEvent,
};
pub(crate) use scroll::{MAX_SCROLL_LINES, Scroll};
use std::ffi::{c_int, c_void};
use std::ptr;

pub(crate) const MOUSE_RESERVATION: usize = 128;

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(crate) struct MouseMode {
    pub reporting: bool,
    pub motion: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Owner {
    Local,
    Report,
}

#[repr(C)]
struct Position {
    x: f32,
    y: f32,
}

#[repr(C)]
struct Geometry {
    size: usize,
    width: u32,
    height: u32,
    cell_width: u32,
    cell_height: u32,
    padding: [u32; 4],
}

unsafe extern "C" {
    fn ghostty_mouse_encoder_new(allocator: *const c_void, out: *mut Handle) -> c_int;
    fn ghostty_mouse_encoder_free(encoder: Handle);
    fn ghostty_mouse_encoder_set_from_terminal(encoder: Handle, terminal: Handle) -> c_int;
    fn ghostty_mouse_encoder_set(encoder: Handle, option: c_int, value: *const c_void) -> c_int;
    fn ghostty_mouse_encoder_encode(
        encoder: Handle,
        event: Handle,
        buf: *mut u8,
        len: usize,
        written: *mut usize,
    ) -> c_int;
    fn ghostty_mouse_event_new(allocator: *const c_void, out: *mut Handle) -> c_int;
    fn ghostty_mouse_event_free(event: Handle);
    fn ghostty_mouse_event_set_action(event: Handle, action: c_int) -> c_int;
    fn ghostty_mouse_event_set_button(event: Handle, button: c_int) -> c_int;
    fn ghostty_mouse_event_clear_button(event: Handle) -> c_int;
    fn ghostty_mouse_event_set_mods(event: Handle, mods: u16) -> c_int;
    fn ghostty_mouse_event_set_position(event: Handle, position: Position) -> c_int;
}

pub(super) struct MouseEncoder {
    encoder: Handle,
    probe: Handle,
    event: Handle,
}

impl MouseEncoder {
    fn new() -> Option<Self> {
        let mut mouse = Self {
            encoder: ptr::null_mut(),
            probe: ptr::null_mut(),
            event: ptr::null_mut(),
        };
        // SAFETY: writable outs and the default allocator. Drop accepts
        // partial initialization; the option copies the bool immediately.
        unsafe {
            if ghostty_mouse_encoder_new(ptr::null(), &mut mouse.encoder) != SUCCESS
                || ghostty_mouse_encoder_new(ptr::null(), &mut mouse.probe) != SUCCESS
                || ghostty_mouse_event_new(ptr::null(), &mut mouse.event) != SUCCESS
                || ghostty_mouse_encoder_set(mouse.encoder, 5, ptr::from_ref(&true).cast())
                    != SUCCESS
            {
                return None;
            }
        }
        Some(mouse)
    }

    fn probe_mode(&mut self, terminal: Handle) -> MouseMode {
        let mut buf = [0; MOUSE_RESERVATION];
        let size = Size {
            cols: 2,
            rows: 2,
            w: 8,
            h: 16,
        };
        let press = AnyoneMouseEvent {
            action: ANYONE_MOUSE_PRESS,
            button: ANYONE_MOUSE_LEFT,
            x_px: 1.0,
            y_px: 1.0,
            click_count: 1,
            modifiers: 0,
        };
        let hover = AnyoneMouseEvent {
            action: ANYONE_MOUSE_MOTION,
            button: ANYONE_MOUSE_NONE,
            click_count: 0,
            ..press
        };
        let emits = |this: &mut Self, event, buf: &mut [_; MOUSE_RESERVATION]| {
            this.encode(this.probe, terminal, size, event, buf)
                .is_some_and(|len| len > 0)
        };
        let reporting = emits(self, press, &mut buf);
        MouseMode {
            reporting,
            motion: reporting && emits(self, hover, &mut buf),
        }
    }

    fn encode(
        &mut self,
        encoder: Handle,
        terminal: Handle,
        size: Size,
        mouse: AnyoneMouseEvent,
        buf: &mut [u8; MOUSE_RESERVATION],
    ) -> Option<usize> {
        let geom = Geometry {
            size: size_of::<Geometry>(),
            width: u32::from(size.cols) * size.w,
            height: u32::from(size.rows) * size.h,
            cell_width: size.w,
            cell_height: size.h,
            padding: [0; 4],
        };
        // Preserve the inside/outside distinction for the encoder, but avoid
        // narrowing arbitrarily large finite coordinates to infinite floats.
        let position = Position {
            x: mouse.x_px.clamp(-1.0, f64::from(geom.width)) as f32,
            y: mouse.y_px.clamp(-1.0, f64::from(geom.height)) as f32,
        };
        let held = mouse.button != ANYONE_MOUSE_NONE;
        let event = self.event;
        let mut written = 0;
        // SAFETY: all handles are live and exclusive. Options copy Geometry
        // and bool. The event uses Ghostty's enum values; the stack buffer
        // and written out parameter last through encoding.
        unsafe {
            if ghostty_mouse_encoder_set_from_terminal(encoder, terminal) != SUCCESS
                || ghostty_mouse_encoder_set(encoder, 3, ptr::from_ref(&geom).cast()) != SUCCESS
                || ghostty_mouse_encoder_set(encoder, 4, ptr::from_ref(&held).cast()) != SUCCESS
                || ghostty_mouse_event_set_action(event, mouse.action as c_int) != SUCCESS
                || if held {
                    ghostty_mouse_event_set_button(event, mouse.button as c_int) != SUCCESS
                } else {
                    ghostty_mouse_event_clear_button(event) != SUCCESS
                }
                || ghostty_mouse_event_set_mods(event, mouse.modifiers) != SUCCESS
                || ghostty_mouse_event_set_position(event, position) != SUCCESS
                || ghostty_mouse_encoder_encode(
                    encoder,
                    event,
                    buf.as_mut_ptr(),
                    buf.len(),
                    &mut written,
                ) != SUCCESS
            {
                return None;
            }
        }
        (written <= buf.len()).then_some(written)
    }
}

impl Drop for MouseEncoder {
    fn drop(&mut self) {
        // SAFETY: sole owner; both destructors accept NULL.
        unsafe {
            ghostty_mouse_event_free(self.event);
            ghostty_mouse_encoder_free(self.probe);
            ghostty_mouse_encoder_free(self.encoder);
        }
    }
}

impl Terminal {
    pub(crate) fn mouse_mode(&self) -> MouseMode {
        self.mouse_mode
    }

    pub(super) fn refresh_mouse_mode(&mut self) {
        let terminal = self.handle.as_ptr();
        let mut tracking = false;
        // SAFETY: live terminal; DATA_MOUSE_TRACKING (11) writes a C bool.
        let status =
            unsafe { ghostty_terminal_get(terminal, 11, ptr::from_mut(&mut tracking).cast()) };
        let mode = if status == SUCCESS && tracking {
            // Ghostty 1.0.2 may return true when another DEC bit is still set
            // but its effective encoder mode is NONE. Probe that same engine
            // state at an in-grid location; never enqueue the probe bytes or
            // disturb the real encoder's last-cell tracking.
            if self.mouse_encoder.is_none() {
                self.mouse_encoder = MouseEncoder::new();
            }
            self.mouse_encoder
                .as_mut()
                .map_or_else(MouseMode::default, |encoder| encoder.probe_mode(terminal))
        } else {
            MouseMode::default()
        };
        if self.mouse_mode.reporting && !mode.reporting {
            self.mouse_buttons
                .iter_mut()
                .filter(|held| **held == Some(Owner::Report))
                .for_each(|held| *held = None);
        }
        self.mouse_mode = mode;
    }

    fn encode_mouse(
        &mut self,
        mouse: AnyoneMouseEvent,
        buf: &mut [u8; MOUSE_RESERVATION],
    ) -> usize {
        self.mouse_encoder
            .as_mut()
            .and_then(|encoder| {
                encoder.encode(encoder.encoder, self.handle.as_ptr(), self.size, mouse, buf)
            })
            .unwrap_or(0)
    }

    pub(crate) fn mouse(&mut self, mouse: AnyoneMouseEvent, writable: bool) -> (Vec<u8>, bool) {
        let shift = mouse.modifiers & ANYONE_MOD_SHIFT != 0;
        let reporting = writable && self.mouse_mode.reporting;
        let owner = if mouse.button == ANYONE_MOUSE_NONE {
            // Hover has no button lifetime of its own.
            (reporting && !shift).then_some(Owner::Report)
        } else {
            let held = &mut self.mouse_buttons[(mouse.button - 1) as usize];
            match mouse.action {
                ANYONE_MOUSE_PRESS => {
                    let owner = if reporting && !shift {
                        Owner::Report
                    } else {
                        Owner::Local
                    };
                    *held = Some(owner);
                    Some(owner)
                }
                ANYONE_MOUSE_RELEASE => held.take(),
                _ if *held == Some(Owner::Report) && !reporting => held.take(),
                _ => *held,
            }
        };
        match owner {
            Some(Owner::Report) if reporting => {
                let mut buf = [0; MOUSE_RESERVATION];
                let len = self.encode_mouse(mouse, &mut buf);
                (buf[..len].to_vec(), false)
            }
            Some(Owner::Local) if mouse.button == ANYONE_MOUSE_LEFT => {
                // With reporting enabled, Shift only requests a fresh local gesture.
                let extend = !reporting
                    && shift
                    && mouse.action == ANYONE_MOUSE_PRESS
                    && mouse.click_count == 1;
                (Vec::new(), self.select_mouse(mouse, extend))
            }
            _ => (Vec::new(), false),
        }
    }
}

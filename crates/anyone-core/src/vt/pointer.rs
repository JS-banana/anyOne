//! Mouse reporting using the pinned libghostty-vt mouse/event.h and encoder.h.
mod scroll;
#[cfg(test)]
mod tests;
use super::{Handle, SUCCESS, Size, Terminal};
use crate::ffi::{
    ANYONE_MOD_SHIFT, ANYONE_MOUSE_LEFT, ANYONE_MOUSE_NONE, ANYONE_MOUSE_PRESS,
    ANYONE_MOUSE_RELEASE, AnyoneMouseEvent,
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

// GhosttyMouseTrackingMode values; DECSET bits may coexist.
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(i32)]
enum Tracking {
    Normal = 2,
    Button = 3,
    Any = 4,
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
    event: Handle,
}

impl MouseEncoder {
    fn new() -> Option<Self> {
        let mut mouse = Self {
            encoder: ptr::null_mut(),
            event: ptr::null_mut(),
        };
        // SAFETY: writable outs and the default allocator. Drop accepts
        // partial initialization; the option copies the bool immediately.
        unsafe {
            if ghostty_mouse_encoder_new(ptr::null(), &mut mouse.encoder) != SUCCESS
                || ghostty_mouse_event_new(ptr::null(), &mut mouse.event) != SUCCESS
                || ghostty_mouse_encoder_set(mouse.encoder, 5, ptr::from_ref(&true).cast())
                    != SUCCESS
            {
                return None;
            }
        }
        Some(mouse)
    }

    fn encode(
        &mut self,
        terminal: Handle,
        size: Size,
        mouse: AnyoneMouseEvent,
        tracking: Tracking,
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
        let (encoder, event) = (self.encoder, self.event);
        let mut written = 0;
        // SAFETY: all handles are live and exclusive. The options copy
        // the C tracking enum, Geometry and bool. The event uses Ghostty's enum values;
        // the stack buffer and written out parameter last through encoding.
        unsafe {
            // Keep the engine's coordinate format. Override only tracking:
            // e.g. DECRST 1003 can leave 1002 set while the engine uses NONE.
            if ghostty_mouse_encoder_set_from_terminal(encoder, terminal) != SUCCESS
                || ghostty_mouse_encoder_set(encoder, 1, ptr::from_ref(&(tracking as c_int)).cast())
                    != SUCCESS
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
            ghostty_mouse_encoder_free(self.encoder);
        }
    }
}

impl Terminal {
    pub(crate) fn mouse_mode(&self) -> MouseMode {
        let tracking = self.mouse_tracking();
        MouseMode {
            reporting: tracking.is_some(),
            motion: tracking == Some(Tracking::Any),
        }
    }

    fn mouse_tracking(&self) -> Option<Tracking> {
        if self.mode(1003) {
            Some(Tracking::Any)
        } else if self.mode(1002) {
            Some(Tracking::Button)
        } else if self.mode(1000) {
            Some(Tracking::Normal)
        } else {
            None
        }
    }

    fn encode_mouse(
        &mut self,
        mouse: AnyoneMouseEvent,
        tracking: Tracking,
        buf: &mut [u8; MOUSE_RESERVATION],
    ) -> usize {
        if self.mouse_encoder.is_none() {
            self.mouse_encoder = MouseEncoder::new();
        }
        self.mouse_encoder
            .as_mut()
            .and_then(|encoder| {
                encoder.encode(self.handle.as_ptr(), self.size, mouse, tracking, buf)
            })
            .unwrap_or(0)
    }

    pub(crate) fn mouse(&mut self, mouse: AnyoneMouseEvent, writable: bool) -> (Vec<u8>, bool) {
        let tracking = writable.then(|| self.mouse_tracking()).flatten();
        let shift = mouse.modifiers & ANYONE_MOD_SHIFT != 0;
        let reporting = tracking.is_some();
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
            Some(Owner::Report) if let Some(tracking) = tracking => {
                let mut buf = [0; MOUSE_RESERVATION];
                let len = self.encode_mouse(mouse, tracking, &mut buf);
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

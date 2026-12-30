//! Selection snapshots and gesture state (libghostty-vt 1.0.2 selection.h).
mod text;
use super::{
    Coordinate, GridRef, Handle, NO_VALUE, SUCCESS, Terminal, ghostty_terminal_get,
    ghostty_terminal_set,
};
use crate::ffi::{ANYONE_MOUSE_MOTION, ANYONE_MOUSE_PRESS, ANYONE_MOUSE_RELEASE, AnyoneMouseEvent};
use std::ffi::{c_int, c_void};
use std::mem::MaybeUninit;
use std::ptr;
pub(crate) use text::SelectionError;

#[repr(C)]
pub(super) struct Selection {
    pub(super) start: GridRef,
    pub(super) end: GridRef,
    pub(super) rectangle: bool,
}

#[repr(C)]
struct Position {
    x: f64,
    y: f64,
}

#[repr(C)]
struct Geometry {
    columns: u32,
    cell_width: u32,
    padding_left: u32,
    screen_height: u32,
}

#[repr(C)]
struct Behaviors {
    single: c_int,
    double: c_int,
    triple: c_int,
}

unsafe extern "C" {
    fn ghostty_selection_gesture_new(allocator: *const c_void, out: *mut Handle) -> c_int;
    fn ghostty_selection_gesture_free(gesture: Handle, terminal: Handle);
    fn ghostty_selection_gesture_reset(gesture: Handle, terminal: Handle);
    fn ghostty_selection_gesture_event_new(
        allocator: *const c_void,
        out: *mut Handle,
        kind: c_int,
    ) -> c_int;
    fn ghostty_selection_gesture_event_free(event: Handle);
    fn ghostty_selection_gesture_event_set(
        event: Handle,
        option: c_int,
        value: *const c_void,
    ) -> c_int;
    fn ghostty_selection_gesture_event(
        gesture: Handle,
        terminal: Handle,
        event: Handle,
        out: *mut Selection,
    ) -> c_int;
    fn ghostty_terminal_select_all(terminal: Handle, out: *mut Selection) -> c_int;
    fn ghostty_terminal_selection_ordered(
        terminal: Handle,
        selection: *const Selection,
        order: c_int,
        out: *mut Selection,
    ) -> c_int;
    fn ghostty_terminal_point_from_grid_ref(
        terminal: Handle,
        reference: *const GridRef,
        tag: c_int,
        out: *mut Coordinate,
    ) -> c_int;
    fn ghostty_terminal_selection_equal(
        terminal: Handle,
        a: *const Selection,
        b: *const Selection,
        equal: *mut bool,
    ) -> c_int;
}

pub(super) struct Gesture {
    terminal: Handle,
    handle: Handle,
    events: [Handle; 3], // PRESS, RELEASE, DRAG
    dragging: bool,
    extending: bool,
}

impl Gesture {
    fn new(terminal: Handle) -> Option<Self> {
        let mut gesture = Self {
            terminal,
            handle: ptr::null_mut(),
            events: [ptr::null_mut(); 3],
            dragging: false,
            extending: false,
        };
        // SAFETY: writable outs, NULL chooses the default allocator. Drop
        // accepts any partial initialization and runs before terminal free.
        unsafe {
            if ghostty_selection_gesture_new(ptr::null(), &mut gesture.handle) != SUCCESS {
                return None;
            }
            for (kind, out) in gesture.events.iter_mut().enumerate() {
                if ghostty_selection_gesture_event_new(ptr::null(), out, kind as c_int) != SUCCESS {
                    return None;
                }
            }
        }
        Some(gesture)
    }

    pub(super) fn cancel(&mut self) {
        if std::mem::take(&mut self.dragging) && !self.extending {
            // SAFETY: both handles are live and exclusive under the terminal lock.
            unsafe { ghostty_selection_gesture_reset(self.handle, self.terminal) }
        }
        self.extending = false;
    }

    fn event(&mut self, terminal: &mut Terminal, mouse: AnyoneMouseEvent, extend: bool) -> bool {
        if mouse.action != ANYONE_MOUSE_PRESS && !self.dragging {
            return false;
        }
        if self.extending && mouse.action == ANYONE_MOUSE_RELEASE {
            // An extending press bypassed the engine gesture entirely.
            self.dragging = false;
            self.extending = false;
            return false;
        }
        let size = terminal.size;
        let height = u32::from(size.rows) * size.h;
        let width = u32::from(size.cols) * size.w;
        let pos = Position {
            x: mouse.x_px.clamp(0.0, f64::from(width) - 0.01),
            y: mouse.y_px.clamp(0.0, f64::from(height) - 0.01),
        };
        let Some(reference) = terminal.grid_ref(
            (pos.x / f64::from(size.w)) as u16,
            (pos.y / f64::from(size.h)) as u32,
        ) else {
            if mouse.action == ANYONE_MOUSE_RELEASE {
                self.cancel();
            }
            return false;
        };
        if mouse.action == ANYONE_MOUSE_PRESS {
            self.dragging = true;
            self.extending = extend;
        }
        if self.extending {
            if let Ok(Some(mut selection)) = terminal.selection() {
                if mouse.action == ANYONE_MOUSE_PRESS {
                    let Some(anchor) = terminal.farther_endpoint(&selection, &reference) else {
                        self.extending = false;
                        self.dragging = false;
                        return false;
                    };
                    selection.start = anchor;
                }
                selection.end = reference;
                return terminal.update_selection(Some(selection));
            }
            if mouse.action != ANYONE_MOUSE_PRESS {
                return false;
            }
            // Shift-click without an existing selection starts a normal gesture.
            self.extending = false;
        }

        let event = self.events[mouse.action as usize];
        let set = |option, value| {
            // SAFETY: this is the event matching the action. The caller passes
            // the exact option type; the setter copies it synchronously.
            unsafe { ghostty_selection_gesture_event_set(event, option, value) == SUCCESS }
        };
        if !set(1, ptr::from_ref(&reference).cast()) {
            return false;
        }
        match mouse.action {
            ANYONE_MOUSE_PRESS => {
                // AppKit already resolves repeat timing and distance. Select
                // the corresponding behavior for an untimed engine press.
                let behaviors = Behaviors {
                    single: c_int::from(mouse.click_count.saturating_sub(1)),
                    double: 1,
                    triple: 2,
                };
                if !set(7, ptr::from_ref(&behaviors).cast()) || !set(2, ptr::from_ref(&pos).cast())
                {
                    return false;
                }
            }
            ANYONE_MOUSE_MOTION => {
                let geometry = Geometry {
                    columns: size.cols.into(),
                    cell_width: size.w,
                    padding_left: 0,
                    screen_height: height,
                };
                if !set(9, ptr::from_ref(&geometry).cast()) || !set(2, ptr::from_ref(&pos).cast()) {
                    return false;
                }
            }
            _ => self.dragging = false,
        }
        let mut selection = MaybeUninit::uninit();
        // SAFETY: the refs belong to this active screen and are used before
        // the next terminal mutation; all required event options are set.
        unsafe {
            match ghostty_selection_gesture_event(
                self.handle,
                self.terminal,
                event,
                selection.as_mut_ptr(),
            ) {
                SUCCESS => terminal.update_selection(Some(selection.assume_init())),
                NO_VALUE if mouse.action == ANYONE_MOUSE_PRESS => terminal.update_selection(None),
                _ => false,
            }
        }
    }
}

impl Drop for Gesture {
    fn drop(&mut self) {
        // SAFETY: these are our handles (possibly NULL on partial init), and
        // Terminal drops the gesture before freeing its terminal handle.
        unsafe {
            for event in self.events {
                ghostty_selection_gesture_event_free(event);
            }
            ghostty_selection_gesture_free(self.handle, self.terminal);
        }
    }
}

impl Terminal {
    /// One-based first visible row and the rightmost column the selection
    /// can occupy. A wrapped hit reaches the right margin. Never walk cells.
    pub(crate) fn selection_extent(&self) -> Option<(u32, u16)> {
        let selection = self.selection().ok()??;
        let visible = |reference: &GridRef| {
            let mut point = Coordinate { x: 0, y: 0 };
            // SAFETY: selection() returned live refs on this screen. The terminal
            // lock is held with no intervening mutation. VIEWPORT is point.h tag 1.
            let status = unsafe {
                ghostty_terminal_point_from_grid_ref(
                    self.handle.as_ptr(),
                    reference,
                    super::VIEWPORT,
                    &mut point,
                )
            };
            (status == SUCCESS).then_some(point)
        };
        match (visible(&selection.start), visible(&selection.end)) {
            (Some(a), Some(b)) if a.y == b.y => Some((a.y + 1, a.x.max(b.x) + 1)),
            (Some(a), Some(b)) => Some((a.y.min(b.y) + 1, self.size.cols)),
            (Some(a), None) => Some((a.y + 1, self.size.cols)),
            (None, Some(_)) => Some((1, self.size.cols)),
            (None, None) => None,
        }
    }

    fn farther_endpoint(&self, selection: &Selection, click: &GridRef) -> Option<GridRef> {
        let terminal = self.handle.as_ptr();
        let index = |reference: &GridRef| {
            let mut p = Coordinate { x: 0, y: 0 };
            // SAFETY: ref is a live snapshot on the active screen. SCREEN (2)
            // includes scrollback, so off-viewport endpoints are representable.
            let status =
                unsafe { ghostty_terminal_point_from_grid_ref(terminal, reference, 2, &mut p) };
            (status == SUCCESS).then(|| u64::from(p.y) * u64::from(self.size.cols) + u64::from(p.x))
        };
        let mut ordered = MaybeUninit::uninit();
        // SAFETY: selection belongs to this screen with no intervening mutation;
        // FORWARD (0) writes a fresh snapshot to correctly sized storage.
        let ordered = unsafe {
            (ghostty_terminal_selection_ordered(terminal, selection, 0, ordered.as_mut_ptr())
                == SUCCESS)
                .then(|| ordered.assume_init())?
        };
        let click = index(click)?;
        let left = click.abs_diff(index(&ordered.start)?);
        let right = click.abs_diff(index(&ordered.end)?);
        Some(if left >= right {
            ordered.start
        } else {
            ordered.end
        })
    }

    fn selection_bit(&self) -> u8 {
        1 << u8::from(self.alternate_screen())
    }

    pub(super) fn selection(&self) -> Result<Option<Selection>, ()> {
        if self.selection_screens == 0 {
            return Ok(None);
        }
        self.selection_on(self.selection_bit())
    }

    pub(super) fn has_render_selection(&mut self) -> bool {
        if self.selection_screens == 0 {
            return false;
        }
        let bit = self.selection_bit();
        if matches!(self.selection_on(bit), Ok(None)) {
            // VT output may have cleared/evicted the selection. Do not drop
            // the other screen's hint; it can become active again later.
            self.selection_screens &= !bit;
            false
        } else {
            true
        }
    }

    fn selection_on(&self, bit: u8) -> Result<Option<Selection>, ()> {
        if self.selection_screens & bit == 0 {
            return Ok(None);
        }
        let mut selection = MaybeUninit::<Selection>::uninit();
        // SAFETY: live exclusive terminal and output of the DATA_SELECTION type.
        unsafe {
            match ghostty_terminal_get(self.handle.as_ptr(), 31, selection.as_mut_ptr().cast()) {
                SUCCESS => Ok(Some(selection.assume_init())),
                NO_VALUE => Ok(None),
                _ => Err(()),
            }
        }
    }

    pub(super) fn update_selection(&mut self, selection: Option<Selection>) -> bool {
        if self.selection_screens == 0 && selection.is_none() {
            return false;
        }
        let bit = self.selection_bit();
        let Ok(old) = self.selection_on(bit) else {
            return false;
        };
        let terminal = self.handle.as_ptr();
        // SAFETY: both selection snapshots (if present) came from this active
        // screen and no terminal mutation intervened. OPT_SELECTION copies
        // into terminal-owned tracked refs, or clears on NULL.
        let changed = unsafe {
            match (&old, &selection) {
                (None, None) => {
                    self.selection_screens &= !bit;
                    return false;
                }
                (Some(a), Some(b)) => {
                    let mut equal = false;
                    if ghostty_terminal_selection_equal(terminal, a, b, &mut equal) != SUCCESS
                        || equal
                    {
                        return false;
                    }
                }
                _ => (),
            }
            ghostty_terminal_set(
                terminal,
                22,
                selection.as_ref().map_or(ptr::null(), ptr::from_ref).cast(),
            ) == SUCCESS
        };
        if changed {
            if selection.is_some() {
                self.selection_screens |= bit;
            } else {
                self.selection_screens &= !bit;
            }
        }
        changed
    }

    pub(crate) fn clear_selection(&mut self) -> bool {
        if let Some(gesture) = &mut self.gesture {
            gesture.cancel();
        }
        self.update_selection(None)
    }

    pub(crate) fn select_all(&mut self) -> bool {
        if let Some(gesture) = &mut self.gesture {
            gesture.cancel();
        }
        let mut selection = MaybeUninit::uninit();
        // SAFETY: live exclusive terminal and writable Selection; consume the
        // resulting snapshot immediately, only initialized on success.
        unsafe {
            match ghostty_terminal_select_all(self.handle.as_ptr(), selection.as_mut_ptr()) {
                SUCCESS => self.update_selection(Some(selection.assume_init())),
                NO_VALUE => self.update_selection(None),
                _ => false,
            }
        }
    }

    pub(super) fn select_mouse(&mut self, mouse: AnyoneMouseEvent, extend: bool) -> bool {
        let Some(mut gesture) = self.gesture.take().or_else(|| {
            (mouse.action == ANYONE_MOUSE_PRESS)
                .then(|| Gesture::new(self.handle.as_ptr()))
                .flatten()
        }) else {
            return false;
        };
        let changed = gesture.event(self, mouse, extend);
        self.gesture = Some(gesture);
        changed
    }
}

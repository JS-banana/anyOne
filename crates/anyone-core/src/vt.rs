mod effects;
pub(crate) use effects::NOTIFICATION_BATCH_LIMIT;
mod formatter;
pub(crate) mod input;
pub(crate) mod pointer;
mod render;
mod restore;
mod search;
mod selection;

pub(crate) use effects::Effects;
pub use effects::{Notification, ProgramStatus};
use effects::{Receiver, Size};
pub use render::{
    ANYONE_CELL_BOLD, ANYONE_CELL_FAINT, ANYONE_CELL_HIDDEN, ANYONE_CELL_ITALIC,
    ANYONE_CELL_OVERLINE, ANYONE_CELL_SELECTED, ANYONE_CELL_SPACER, ANYONE_CELL_STRIKE,
    ANYONE_CELL_UNDERLINE_MASK, ANYONE_CELL_UNDERLINE_SHIFT, ANYONE_CELL_WIDE, AnyoneFrame,
    AnyoneMissingGlyph, AnyoneRenderCell, AnyoneRenderCursor, AnyoneRenderResult,
    AnyoneTerminalTheme,
};
pub(crate) use render::{Atlas, HOLD_LIMIT};
pub(crate) use restore::RestoreError;
pub(crate) use selection::SelectionError;
use std::ffi::{c_int, c_void};
use std::ptr::{self, NonNull};

// libghostty-vt 1.0.2: terminal.h, point.h, grid_ref.h and screen.h.
// These ABI types never leave this module and its callback bindings.
type Handle = *mut c_void;
const SUCCESS: c_int = 0;
const VIEWPORT: c_int = 1;
const WIDE: c_int = 3;
const OUT_OF_SPACE: c_int = -3;
const NO_VALUE: c_int = -4;

// libghostty-vt io.h: synchronous writer shared by paste and formatter.
#[repr(C)]
struct Writer {
    write: unsafe extern "C" fn(*mut c_void, *const u8, usize) -> bool,
    userdata: *mut c_void,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Coordinate {
    x: u16,
    y: u32,
}

#[repr(C)]
union PointValue {
    coordinate: Coordinate,
    padding: [u64; 2],
}

#[repr(C)]
struct Point {
    tag: c_int,
    value: PointValue,
}

#[derive(Clone, Copy)]
#[repr(C)]
struct GridRef {
    node: Handle,
    x: u16,
    y: u16,
}

unsafe extern "C" {
    fn ghostty_terminal_new(
        allocator: *const c_void,
        out: *mut Handle,
        cols: u16,
        rows: u16,
    ) -> c_int;
    fn ghostty_terminal_free(terminal: Handle);
    fn ghostty_terminal_set(terminal: Handle, option: c_int, value: *const c_void) -> c_int;
    fn ghostty_terminal_get(terminal: Handle, data: c_int, out: *mut c_void) -> c_int;
    fn ghostty_terminal_resize(terminal: Handle, cols: u16, rows: u16, w: u32, h: u32) -> c_int;
    fn ghostty_terminal_vt_write(terminal: Handle, data: *const u8, len: usize);
    fn ghostty_terminal_grid_ref(terminal: Handle, point: Point, out: *mut GridRef) -> c_int;
    fn ghostty_grid_ref_cell(reference: *const GridRef, out: *mut u64) -> c_int;
    fn ghostty_grid_ref_graphemes(
        reference: *const GridRef,
        buf: *mut u32,
        len: usize,
        written: *mut usize,
    ) -> c_int;
    fn ghostty_cell_get(cell: u64, data: c_int, out: *mut c_void) -> c_int;
}

pub(crate) struct Terminal {
    handle: NonNull<c_void>,
    receiver: NonNull<Receiver>,
    size: Size,
    render: Option<render::Render>,
    selection_background: u32,
    gesture: Option<selection::Gesture>,
    search: Option<search::Search>,
    pub(crate) render_paused: bool,
    selection_screens: u8, // A selection may exist on the primary/alternate screen (bits 0 and 1).
    mouse_encoder: Option<pointer::MouseEncoder>,
    mouse_mode: pointer::MouseMode,
    mouse_buttons: [Option<pointer::Owner>; 3],
    scroll_remainder: f64,
}

// SAFETY: Ghostty has no thread affinity; callbacks run synchronously and
// userdata stays at a fixed heap address. Shared session access always takes
// its mutex, so the same handle is never accessed concurrently. Not Sync.
unsafe impl Send for Terminal {}

impl Terminal {
    pub(super) fn new(cols: u16, rows: u16) -> Option<Self> {
        Self::with_theme(cols, rows, &AnyoneTerminalTheme::default())
    }

    pub(crate) fn with_theme(cols: u16, rows: u16, theme: &AnyoneTerminalTheme) -> Option<Self> {
        if cols == 0 || rows == 0 {
            return None;
        }
        let mut handle = ptr::null_mut();
        // SAFETY: valid output, nonzero dimensions, and NULL selects the default allocator.
        let result = unsafe { ghostty_terminal_new(ptr::null(), &mut handle, cols, rows) };
        if result != SUCCESS {
            return None;
        }
        let size = Size {
            rows,
            cols,
            w: 8,
            h: 16,
        };
        let handle = NonNull::new(handle)?;
        let receiver = NonNull::from(Box::leak(Box::new(Receiver::new(size))));
        let mut terminal = Self {
            handle,
            receiver,
            size,
            render: None,
            selection_background: 0,
            gesture: None,
            search: None,
            render_paused: false,
            selection_screens: 0,
            mouse_encoder: None,
            mouse_mode: pointer::MouseMode::default(),
            mouse_buttons: [None; 3],
            scroll_remainder: 0.0,
        };
        // SAFETY: the terminal owns both allocations, freeing the engine first.
        unsafe { effects::install(handle.as_ptr(), receiver.as_ptr()) }.then_some(())?;
        terminal.set_theme(theme).then_some(())?;
        terminal
            .resize(cols, rows, size.w, size.h)
            .then_some(terminal)
    }

    pub(super) fn write(&mut self, bytes: &[u8]) {
        // SAFETY: live exclusive handle; the input is borrowed only for this call.
        unsafe { ghostty_terminal_vt_write(self.handle.as_ptr(), bytes.as_ptr(), bytes.len()) }
        self.refresh_mouse_mode();
    }

    pub(crate) fn write_replay(&mut self, bytes: &[u8]) {
        self.receiver().replaying = true;
        self.write(bytes);
        self.receiver().replaying = false;
    }

    pub(crate) fn title(&self) -> Option<String> {
        // SAFETY: this Terminal owns the handle and is accessed under its lock.
        unsafe { effects::title(self.handle.as_ptr()) }
    }

    fn receiver(&mut self) -> &mut Receiver {
        // SAFETY: sole owner; the mutable borrow ends before any engine call
        // that could synchronously access the same allocation via userdata.
        unsafe { self.receiver.as_mut() }
    }

    pub(crate) fn drain(&mut self) -> Effects {
        self.receiver().drain()
    }

    pub(crate) fn render_hold_elapsed(&mut self) {
        let receiver = self.receiver();
        receiver.hold_timed_out = true;
        // IO can feed another adjacent l/h before the async renderer wakes.
        // Honor the already-scheduled fallback once, even if l/h rearmed it.
        receiver.fallback_pending = true;
    }

    pub(crate) fn release_render_hold(&mut self) {
        self.receiver().release_render_hold();
    }

    pub(crate) fn resize(&mut self, cols: u16, rows: u16, w: u32, h: u32) -> bool {
        if cols == 0 || rows == 0 || w == 0 || h == 0 {
            return false;
        }
        let size = Size { rows, cols, w, h };
        self.receiver().size = size;
        // SAFETY: exclusive access; callback receives the new size even if
        // resize synchronously emits a size report.
        if unsafe { ghostty_terminal_resize(self.handle.as_ptr(), cols, rows, w, h) } != SUCCESS {
            self.receiver().size = self.size;
            return false;
        }
        self.size = size;
        true
    }

    pub(crate) fn alternate_screen(&self) -> bool {
        self.active_screen() == Some(1)
    }

    fn active_screen(&self) -> Option<i32> {
        let mut screen = 0i32;
        // SAFETY: DATA_ACTIVE_SCREEN (6) writes its C enum to writable storage.
        let status = unsafe {
            ghostty_terminal_get(self.handle.as_ptr(), 6, ptr::from_mut(&mut screen).cast())
        };
        (status == SUCCESS).then_some(screen)
    }

    /// Only for the presentation of an already exited, directly launched agent.
    /// If it died on the alternate screen, restore the local primary grid. No
    /// input, replies or side effects are forwarded to a PTY or to the daemon.
    pub(crate) fn exit_screen_empty(&mut self) -> bool {
        if self.alternate_screen() {
            // Cancel a partially received escape sequence before the local reset.
            self.write_replay(b"\x18\x1b[?1049l");
            self.drain();
            self.release_render_hold();
            self.request_frame_copy();
        }
        // With any scrollback, keep the terminal available for reading. With
        // none, the viewport covers the primary grid. A failed read is not blank.
        if self.active_screen() != Some(0) || !self.viewport_covers_screen() {
            return false;
        }
        (0..u32::from(self.size.rows)).all(|y| {
            (0..self.size.cols).all(|x| {
                self.cell(x, y)
                    .is_some_and(|c| c == '\0' || c.is_whitespace())
            })
        })
    }

    pub(crate) fn screen_text(&self) -> Option<String> {
        let mut result = String::new();
        let mut long = Vec::new();
        for y in 0..u32::from(self.size.rows) {
            if y != 0 {
                result.push('\n');
            }
            let start = result.len();
            for x in 0..self.size.cols {
                let reference = self.grid_ref(x, y)?;
                let (mut cell, mut wide, mut written) = (0, 0i32, 0);
                let mut buf = [0u32; 8];
                // SAFETY: the grid reference borrows this unmodified terminal;
                // outputs have the header's exact types and capacities.
                unsafe {
                    if ghostty_grid_ref_cell(&reference, &mut cell) != SUCCESS
                        || ghostty_cell_get(cell, WIDE, ptr::from_mut(&mut wide).cast()) != SUCCESS
                    {
                        return None;
                    }
                    if matches!(wide, 2 | 3) {
                        continue;
                    }
                    let codepoints = match ghostty_grid_ref_graphemes(
                        &reference,
                        buf.as_mut_ptr(),
                        buf.len(),
                        &mut written,
                    ) {
                        SUCCESS => &buf[..written],
                        OUT_OF_SPACE => {
                            long.resize(written, 0);
                            if ghostty_grid_ref_graphemes(
                                &reference,
                                long.as_mut_ptr(),
                                long.len(),
                                &mut written,
                            ) != SUCCESS
                            {
                                return None;
                            }
                            &long[..written]
                        }
                        _ => return None,
                    };
                    if codepoints.is_empty() {
                        result.push(' ');
                    } else {
                        result.extend(
                            codepoints
                                .iter()
                                .map(|c| char::from_u32(*c).unwrap_or('\u{fffd}')),
                        );
                    }
                }
            }
            result.truncate(start + result[start..].trim_end().len());
        }
        Some(result)
    }

    pub(super) fn cell(&self, x: u16, y: u32) -> Option<char> {
        let reference = self.grid_ref(x, y)?;
        let mut cell = 0;
        let mut codepoint = 0u32;
        // SAFETY: the grid reference is live, and CODEPOINT (1) writes a u32.
        let ok = unsafe {
            ghostty_grid_ref_cell(&reference, &mut cell) == SUCCESS
                && ghostty_cell_get(cell, 1, ptr::from_mut(&mut codepoint).cast()) == SUCCESS
        };
        if ok { char::from_u32(codepoint) } else { None }
    }

    fn grid_ref(&self, x: u16, y: u32) -> Option<GridRef> {
        self.grid_ref_at(VIEWPORT, x, y)
    }

    fn grid_ref_at(&self, tag: c_int, x: u16, y: u32) -> Option<GridRef> {
        let mut value = PointValue { padding: [0; 2] };
        value.coordinate = Coordinate { x, y };
        let point = Point { tag, value };
        let mut reference = GridRef {
            node: ptr::null_mut(),
            x: 0,
            y: 0,
        };
        // SAFETY: output points to local storage; caller uses it before mutating the terminal.
        (unsafe { ghostty_terminal_grid_ref(self.handle.as_ptr(), point, &mut reference) }
            == SUCCESS)
            .then_some(reference)
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        drop(self.search.take());
        drop(self.gesture.take()); // Releases tracked refs while the terminal is live.
        // SAFETY: sole owner of the handle and stable callback allocation.
        // Destruction of the engine precedes reclaiming its userdata.
        unsafe {
            ghostty_terminal_free(self.handle.as_ptr());
            drop(Box::from_raw(self.receiver.as_ptr()));
        }
    }
}

#[cfg(test)]
mod memory;
#[cfg(test)]
mod tests;

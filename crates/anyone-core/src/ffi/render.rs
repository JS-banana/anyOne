use super::{AnyoneRuntime, AnyoneStatus, boundary, result_status, runtime};
use std::{mem, slice};

pub use crate::vt::{
    ANYONE_CELL_BOLD, ANYONE_CELL_FAINT, ANYONE_CELL_HIDDEN, ANYONE_CELL_ITALIC,
    ANYONE_CELL_OVERLINE, ANYONE_CELL_SELECTED, ANYONE_CELL_SPACER, ANYONE_CELL_STRIKE,
    ANYONE_CELL_UNDERLINE_MASK, ANYONE_CELL_UNDERLINE_SHIFT, ANYONE_CELL_WIDE, AnyoneFrame,
    AnyoneMissingGlyph, AnyoneRenderCell, AnyoneRenderCursor, AnyoneRenderResult,
    AnyoneTerminalTheme,
};

/// Original dark terminal defaults.
#[unsafe(no_mangle)]
pub extern "C" fn anyone_terminal_default_theme() -> AnyoneTerminalTheme {
    AnyoneTerminalTheme::default()
}

/// Queue a palette change for all live, pending and future terminals.
/// The IO worker updates defaults in order with spawn, attach and replay.
///
/// # Safety
/// Pass a live runtime or NULL. The colors are copied by value.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_runtime_set_theme(
    rt: *const AnyoneRuntime,
    theme: AnyoneTerminalTheme,
) -> AnyoneStatus {
    boundary(AnyoneStatus::AnyoneSystemError, || {
        // SAFETY: caller keeps the runtime live.
        result_status(unsafe { runtime(rt) }.and_then(|rt| rt.set_theme(theme)))
    })
}

/// Rebuild the runtime-wide glyph mapping. Returns the new generation, or 0
/// on invalid dimensions/error. Call once before the first render.
///
/// # Safety
/// Pass a live runtime or NULL. Serialize atlas resets, frame calls and glyph
/// uploads on the renderer's queue so every reported glyph is uploaded once.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_glyphs_reset(
    rt: *const AnyoneRuntime,
    slots_per_row: u16,
    slot_rows: u16,
) -> u64 {
    boundary(0, || {
        // SAFETY: caller keeps the runtime live.
        unsafe { runtime(rt) }.map_or(0, |rt| rt.reset_glyphs(slots_per_row, slot_rows))
    })
}

/// Requests a new copy of the cells on the next successful frame, even if
/// unchanged. Does not reset the shared atlas. Call on the render queue.
///
/// # Safety
/// Pass a live runtime or NULL; follow anyone_render_frame's serialization rules.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_session_request_frame_copy(
    rt: *const AnyoneRuntime,
    id: u64,
) -> AnyoneStatus {
    boundary(AnyoneStatus::AnyoneSystemError, || {
        // SAFETY: caller keeps the runtime live and issues this on its render queue.
        result_status(unsafe { runtime(rt) }.and_then(|rt| rt.request_frame_copy(id)))
    })
}

/// Call off the main thread. Only Drawn writes cells; BufferTooSmall supplies
/// the required dimensions in out. Unchanged during a synchronized-output
/// hold supplies dimensions only. AtlasFull requires an atlas reset and retry.
/// Invalid pointers or an uninitialized atlas return AnyoneRenderError.
///
/// # Safety
/// Pass a live runtime or NULL. out and cells are exclusive, aligned,
/// nonoverlapping writable storage; NULL cells is valid with zero capacity.
/// Consume borrowed glyphs before the next frame (any session on this runtime),
/// atlas reset or runtime free. Session close/release and asynchronous screen
/// replacement do not invalidate the published glyphs.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_render_frame(
    rt: *const AnyoneRuntime,
    id: u64,
    cells: *mut AnyoneRenderCell,
    capacity_bytes: usize,
    out: *mut AnyoneFrame,
) -> AnyoneRenderResult {
    use AnyoneRenderResult::AnyoneRenderError;
    boundary(AnyoneRenderError, || {
        if out.is_null() || !out.is_aligned() {
            return AnyoneRenderError;
        }
        // SAFETY: caller provides exclusive, writable output (possibly uninitialized).
        let out = unsafe {
            out.write(AnyoneFrame::default());
            &mut *out
        };
        // SAFETY: the ABI caller keeps a non-NULL runtime live for the call.
        let Ok(rt) = (unsafe { runtime(rt) }) else {
            return AnyoneRenderError;
        };
        if !cells.is_aligned() {
            return AnyoneRenderError;
        }
        let cells = if capacity_bytes == 0 {
            &mut []
        } else {
            if cells.is_null()
                || capacity_bytes > isize::MAX as usize
                || cells.addr().checked_add(capacity_bytes).is_none()
            {
                return AnyoneRenderError;
            }
            // SAFETY: caller provides these exclusive bytes, not necessarily initialized.
            unsafe {
                slice::from_raw_parts_mut(
                    cells.cast::<mem::MaybeUninit<AnyoneRenderCell>>(),
                    capacity_bytes / mem::size_of::<AnyoneRenderCell>(),
                )
            }
        };
        rt.render_frame(id, cells, out)
    })
}

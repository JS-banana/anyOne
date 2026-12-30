use super::{AnyoneRuntime, AnyoneStatus, AnyoneText, boundary, input, result_status, runtime};
use crate::io;
use anyoned::protocol::{Size, Uuid};
use std::ptr;

#[repr(C)]
pub struct AnyoneSpawnSpec {
    pub argv: *const AnyoneText,
    pub argc: usize,
    pub cwd: AnyoneText,
    pub cols: u16,
    pub rows: u16,
    pub cell_width_px: u16,
    pub cell_height_px: u16,
}

#[repr(C)]
pub struct AnyoneSpawnResult {
    /// Zero on failure.
    pub id: u64,
    pub status: AnyoneStatus,
    /// Static ASCII error code, or empty on success. Do not free.
    pub error: AnyoneText,
    /// Lowercase UUID v4 in ASCII, without a NUL terminator. Zeros on failure.
    pub uuid: [u8; 36],
}

impl AnyoneSpawnResult {
    fn failed(status: AnyoneStatus) -> Self {
        use AnyoneStatus::*;
        let code = match status {
            AnyoneOk => "",
            AnyoneInvalidArgument => "invalid_argument",
            AnyoneUnknownSession => "unknown_session",
            AnyoneQueueFull => "queue_full",
            AnyoneNotRunning => "not_running",
            AnyoneStopped => "runtime_stopped",
            AnyoneWouldBlock => "would_block",
            AnyoneSystemError => "system_error",
            AnyoneUnsafe => "unsafe_paste",
            AnyoneSelectionTooLarge => "selection_too_large",
            AnyoneDaemonIncompatible => "daemon_incompatible",
            AnyoneLaunchError => "daemon_startup",
            _ => "system_error", // Workspace statuses cannot arise from a debug session spawn.
        };
        Self {
            id: 0,
            status,
            error: AnyoneText::borrowed(code),
            uuid: [0; 36],
        }
    }
}

unsafe fn spawn(
    rt: *const AnyoneRuntime,
    spec: *const AnyoneSpawnSpec,
) -> Result<io::Spawned, io::Error> {
    if spec.is_null() || !spec.is_aligned() {
        return Err(io::Error::Invalid);
    }
    // SAFETY: the caller keeps spec and each byte range live for the call.
    unsafe {
        let spec = &*spec;
        let as_str = |text: AnyoneText| {
            let bytes = input(text.ptr, text.len)?;
            if bytes.contains(&0) {
                return Err(io::Error::Invalid);
            }
            std::str::from_utf8(bytes).map_err(|_| io::Error::Invalid)
        };
        let rt = runtime(rt)?;
        let argv = input(spec.argv, spec.argc)?
            .iter()
            .copied()
            .map(|arg| as_str(arg).map(Into::into))
            .collect::<Result<_, _>>()?;
        rt.spawn(io::Spawn {
            argv,
            cwd: as_str(spec.cwd)?.into(),
            size: Size {
                cols: spec.cols,
                rows: spec.rows,
                cell_w: spec.cell_width_px,
                cell_h: spec.cell_height_px,
            },
        })
    }
}

/// Blocking: call off the main thread. From a callback returns AnyoneWouldBlock.
/// argv[0] must be an absolute executable path; cwd an absolute directory.
/// Sessions start invisible. On failure id is zero and error is static.
///
/// # Safety
/// Pass a live runtime (or NULL). spec, argv and all nonempty UTF-8 ranges
/// must be readable until the function returns. NULL spec is rejected.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_session_spawn(
    rt: *const AnyoneRuntime,
    spec: *const AnyoneSpawnSpec,
) -> AnyoneSpawnResult {
    boundary(
        AnyoneSpawnResult::failed(AnyoneStatus::AnyoneSystemError),
        || {
            // SAFETY: FFI caller upholds the documented input lifetimes.
            match unsafe { spawn(rt, spec) } {
                Ok(result) => AnyoneSpawnResult {
                    id: result.id,
                    status: AnyoneStatus::AnyoneOk,
                    error: AnyoneText::borrowed(""),
                    uuid: result.uuid,
                },
                Err(error) => AnyoneSpawnResult::failed(error.into()),
            }
        },
    )
}

/// Attaches an existing daemon session without launching a daemon. Returns
/// after registration, not playback. The new session starts invisible.
/// On the main thread or from a callback returns AnyoneWouldBlock.
///
/// # Safety
/// Pass a live runtime or NULL, a readable UUID (36 ASCII bytes), and an
/// aligned, writable out_id (only written on success).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_session_attach(
    rt: *const AnyoneRuntime,
    uuid: AnyoneText,
    cols: u16,
    rows: u16,
    cell_width_px: u16,
    cell_height_px: u16,
    out_id: *mut u64,
) -> AnyoneStatus {
    boundary(AnyoneStatus::AnyoneSystemError, || {
        if out_id.is_null() || !out_id.is_aligned() {
            return AnyoneStatus::AnyoneInvalidArgument;
        }
        // SAFETY: the caller lends the runtime and UUID for this call.
        let result = unsafe { runtime(rt) }.and_then(|rt| {
            // SAFETY: FFI caller lends the UUID byte range.
            let uuid = unsafe { input(uuid.ptr, uuid.len) }?
                .try_into()
                .ok()
                .and_then(Uuid::new)
                .ok_or(io::Error::Invalid)?;
            rt.attach(
                uuid,
                Size {
                    cols,
                    rows,
                    cell_w: cell_width_px,
                    cell_h: cell_height_px,
                },
            )
        });
        result_status(result.map(|id| {
            // SAFETY: the caller provides exclusive writable out_id storage.
            unsafe { out_id.write(id) };
        }))
    })
}

/// Creates an invisible, read-only session without a child process. Copies
/// the bytes and waits for registration, not playback; call off the main
/// thread. The IO worker feeds up to 64 KiB per round, drops protocol replies,
/// and emits an exit-code-0 summary after the last byte. Returns 0 on failure.
///
/// # Safety
/// Pass a live runtime or NULL and readable bytes for any nonzero len.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_session_replay(
    rt: *const AnyoneRuntime,
    bytes: *const u8,
    len: usize,
    cols: u16,
    rows: u16,
    cell_width_px: u16,
    cell_height_px: u16,
) -> u64 {
    boundary(0, || {
        let size = Size {
            cols,
            rows,
            cell_w: cell_width_px,
            cell_h: cell_height_px,
        };
        // SAFETY: FFI caller owns the runtime and byte range for this call.
        unsafe { runtime(rt).and_then(|rt| rt.replay(input(bytes, len)?, size)) }.unwrap_or(0)
    })
}

/// Queues input (copies it before returning). The 8 MiB limit includes pending
/// commands and protocol replies. Does not wait for the PTY to consume input.
///
/// # Safety
/// Pass a live runtime (or NULL), and readable bytes for any nonzero len.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_session_write(
    rt: *const AnyoneRuntime,
    id: u64,
    bytes: *const u8,
    len: usize,
) -> AnyoneStatus {
    boundary(AnyoneStatus::AnyoneSystemError, || {
        // SAFETY: FFI caller owns the runtime and byte range for this call.
        result_status(unsafe { runtime(rt).and_then(|rt| rt.write(id, input(bytes, len)?)) })
    })
}

/// Queues a size update. Grid and cell dimensions must be nonzero; total pixel
/// width and height must each fit in uint16_t (Darwin winsize).
///
/// # Safety
/// Pass a live runtime or NULL.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_session_resize(
    rt: *const AnyoneRuntime,
    id: u64,
    cols: u16,
    rows: u16,
    cell_width_px: u16,
    cell_height_px: u16,
) -> AnyoneStatus {
    boundary(AnyoneStatus::AnyoneSystemError, || {
        let size = Size {
            cols,
            rows,
            cell_w: cell_width_px,
            cell_h: cell_height_px,
        };
        // SAFETY: FFI caller keeps the runtime live for the call.
        result_status(unsafe { runtime(rt).and_then(|rt| rt.resize(id, size)) })
    })
}

/// Queues a visibility update. Only visible sessions emit Dirty events.
///
/// # Safety
/// Pass a live runtime or NULL.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_session_set_visible(
    rt: *const AnyoneRuntime,
    id: u64,
    visible: bool,
) -> AnyoneStatus {
    boundary(AnyoneStatus::AnyoneSystemError, || {
        // SAFETY: FFI caller keeps the runtime live for the call.
        result_status(unsafe { runtime(rt).and_then(|rt| rt.visible(id, visible)) })
    })
}

/// Invalidates the ID and queues close. The IO thread may still emit an exit
/// summary while it closes the group and drains its last output.
///
/// # Safety
/// Pass a live runtime or NULL.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_session_close(rt: *const AnyoneRuntime, id: u64) -> AnyoneStatus {
    boundary(AnyoneStatus::AnyoneSystemError, || {
        // SAFETY: FFI caller keeps the runtime live for the call.
        result_status(unsafe { runtime(rt).and_then(|rt| rt.close(id)) })
    })
}

#[repr(C)]
pub struct AnyoneScreenText {
    pub status: AnyoneStatus,
    /// UTF-8 owned by Rust. Release this result with anyone_screen_text_free.
    pub text: AnyoneText,
    /// Rust allocation metadata. Preserve it unchanged for the release call.
    pub capacity: usize,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct AnyoneFindResult {
    pub status: AnyoneStatus,
    /// One-based first row of the visible hit, or zero when outside the viewport.
    pub viewport_row: u32,
    /// One-based rightmost hit column. Wrapped selections reach the right edge.
    pub viewport_column: u16,
    /// One-based index from newest to oldest. Zero means no selected match.
    pub index: usize,
    pub total: usize,
}

pub const ANYONE_FIND_FIRST: u32 = 0;
pub const ANYONE_FIND_OLDER: u32 = 1;
pub const ANYONE_FIND_NEWER: u32 = 2;
pub const ANYONE_FIND_REFRESH: u32 = 3;

/// Clear the selection and scroll to the live edge without writing to the PTY.
/// Call off the main thread, in order with other input, then request a frame.
///
/// # Safety
/// Pass a live runtime or NULL.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_session_scroll_to_bottom(
    rt: *const AnyoneRuntime,
    id: u64,
) -> AnyoneStatus {
    boundary(AnyoneStatus::AnyoneSystemError, || {
        // SAFETY: the caller keeps the runtime live for this operation.
        result_status(unsafe { runtime(rt) }.and_then(|rt| rt.scroll_to_bottom(id)))
    })
}

/// Search the active screen and its retained history. FIRST restarts,
/// OLDER/NEWER wrap, REFRESH updates counts without selecting or scrolling.
/// Empty text releases search state and leaves the current selection intact.
/// Serialize searches per session off the main thread, in input order.
/// The optional cancellation callback is synchronous. It must not reenter
/// the runtime. No callback or context is retained after this call.
///
/// # Safety
/// Pass a live runtime or NULL and at most 4096 readable UTF-8 bytes for the call.
/// Keep the callback and its context valid for the entire call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_session_find(
    rt: *const AnyoneRuntime,
    id: u64,
    text: AnyoneText,
    action: u32,
    context: *mut std::ffi::c_void,
    cancelled: Option<unsafe extern "C" fn(*mut std::ffi::c_void) -> bool>,
) -> AnyoneFindResult {
    let failed = |status| AnyoneFindResult {
        status,
        viewport_row: 0,
        viewport_column: 0,
        index: 0,
        total: 0,
    };
    boundary(failed(AnyoneStatus::AnyoneSystemError), || {
        if action > ANYONE_FIND_REFRESH || text.len > 4096 {
            return failed(AnyoneStatus::AnyoneInvalidArgument);
        }
        // SAFETY: the caller keeps the runtime and input live for this call.
        let (Ok(runtime), Ok(bytes)) =
            (unsafe { runtime(rt) }, unsafe { input(text.ptr, text.len) })
        else {
            return failed(AnyoneStatus::AnyoneInvalidArgument);
        };
        let Ok(needle) = std::str::from_utf8(bytes) else {
            return failed(AnyoneStatus::AnyoneInvalidArgument);
        };
        let cancelled = || {
            // SAFETY: callback and its context are borrowed for this call only.
            cancelled.is_some_and(|check| unsafe { check(context) })
        };
        match runtime.find(id, needle, action, cancelled) {
            Ok(hit) => {
                let (viewport_row, viewport_column) = hit.extent.unwrap_or_default();
                AnyoneFindResult {
                    status: AnyoneStatus::AnyoneOk,
                    viewport_row,
                    viewport_column,
                    index: hit.index,
                    total: hit.total,
                }
            }
            Err(error) => failed(error.into()),
        }
    })
}

/// Copies visible screen text under the session lock; no terminal I/O.
///
/// # Safety
/// Pass a live runtime or NULL.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_session_screen_text(
    rt: *const AnyoneRuntime,
    id: u64,
) -> AnyoneScreenText {
    // SAFETY: FFI caller keeps the runtime live for the call.
    owned_text(|| unsafe { runtime(rt).and_then(|rt| rt.screen_text(id)) })
}

/// Checks the scroll position and selection without copying text. Off the
/// main thread only, as this waits for earlier pointer and selection input.
///
/// # Safety
/// Pass a live runtime or NULL.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_session_at_live_edge_without_selection(
    rt: *const AnyoneRuntime,
    id: u64,
) -> bool {
    boundary(false, || {
        // SAFETY: the caller keeps the runtime live during this query.
        unsafe { runtime(rt) }
            .and_then(|rt| rt.at_live_edge_without_selection(id))
            .unwrap_or(false)
    })
}

/// Copies the current selection, or returns empty UTF-8 when nothing is
/// selected. Call off the main thread: waits for earlier mailbox commands,
/// then formats on the caller under the session lock. From an IO callback
/// only the current selection is read, without waiting on the mailbox.
/// Returns AnyoneSelectionTooLarge with empty text above 32 MiB.
/// Release this result with anyone_screen_text_free.
///
/// # Safety
/// Pass a live runtime or NULL.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_session_selection_text(
    rt: *const AnyoneRuntime,
    id: u64,
) -> AnyoneScreenText {
    // SAFETY: FFI caller keeps the runtime live for the call.
    owned_text(|| unsafe { runtime(rt).and_then(|rt| rt.selection_text(id)) })
}

fn owned_text(
    f: impl FnOnce() -> Result<String, io::Error> + std::panic::UnwindSafe,
) -> AnyoneScreenText {
    let empty = |status| AnyoneScreenText {
        status,
        text: AnyoneText {
            ptr: ptr::null(),
            len: 0,
        },
        capacity: 0,
    };
    boundary(empty(AnyoneStatus::AnyoneSystemError), || match f() {
        Ok(text) if text.is_empty() => empty(AnyoneStatus::AnyoneOk),
        Ok(text) => {
            let (ptr, len, capacity) = text.into_bytes().into_raw_parts();
            AnyoneScreenText {
                status: AnyoneStatus::AnyoneOk,
                text: AnyoneText { ptr, len },
                capacity,
            }
        }
        Err(error) => empty(error.into()),
    })
}

/// Frees a screen- or selection-text result, including empty and error results.
///
/// # Safety
/// Pass an unmodified result of either text API exactly once.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_screen_text_free(result: AnyoneScreenText) {
    boundary((), || {
        if !result.text.ptr.is_null() {
            // SAFETY: these are the unchanged pointer, length and capacity
            // transferred by Vec::into_raw_parts; this result is freed once.
            unsafe {
                drop(Vec::from_raw_parts(
                    result.text.ptr.cast_mut(),
                    result.text.len,
                    result.capacity,
                ))
            };
        }
    });
}

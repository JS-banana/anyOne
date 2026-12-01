//! C entry points used by the macOS shell. Environment values never cross the ABI.

use crate::{
    env, io, pty,
    vt::{
        Terminal,
        input::{KEY_TEXT_LIMIT, KeyEvent},
    },
};
use std::ffi::c_void;
use std::panic::{UnwindSafe, catch_unwind};
use std::path::Path;
use std::time::Duration;
use std::{mem, ptr, slice};

pub use crate::vt::{
    ANYONE_CELL_BOLD, ANYONE_CELL_FAINT, ANYONE_CELL_HIDDEN, ANYONE_CELL_ITALIC,
    ANYONE_CELL_OVERLINE, ANYONE_CELL_SELECTED, ANYONE_CELL_SPACER, ANYONE_CELL_STRIKE,
    ANYONE_CELL_UNDERLINE_MASK, ANYONE_CELL_UNDERLINE_SHIFT, ANYONE_CELL_WIDE, AnyoneFrame,
    AnyoneMissingGlyph, AnyoneRenderCell, AnyoneRenderCursor, AnyoneRenderResult,
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct AnyoneText {
    pub ptr: *const u8,
    pub len: usize,
}

impl AnyoneText {
    fn borrowed(text: &str) -> Self {
        Self {
            ptr: text.as_ptr(),
            len: text.len(),
        }
    }
}

pub const ANYONE_KEY_RELEASE: u32 = 0;
pub const ANYONE_KEY_PRESS: u32 = 1;
pub const ANYONE_KEY_REPEAT: u32 = 2;

/// Maximum size of an IME commit that may be copied on the main thread.
pub const ANYONE_IME_MAIN_LIMIT: usize = 4096;

pub const ANYONE_MOD_SHIFT: u16 = 1 << 0;
pub const ANYONE_MOD_CONTROL: u16 = 1 << 1;
pub const ANYONE_MOD_OPTION: u16 = 1 << 2;
pub const ANYONE_MOD_COMMAND: u16 = 1 << 3;
pub const ANYONE_MOD_CAPS_LOCK: u16 = 1 << 4;
/// Active Option side: right if set, left if clear. Ignored without Option.
pub const ANYONE_MOD_RIGHT_OPTION: u16 = 1 << 8;
const KEY_MODS: u16 = ANYONE_MOD_SHIFT
    | ANYONE_MOD_CONTROL
    | ANYONE_MOD_OPTION
    | ANYONE_MOD_COMMAND
    | ANYONE_MOD_CAPS_LOCK
    | ANYONE_MOD_RIGHT_OPTION;

#[repr(C)]
pub struct AnyoneKeyEvent {
    /// One of ANYONE_KEY_PRESS, ANYONE_KEY_REPEAT, ANYONE_KEY_RELEASE.
    pub action: u32,
    /// macOS virtual key code, independent of the keyboard layout.
    pub key_code: u16,
    /// Combination of ANYONE_MOD_* bits.
    pub modifiers: u16,
    /// Printable layout text before Ctrl/Option/Command transforms; empty for function keys.
    pub text: AnyoneText,
    /// Layout text without any modifiers, used for the unshifted Unicode code point.
    pub unmodified: AnyoneText,
    pub composing: bool,
}

#[repr(C)]
pub struct AnyoneSelfcheck {
    pub version: AnyoneText,
    pub vt_created: bool,
    /// The test byte was fed to the terminal (the C write API returns void).
    pub vt_written: bool,
    pub vt_readback_ok: bool,
}

#[repr(C)]
pub struct AnyoneAgent {
    pub kind: AnyoneText,
    pub found: bool,
    pub path: AnyoneText,
    /// Only meaningful for codex.
    pub node_ok: bool,
}

#[repr(C)]
pub struct AnyoneDetection {
    pub mode: AnyoneText,
    pub agents: *const AnyoneAgent,
    pub count: usize,
}

// The payload starts at offset zero. All pointers in it borrow this allocation
// or its owned strings, so a single drop suffices and Swift can copy then free.
#[repr(C)]
struct OwnedDetection {
    payload: AnyoneDetection,
    rows: [AnyoneAgent; env::AGENT_COUNT],
    paths: [Option<String>; env::AGENT_COUNT],
}

impl OwnedDetection {
    fn allocate(detection: env::Detection) -> *const AnyoneDetection {
        let paths = detection.agents.each_ref().map(|agent| {
            agent
                .path
                .as_deref()
                .map(Path::to_string_lossy)
                .map(|s| s.into_owned())
        });
        let rows = std::array::from_fn(|i| {
            let agent = &detection.agents[i];
            AnyoneAgent {
                kind: AnyoneText::borrowed(agent.kind),
                found: paths[i].is_some(),
                path: paths[i].as_deref().map_or(
                    AnyoneText {
                        ptr: ptr::null(),
                        len: 0,
                    },
                    AnyoneText::borrowed,
                ),
                node_ok: agent.node_ok,
            }
        });
        let owned = Box::into_raw(Box::new(Self {
            payload: AnyoneDetection {
                mode: AnyoneText::borrowed(detection.mode.arg()),
                agents: ptr::null(),
                count: rows.len(),
            },
            rows,
            paths,
        }));
        // SAFETY: initialize the row pointer from the final, pinned heap address.
        unsafe { (*owned).payload.agents = &raw const (*owned).rows as *const AnyoneAgent };
        owned.cast()
    }
}

fn boundary<T>(fallback: T, f: impl FnOnce() -> T + UnwindSafe) -> T {
    match catch_unwind(f) {
        Ok(result) => result,
        Err(payload) => {
            // A user-supplied panic payload may itself panic on drop.
            std::mem::forget(payload);
            fallback
        }
    }
}

/// Statically borrowed UTF-8; do not free.
#[unsafe(no_mangle)]
pub extern "C" fn anyone_version() -> AnyoneText {
    AnyoneText::borrowed(env!("CARGO_PKG_VERSION"))
}

/// Runs an in-memory VT round trip. The version string is statically borrowed.
#[unsafe(no_mangle)]
pub extern "C" fn anyone_selfcheck() -> AnyoneSelfcheck {
    let initial = || AnyoneSelfcheck {
        version: anyone_version(),
        vt_created: false,
        vt_written: false,
        vt_readback_ok: false,
    };
    boundary(initial(), || {
        let mut result = initial();
        if let Some(mut term) = Terminal::new(10, 2) {
            result.vt_created = true;
            term.write(b"A");
            result.vt_written = true;
            result.vt_readback_ok = term.cell(0, 0) == Some('A');
        }
        result
    })
}

/// Reads cache and probes paths. Call off the main thread.
/// NULL on a cache miss or failure. Free a non-NULL result with anyone_detection_free.
#[unsafe(no_mangle)]
pub extern "C" fn anyone_cached_detection() -> *const AnyoneDetection {
    boundary(ptr::null(), || {
        env::cached_detection().map_or(ptr::null(), OwnedDetection::allocate)
    })
}

/// Blocking: do not call on the main thread. A nonzero budget_ms caps the total
/// shell wait (used for offscreen snapshots); zero uses individual shell timeouts.
/// NULL on failure. Free a non-NULL result with anyone_detection_free.
#[unsafe(no_mangle)]
pub extern "C" fn anyone_refresh_detection(budget_ms: u32) -> *const AnyoneDetection {
    boundary(ptr::null(), || {
        let budget = (budget_ms != 0).then(|| Duration::from_millis(budget_ms.into()));
        env::refresh(budget).map_or(ptr::null(), OwnedDetection::allocate)
    })
}

/// Frees a returned detection including all borrowed rows and strings. NULL is OK.
///
/// # Safety
/// Pass NULL or a live pointer from anyone_cached_detection / anyone_refresh_detection exactly once.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_detection_free(detection: *const AnyoneDetection) {
    boundary((), || {
        if !detection.is_null() {
            // SAFETY: owned by Box::into_raw with the payload at offset zero.
            unsafe { drop(Box::from_raw(detection.cast_mut().cast::<OwnedDetection>())) };
        }
    });
}

/// Opaque runtime. Only use a live handle returned by anyone_runtime_new.
pub struct AnyoneRuntime(io::Runtime);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum AnyoneStatus {
    AnyoneOk = 0,
    AnyoneInvalidArgument = 1,
    AnyoneUnknownSession = 2,
    AnyoneQueueFull = 3,
    AnyoneNotRunning = 4,
    AnyoneStopped = 5,
    AnyoneWouldBlock = 6,
    AnyoneSystemError = 7,
    AnyoneUnsafe = 8,
}

impl From<io::Error> for AnyoneStatus {
    fn from(error: io::Error) -> Self {
        use io::Error::*;
        match error {
            Invalid => Self::AnyoneInvalidArgument,
            Unknown => Self::AnyoneUnknownSession,
            QueueFull => Self::AnyoneQueueFull,
            NotRunning => Self::AnyoneNotRunning,
            Stopped => Self::AnyoneStopped,
            WouldBlock => Self::AnyoneWouldBlock,
            System => Self::AnyoneSystemError,
            Unsafe => Self::AnyoneUnsafe,
        }
    }
}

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
        };
        Self {
            id: 0,
            status,
            error: AnyoneText::borrowed(code),
            uuid: [0; 36],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum AnyoneEventKind {
    AnyoneDirty = 1,
    AnyoneSummary = 2,
    AnyoneRuntimeFailed = 3,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum AnyoneExitKind {
    AnyoneNoExit = 0,
    AnyoneExitCode = 1,
    AnyoneExitSignal = 2,
    AnyoneExitUnknown = 3,
}

#[repr(C)]
pub struct AnyoneEvent {
    pub kind: AnyoneEventKind,
    /// Zero for a runtime-wide failure; otherwise the session ID.
    pub id: u64,
    /// Only Summary fields follow. All texts are borrowed for this callback.
    pub has_program_status: bool,
    /// 0 idle, 1 working, 2 done, 3 blocked, 4 error (when status is present).
    pub program_state: u32,
    /// 0 none, 1 permission, 2 question, 3 auth.
    pub program_kind: u32,
    /// -1 if absent, otherwise percentage (0–100).
    pub progress: i8,
    pub app: AnyoneText,
    pub message: AnyoneText,
    pub title: AnyoneText,
    pub bells: u32,
    pub has_notification: bool,
    pub notification_title: AnyoneText,
    pub notification_body: AnyoneText,
    pub has_clipboard: bool,
    pub clipboard: AnyoneText,
    pub exit_kind: AnyoneExitKind,
    /// An exit code or signal number, according to exit_kind.
    pub exit_value: i32,
    /// Cumulative diagnostic counters and flag.
    pub dropped_replies: u64,
    pub ignored_status: u64,
    pub dropped_clipboard: u64,
    pub vt_callback_panicked: bool,
    /// The session's transport failed and the core closed it. Exit still
    /// describes the reaped process, when available.
    pub io_error: bool,
}

type EventCallback = unsafe extern "C" fn(ctx: *mut c_void, event: *const AnyoneEvent);

struct ForeignCallback {
    function: Option<EventCallback>,
    ctx: *mut c_void,
}

// SAFETY: runtime_new requires ctx to remain valid for the worker thread
// through runtime_free. No Rust code dereferences the pointer.
unsafe impl Send for ForeignCallback {}

impl ForeignCallback {
    fn emit(&self, id: u64, event: io::Event<'_>) {
        let Some(function) = self.function else {
            return;
        };
        let empty = AnyoneText::borrowed("");
        let mut payload = AnyoneEvent {
            kind: match event {
                io::Event::Dirty => AnyoneEventKind::AnyoneDirty,
                io::Event::Summary(_) => AnyoneEventKind::AnyoneSummary,
                io::Event::RuntimeFailed => AnyoneEventKind::AnyoneRuntimeFailed,
            },
            id,
            has_program_status: false,
            program_state: 0,
            program_kind: 0,
            progress: -1,
            app: empty,
            message: empty,
            title: empty,
            bells: 0,
            has_notification: false,
            notification_title: empty,
            notification_body: empty,
            has_clipboard: false,
            clipboard: empty,
            exit_kind: AnyoneExitKind::AnyoneNoExit,
            exit_value: 0,
            dropped_replies: 0,
            ignored_status: 0,
            dropped_clipboard: 0,
            vt_callback_panicked: false,
            io_error: false,
        };
        if let io::Event::Summary(summary) = event {
            if let Some(status) = &summary.status {
                payload.has_program_status = true;
                payload.program_state = status.state;
                payload.program_kind = status.kind;
                payload.progress = status.progress;
                payload.app = AnyoneText::borrowed(&status.app);
                payload.message = AnyoneText::borrowed(&status.message);
            }
            payload.title = AnyoneText::borrowed(&summary.title);
            payload.bells = summary.bells;
            if let Some(notification) = &summary.notification {
                payload.has_notification = true;
                payload.notification_title = AnyoneText::borrowed(&notification.title);
                payload.notification_body = AnyoneText::borrowed(&notification.body);
            }
            if let Some(clipboard) = &summary.clipboard {
                payload.has_clipboard = true;
                payload.clipboard = AnyoneText::borrowed(clipboard);
            }
            (payload.exit_kind, payload.exit_value) = match summary.exit {
                None => (AnyoneExitKind::AnyoneNoExit, 0),
                Some(pty::Exit::Code(code)) => (AnyoneExitKind::AnyoneExitCode, code),
                Some(pty::Exit::Signal(sig)) => (AnyoneExitKind::AnyoneExitSignal, sig),
                Some(pty::Exit::Unknown) => (AnyoneExitKind::AnyoneExitUnknown, 0),
            };
            payload.dropped_replies = summary.dropped_replies;
            payload.ignored_status = summary.ignored_status;
            payload.dropped_clipboard = summary.dropped_clipboard;
            payload.vt_callback_panicked = summary.callback_panicked;
            payload.io_error = summary.io_error;
        }
        // SAFETY: caller provided the callback/context and each event borrow
        // (including strings) lives for the duration of this synchronous call.
        unsafe { function(self.ctx, &payload) };
    }
}

/// Creates a worker and returns an owned handle, or NULL on failure. A NULL
/// callback is allowed. Callbacks run on the IO thread; copy all data before
/// returning. A callback must not block waiting for that thread or unwind.
///
/// # Safety
/// The callback and its context must be valid on the IO thread until free returns.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_runtime_new(
    callback: Option<unsafe extern "C" fn(ctx: *mut c_void, event: *const AnyoneEvent)>,
    ctx: *mut c_void,
) -> *mut AnyoneRuntime {
    boundary(ptr::null_mut(), || {
        let cb = ForeignCallback {
            function: callback,
            ctx,
        };
        io::Runtime::new(Box::new(move |id, event| cb.emit(id, event)))
            .map_or(ptr::null_mut(), |runtime| {
                Box::into_raw(Box::new(AnyoneRuntime(runtime)))
            })
    })
}

/// Blocks while closing sessions and joining the IO thread. Do not call on
/// the main thread. From a callback returns AnyoneWouldBlock without freeing.
/// NULL is a no-op. Otherwise consumes the handle even on worker failure.
///
/// # Safety
/// Pass NULL or a live handle from anyone_runtime_new exactly once (except
/// AnyoneWouldBlock). Exclude concurrent calls from outside the IO thread.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_runtime_free(rt: *mut AnyoneRuntime) -> AnyoneStatus {
    boundary(AnyoneStatus::AnyoneSystemError, || {
        if !rt.is_aligned() {
            return AnyoneStatus::AnyoneInvalidArgument;
        }
        // SAFETY: borrow until the IO thread (including callbacks) has joined.
        let Some(runtime) = (unsafe { rt.as_ref() }) else {
            return AnyoneStatus::AnyoneOk;
        };
        let status = result_status(runtime.0.shutdown());
        if status != AnyoneStatus::AnyoneWouldBlock {
            // SAFETY: caller transferred the allocation and worker is joined.
            unsafe { drop(Box::from_raw(rt)) };
        }
        status
    })
}

fn result_status(result: Result<(), io::Error>) -> AnyoneStatus {
    result.map_or_else(Into::into, |_| AnyoneStatus::AnyoneOk)
}

unsafe fn runtime<'a>(rt: *const AnyoneRuntime) -> Result<&'a io::Runtime, io::Error> {
    if rt.is_null() || !rt.is_aligned() {
        return Err(io::Error::Invalid);
    }
    // SAFETY: the FFI caller keeps the runtime live for the operation.
    Ok(unsafe { &(*rt).0 })
}

unsafe fn input<'a, T>(ptr: *const T, len: usize) -> Result<&'a [T], io::Error> {
    if len == 0 {
        return Ok(&[]);
    }
    let bytes = len
        .checked_mul(mem::size_of::<T>())
        .filter(|&n| n <= isize::MAX as usize);
    if ptr.is_null() || !ptr.is_aligned() || bytes.and_then(|n| ptr.addr().checked_add(n)).is_none()
    {
        return Err(io::Error::Invalid);
    }
    // SAFETY: caller provides initialized, readable storage for this borrow.
    Ok(unsafe { slice::from_raw_parts(ptr, len) })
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
            size: pty::Size {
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
        let size = pty::Size {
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

/// Queues a key for encoding on the IO thread using its current VT modes.
/// Copies input before returning. Each text range is limited to 64 bytes.
/// Success means queued; a key can produce no bytes (e.g. legacy release).
///
/// # Safety
/// Pass a live runtime or NULL. key and both nonempty text ranges must be
/// readable for the call. NULL key is rejected.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_session_key(
    rt: *const AnyoneRuntime,
    id: u64,
    key: *const AnyoneKeyEvent,
) -> AnyoneStatus {
    boundary(AnyoneStatus::AnyoneSystemError, || {
        result_status((|| {
            if key.is_null() || !key.is_aligned() {
                return Err(io::Error::Invalid);
            }
            // SAFETY: the FFI caller owns the runtime, key and byte ranges for this call.
            let (rt, key) = unsafe { (runtime(rt)?, &*key) };
            if key.action > ANYONE_KEY_REPEAT
                || key.modifiers & !KEY_MODS != 0
                || key.text.len > KEY_TEXT_LIMIT
                || key.unmodified.len > KEY_TEXT_LIMIT
            {
                return Err(io::Error::Invalid);
            }
            // SAFETY: the documented key text ranges outlive this call.
            let (text, unmodified) = unsafe { (utf8(key.text)?, utf8(key.unmodified)?) };
            rt.key(
                id,
                KeyEvent {
                    action: key.action,
                    key_code: key.key_code,
                    modifiers: key.modifiers,
                    text: text.to_owned(),
                    unmodified: unmodified.to_owned(),
                    composing: key.composing,
                },
            )
        })())
    })
}

unsafe fn utf8<'a>(text: AnyoneText) -> Result<&'a str, io::Error> {
    // SAFETY: caller guarantees the byte range is readable for the borrow.
    std::str::from_utf8(unsafe { input(text.ptr, text.len)? }).map_err(|_| io::Error::Invalid)
}

/// Queues IME-committed UTF-8, without a physical key. Copies before returning.
/// On the main thread, commits larger than ANYONE_IME_MAIN_LIMIT return
/// AnyoneWouldBlock. From other threads they share the 8 MiB write limit.
///
/// # Safety
/// Pass a live runtime or NULL and a readable range for nonempty text.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_session_text(
    rt: *const AnyoneRuntime,
    id: u64,
    text: AnyoneText,
) -> AnyoneStatus {
    boundary(AnyoneStatus::AnyoneSystemError, || {
        if text.len > io::WRITE_LIMIT {
            return AnyoneStatus::AnyoneQueueFull;
        }
        // SAFETY: pthread_main_np only queries the calling thread.
        if text.len > ANYONE_IME_MAIN_LIMIT && unsafe { libc::pthread_main_np() } != 0 {
            return AnyoneStatus::AnyoneWouldBlock;
        }
        // SAFETY: caller owns the handle and byte range for this call.
        result_status(unsafe { runtime(rt).and_then(|rt| rt.text(id, utf8(text)?.to_owned())) })
    })
}

/// Queues a focus change. The IO thread only reports it in DEC mode 1004.
///
/// # Safety
/// Pass a live runtime or NULL.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_session_focus(
    rt: *const AnyoneRuntime,
    id: u64,
    focused: bool,
) -> AnyoneStatus {
    boundary(AnyoneStatus::AnyoneSystemError, || {
        // SAFETY: caller keeps the runtime live for this call.
        result_status(unsafe { runtime(rt).and_then(|rt| rt.focus(id, focused)) })
    })
}

/// Blocking: do not call on the main thread. From an IO callback returns
/// AnyoneWouldBlock. Waits for encoding and queueing, not PTY consumption.
/// Uses the terminal's bracketed paste mode and requires confirmation for ESC.
/// AnyoneUnsafe means nothing was queued; set allow_unsafe only to retry the
/// same payload after confirmation.
/// The write limit is 8 MiB including framing and already pending writes.
///
/// # Safety
/// Pass a live runtime or NULL and a readable range for nonempty UTF-8 text.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_session_paste(
    rt: *const AnyoneRuntime,
    id: u64,
    text: AnyoneText,
    allow_unsafe: bool,
) -> AnyoneStatus {
    boundary(AnyoneStatus::AnyoneSystemError, || {
        if text.len > io::PASTE_TEXT_LIMIT {
            return AnyoneStatus::AnyoneQueueFull;
        }
        // SAFETY: caller owns the handle and byte range for this call.
        result_status(unsafe {
            runtime(rt).and_then(|rt| rt.paste(id, utf8(text)?.to_owned(), allow_unsafe))
        })
    })
}

unsafe fn paste_paths(
    rt: *const AnyoneRuntime,
    id: u64,
    paths: *const AnyoneText,
    count: usize,
    allow_unsafe: bool,
) -> AnyoneStatus {
    boundary(AnyoneStatus::AnyoneSystemError, || {
        result_status((|| {
            // SAFETY: caller owns the handle, array and byte ranges for this call.
            let (rt, paths) = unsafe { (runtime(rt)?, input(paths, count)?) };
            let mut quoted = String::new();
            for &path in paths {
                if path.len > io::PASTE_TEXT_LIMIT - quoted.len() {
                    return Err(io::Error::QueueFull);
                }
                let path = unsafe { utf8(path)? };
                if path.is_empty() || path.contains('\0') {
                    return Err(io::Error::Invalid);
                }
                let bare = path
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"_./-".contains(&c));
                let dot_slash = path.starts_with('-');
                let size = path.len()
                    + if bare {
                        0
                    } else {
                        2 + 3 * path.matches('\'').count()
                    }
                    + 2 * usize::from(dot_slash)
                    + usize::from(!quoted.is_empty());
                if size > io::PASTE_TEXT_LIMIT - quoted.len() {
                    return Err(io::Error::QueueFull);
                }
                if !quoted.is_empty() {
                    quoted.push(' ');
                }
                if !bare {
                    quoted.push('\'');
                }
                if dot_slash {
                    quoted.push_str("./");
                }
                if bare {
                    quoted.push_str(path);
                } else {
                    let mut segments = path.split('\'');
                    quoted.push_str(segments.next().unwrap());
                    for segment in segments {
                        quoted.push_str("'\\''");
                        quoted.push_str(segment);
                    }
                    quoted.push('\'');
                }
            }
            rt.paste(id, quoted, allow_unsafe)
        })())
    })
}

/// Blocking: do not call on the main thread. Like anyone_session_paste with
/// allow_unsafe=false, but first joins POSIX shell arguments with single spaces.
/// Paths starting with '-' are prefixed with './'. ASCII letters, digits and
/// '_./-' can go unquoted; otherwise single-quote and escape embedded quotes.
/// Rejects empty paths and NUL. Does not open or resolve paths.
///
/// # Safety
/// Pass a live runtime or NULL, a readable array of count AnyoneText entries
/// and readable UTF-8 byte ranges for each nonempty entry.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_session_paste_paths(
    rt: *const AnyoneRuntime,
    id: u64,
    paths: *const AnyoneText,
    count: usize,
) -> AnyoneStatus {
    // SAFETY: same caller contract as the shared implementation.
    unsafe { paste_paths(rt, id, paths, count, false) }
}

/// Blocking: do not call on the main thread. Same as anyone_session_paste_paths,
/// but only for retrying the same paths after AnyoneUnsafe and user confirmation.
///
/// # Safety
/// Same as anyone_session_paste_paths.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_session_paste_paths_confirmed(
    rt: *const AnyoneRuntime,
    id: u64,
    paths: *const AnyoneText,
    count: usize,
) -> AnyoneStatus {
    // SAFETY: same caller contract as the shared implementation.
    unsafe { paste_paths(rt, id, paths, count, true) }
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
        let size = pty::Size {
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
    let empty = |status| AnyoneScreenText {
        status,
        text: AnyoneText {
            ptr: ptr::null(),
            len: 0,
        },
    };
    boundary(empty(AnyoneStatus::AnyoneSystemError), || {
        // SAFETY: FFI caller keeps the runtime live for the call.
        match unsafe { runtime(rt).and_then(|rt| rt.screen_text(id)) } {
            Ok(text) if text.is_empty() => empty(AnyoneStatus::AnyoneOk),
            Ok(text) => {
                let bytes = text.into_bytes().into_boxed_slice();
                let len = bytes.len();
                let ptr = Box::into_raw(bytes).cast::<u8>();
                AnyoneScreenText {
                    status: AnyoneStatus::AnyoneOk,
                    text: AnyoneText { ptr, len },
                }
            }
            Err(error) => empty(error.into()),
        }
    })
}

/// Frees a screen-text result, including empty and error results.
///
/// # Safety
/// Pass the unmodified result of anyone_session_screen_text exactly once.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_screen_text_free(result: AnyoneScreenText) {
    boundary((), || {
        if !result.text.ptr.is_null() {
            let bytes = ptr::slice_from_raw_parts_mut(result.text.ptr.cast_mut(), result.text.len);
            // SAFETY: this is the original pointer and length of a boxed slice.
            unsafe { drop(Box::from_raw(bytes)) };
        }
    });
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

/// Call off the main thread. Only Drawn writes cells; BufferTooSmall supplies
/// the required dimensions in out. Unchanged during a synchronized-output
/// hold supplies dimensions only. AtlasFull requires an atlas reset and retry.
/// Invalid pointers or an uninitialized atlas return AnyoneRenderError.
///
/// # Safety
/// Pass a live runtime or NULL. out and cells are exclusive, aligned,
/// nonoverlapping writable storage; NULL cells is valid with zero capacity.
/// Consume borrowed glyphs on the render queue before the next frame, atlas
/// reset, explicit session close, or runtime free.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selfcheck_through_abi() {
        let result = anyone_selfcheck();
        assert!(result.vt_created && result.vt_written && result.vt_readback_ok);
        // SAFETY: version is static UTF-8.
        assert_eq!(
            unsafe { std::slice::from_raw_parts(result.version.ptr, result.version.len) },
            env!("CARGO_PKG_VERSION").as_bytes()
        );
    }

    #[test]
    #[ignore = "PTY echo latency; set ANYONE_HOME to an empty /tmp test directory"]
    fn bench_key_to_dirty() {
        let home = std::fs::canonicalize(std::env::var_os("ANYONE_HOME").unwrap()).unwrap();
        assert!(home.starts_with("/private/tmp") && home != Path::new("/private/tmp"));
        assert!(home.read_dir().unwrap().next().is_none());

        // Keep the original back-to-back measurement and also measure keys
        // spaced far enough apart for the 4 ms Dirty interval to have elapsed.
        measure_key_to_dirty(&home, Duration::ZERO);
        measure_key_to_dirty(&home, Duration::from_millis(10));
    }

    fn measure_key_to_dirty(home: &Path, idle: Duration) {
        let (send, recv) = std::sync::mpsc::channel();
        let rt = AnyoneRuntime(
            io::Runtime::new(Box::new(move |_, event| {
                let ready = matches!(event, io::Event::Summary(s) if s.title == "echo-ready");
                if ready || matches!(event, io::Event::Dirty) {
                    let _ = send.send((ready, std::time::Instant::now()));
                }
            }))
            .unwrap(),
        );
        let id = rt.0.spawn(io::Spawn {
            argv: ["/bin/sh", "-c", r#"/bin/stty raw -echo || exit 2; printf '\033]2;echo-ready\007'; exec /bin/cat"#]
                .map(Into::into).into(),
            cwd: home.to_owned(),
            size: pty::Size { cols: 220, rows: 2, cell_w: 8, cell_h: 16 },
        }).unwrap().id;
        let timeout = Duration::from_secs(3);
        assert!(recv.recv_timeout(timeout).unwrap().0);
        rt.0.visible(id, true).unwrap();
        assert!(!recv.recv_timeout(timeout).unwrap().0); // discard initial visibility wake

        let key = AnyoneKeyEvent {
            action: ANYONE_KEY_PRESS,
            key_code: 0,
            modifiers: 0,
            text: AnyoneText::borrowed("a"),
            unmodified: AnyoneText::borrowed("a"),
            composing: false,
        };
        let mut samples = Vec::with_capacity(200);
        for count in 1..=200 {
            if !idle.is_zero() {
                std::thread::sleep(idle);
            }
            let start = std::time::Instant::now();
            assert_eq!(
                unsafe { anyone_session_key(&rt, id, &key) },
                AnyoneStatus::AnyoneOk
            );
            let (ready, dirty) = recv.recv_timeout(timeout).unwrap();
            assert!(!ready);
            samples.push(dirty.duration_since(start));
            // Outside the timed interval: require each Dirty to include the
            // matching echo, rather than counting unrelated initial wakes.
            let screen = rt.0.screen_text(id).unwrap();
            assert_eq!(screen.lines().next().unwrap(), "a".repeat(count));
        }
        samples.sort_unstable();
        let ms = |percent: usize| {
            samples[(samples.len() * percent).div_ceil(100) - 1].as_secs_f64() * 1e3
        };
        println!(
            "key FFI → cat echo Dirty ({} samples, idle={} ms): P50={:.3} ms, P95={:.3} ms",
            samples.len(),
            idle.as_millis(),
            ms(50),
            ms(95)
        );
    }

    #[test]
    fn detection_allocation_round_trip() {
        let detection = env::Detection {
            mode: env::Mode::Login,
            agents: ["claude", "codex", "agy", "pi"].map(|kind| env::Agent {
                kind,
                path: (kind == "claude").then(|| "/tmp/测试/claude".into()),
                node_ok: false,
            }),
        };
        let result = OwnedDetection::allocate(detection);
        // SAFETY: result and all its borrows are live until we call the paired free.
        unsafe {
            let rows = std::slice::from_raw_parts((*result).agents, (*result).count);
            assert_eq!(rows.len(), 4);
            assert!(rows[0].found);
            assert_eq!(
                std::slice::from_raw_parts(rows[0].path.ptr, rows[0].path.len),
                "/tmp/测试/claude".as_bytes()
            );
            assert!(!rows[1].found && rows[1].path.ptr.is_null());
            anyone_detection_free(result);
            anyone_detection_free(ptr::null());
        }
    }
}

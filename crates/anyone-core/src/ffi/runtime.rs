use super::{AnyoneStatus, AnyoneText, boundary, result_status, runtime};
use crate::io;
use anyoned::protocol::{self, Exit};
use std::{ffi::c_void, ptr, sync::Arc};

/// Opaque runtime, owned from anyone_runtime_new or borrowed from a workspace.
pub struct AnyoneRuntime(pub(super) Arc<io::Runtime>, bool);

impl AnyoneRuntime {
    pub(super) fn borrowed(runtime: Arc<io::Runtime>) -> Self {
        Self(runtime, false)
    }

    pub(crate) fn owned(runtime: io::Runtime) -> Self {
        Self(Arc::new(runtime), true)
    }

    #[cfg(test)]
    pub(crate) fn from_test_runtime(runtime: io::Runtime) -> Self {
        Self::owned(runtime)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum AnyoneEventKind {
    AnyoneDirty = 1,
    AnyoneSummary = 2,
    AnyoneRuntimeFailed = 3,
    AnyoneMouseMode = 4,
    AnyoneDaemonVersionMismatch = 5,
    AnyoneSessions = 6,
    AnyoneDetached = 7,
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
pub struct AnyoneSessionInfo {
    /// Lowercase ASCII UUID; not NUL terminated.
    pub uuid: [u8; 36],
    pub pid: i32,
    pub cols: u16,
    pub rows: u16,
    pub head: u64,
    pub tail: u64,
    pub exit_kind: AnyoneExitKind,
    pub exit_value: i32,
    pub group_alive: bool,
}

fn exit_fields(exit: Option<Exit>) -> (AnyoneExitKind, i32) {
    match exit {
        None => (AnyoneExitKind::AnyoneNoExit, 0),
        Some(Exit::Code(code)) => (AnyoneExitKind::AnyoneExitCode, code),
        Some(Exit::Signal(sig)) => (AnyoneExitKind::AnyoneExitSignal, sig),
        Some(Exit::Unknown) => (AnyoneExitKind::AnyoneExitUnknown, 0),
    }
}

impl From<&protocol::Session> for AnyoneSessionInfo {
    fn from(session: &protocol::Session) -> Self {
        let (exit_kind, exit_value) = exit_fields(session.exit);
        Self {
            uuid: *session.uuid.as_bytes(),
            pid: session.pid,
            cols: session.size.cols,
            rows: session.size.rows,
            head: session.head,
            tail: session.tail,
            exit_kind,
            exit_value,
            group_alive: session.group_alive,
        }
    }
}

#[repr(C)]
pub struct AnyoneEvent {
    pub kind: AnyoneEventKind,
    /// Zero for a runtime-wide event; otherwise the session ID.
    pub id: u64,
    /// Summary fields (through io_error). Texts are borrowed for this callback.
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
    /// The session's transport failed; its last screen remains available.
    pub io_error: bool,
    /// A user write was rejected since the previous summary. No input bytes are exposed.
    pub input_rejected: bool,
    /// Only for AnyoneMouseMode: button reporting is active.
    pub mouse_reporting: bool,
    /// Only for AnyoneMouseMode: also track motion without a pressed button.
    pub mouse_motion: bool,
    /// Only for AnyoneSessions: status and array borrowed during the callback.
    pub sessions_status: AnyoneStatus,
    pub sessions: *const AnyoneSessionInfo,
    pub sessions_count: usize,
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
        with_io_event(id, event, |payload| {
            // SAFETY: caller keeps the callback and ctx alive on the IO thread.
            unsafe { function(self.ctx, payload) };
        });
    }
}

pub(super) fn with_io_event(id: u64, event: io::Event<'_>, emit: impl FnOnce(&AnyoneEvent)) {
    let empty = AnyoneText::borrowed("");
    let mut payload = AnyoneEvent {
        kind: match event {
            io::Event::Dirty => AnyoneEventKind::AnyoneDirty,
            io::Event::MouseMode(_) => AnyoneEventKind::AnyoneMouseMode,
            io::Event::Summary(_) => AnyoneEventKind::AnyoneSummary,
            io::Event::RuntimeFailed => AnyoneEventKind::AnyoneRuntimeFailed,
            io::Event::DaemonIncompatible => AnyoneEventKind::AnyoneDaemonVersionMismatch,
            io::Event::Sessions(_) => AnyoneEventKind::AnyoneSessions,
            io::Event::Detached => AnyoneEventKind::AnyoneDetached,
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
        input_rejected: false,
        mouse_reporting: false,
        mouse_motion: false,
        sessions_status: AnyoneStatus::AnyoneOk,
        sessions: ptr::null(),
        sessions_count: 0,
    };
    let sessions;
    if let io::Event::Sessions(result) = &event {
        match result {
            Ok(items) if !items.is_empty() => {
                sessions = items
                    .iter()
                    .map(AnyoneSessionInfo::from)
                    .collect::<Vec<_>>();
                payload.sessions = sessions.as_ptr();
                payload.sessions_count = sessions.len();
            }
            Ok(_) => (),
            Err(error) => payload.sessions_status = error.clone().into(),
        }
    }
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
        if let Some(last) = summary.notifications.last() {
            let notification = &last.note;
            payload.has_notification = true;
            payload.notification_title = AnyoneText::borrowed(&notification.title);
            payload.notification_body = AnyoneText::borrowed(&notification.body);
        }
        if let Some(clipboard) = &summary.clipboard {
            payload.has_clipboard = true;
            payload.clipboard = AnyoneText::borrowed(clipboard);
        }
        (payload.exit_kind, payload.exit_value) = exit_fields(summary.exit);
        payload.dropped_replies = summary.dropped_replies;
        payload.ignored_status = summary.ignored_status;
        payload.dropped_clipboard = summary.dropped_clipboard;
        payload.vt_callback_panicked = summary.callback_panicked;
        payload.io_error = summary.io_error;
        payload.input_rejected = summary.input_rejected;
    }
    if let io::Event::MouseMode(mode) = event {
        payload.mouse_reporting = mode.reporting;
        payload.mouse_motion = mode.motion;
    }
    emit(&payload);
}

#[test]
fn input_rejection_is_an_attachment_local_flag() {
    let summary = io::Summary {
        input_rejected: true,
        ..Default::default()
    };
    with_io_event(42, io::Event::Summary(&summary), |event| {
        assert_eq!(event.kind, AnyoneEventKind::AnyoneSummary);
        assert_eq!(event.id, 42);
        assert!(event.input_rejected);
        assert_eq!(event.message.len, 0);
        assert!(!event.io_error);
    });
}

/// Creates a worker and returns an owned handle, or NULL on failure. A NULL
/// callback is allowed. Callbacks run on the IO thread; copy all data before
/// returning. A callback must not block waiting for that thread or unwind.
/// A nonempty daemon path is absolute UTF-8; an empty path permits replay
/// and connecting to an existing daemon, but disables launching one.
///
/// # Safety
/// The callback and its context must be valid on the IO thread until free returns.
/// When daemon_path_len is nonzero, daemon_path must be readable for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_runtime_new(
    callback: Option<unsafe extern "C" fn(ctx: *mut c_void, event: *const AnyoneEvent)>,
    ctx: *mut c_void,
    daemon_path: *const u8,
    daemon_path_len: usize,
) -> *mut AnyoneRuntime {
    // SAFETY: forward the caller's borrowed text and callback context.
    unsafe {
        anyone_runtime_new_at(
            AnyoneText::borrowed(""),
            AnyoneText {
                ptr: daemon_path,
                len: daemon_path_len,
            },
            callback,
            ctx,
        )
    }
}

/// Like anyone_runtime_new, with an explicit run directory. Empty home uses
/// ANYONE_HOME/~/.anyone; a nonempty home must be an absolute UTF-8 path.
///
/// # Safety
/// The text ranges must be readable for the call, and callback/context must
/// remain valid on the worker until anyone_runtime_free returns.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_runtime_new_at(
    home: AnyoneText,
    daemon_path: AnyoneText,
    callback: Option<unsafe extern "C" fn(ctx: *mut c_void, event: *const AnyoneEvent)>,
    ctx: *mut c_void,
) -> *mut AnyoneRuntime {
    boundary(ptr::null_mut(), || {
        // SAFETY: caller lends both UTF-8 ranges for this invocation only.
        let Ok((home, executable)) = (unsafe { super::workspace::paths(home, daemon_path) }) else {
            return ptr::null_mut();
        };
        let cb = ForeignCallback {
            function: callback,
            ctx,
        };
        io::Runtime::start(
            Box::new(move |id, event| cb.emit(id, event)),
            executable,
            home,
        )
        .map_or(ptr::null_mut(), |runtime| {
            Box::into_raw(Box::new(AnyoneRuntime::owned(runtime)))
        })
    })
}

/// Queues a list request. Results arrive in AnyoneSessions on the IO thread.
/// Does not start a daemon; an absent daemon yields a successful empty list.
///
/// # Safety
/// Pass a live runtime or NULL and exclude concurrent anyone_runtime_free.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_runtime_list_sessions(rt: *const AnyoneRuntime) -> AnyoneStatus {
    boundary(AnyoneStatus::AnyoneSystemError, || {
        // SAFETY: the caller keeps the runtime live while queuing the request.
        result_status(unsafe { runtime(rt) }.and_then(io::Runtime::list_sessions))
    })
}

/// Request IO shutdown without joining, closing sessions, or freeing the handle.
/// Can cancel an in-flight spawn from another thread. Still call anyone_runtime_free.
///
/// # Safety
/// Pass an owned runtime from anyone_runtime_new or NULL; exclude concurrent free.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_runtime_request_stop(rt: *const AnyoneRuntime) -> AnyoneStatus {
    boundary(AnyoneStatus::AnyoneSystemError, || {
        if rt.is_null() || !rt.is_aligned() {
            return AnyoneStatus::AnyoneInvalidArgument;
        }
        // SAFETY: the caller keeps the runtime live while signaling its worker.
        let rt = unsafe { &*rt };
        if !rt.1 {
            return AnyoneStatus::AnyoneInvalidArgument;
        }
        rt.0.request_stop();
        AnyoneStatus::AnyoneOk
    })
}

/// Disconnects from the daemon without closing sessions, and joins the IO thread. Do not call on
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
        if !runtime.1 {
            return AnyoneStatus::AnyoneInvalidArgument;
        }
        let status = result_status(runtime.0.shutdown());
        if status != AnyoneStatus::AnyoneWouldBlock {
            // SAFETY: caller transferred the allocation and worker is joined.
            unsafe { drop(Box::from_raw(rt)) };
        }
        status
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_new_rejects_invalid_daemon_paths() {
        let invalid: [&[u8]; 3] = [b"relative/anyoned", b"/tmp/any\0oned", b"/tmp/\xff"];
        for (path, len) in invalid
            .map(|path| (path.as_ptr(), path.len()))
            .into_iter()
            .chain([(ptr::null(), 1)])
        {
            // SAFETY: all nonnull ranges are initialized; the null argument
            // is explicitly checked before borrowing. No callback is installed.
            assert!(unsafe { anyone_runtime_new(None, ptr::null_mut(), path, len) }.is_null());
        }
    }
}

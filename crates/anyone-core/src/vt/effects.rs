//! Synchronous Ghostty 1.0.2 effects (terminal.h, types.h, size_report.h).
use super::{Handle, SUCCESS, ghostty_terminal_get, ghostty_terminal_set};
use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::time::Instant;
use std::{mem, ptr, slice};

const CLIPBOARD_LIMIT: usize = 4 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProgramStatus {
    pub state: u32,
    pub kind: u32,
    pub progress: i8,
    pub app: String,
    pub message: String,
}

impl ProgramStatus {
    pub(crate) fn same_state(&self, other: &Self) -> bool {
        self.state == other.state
            && (self.state != 3 || self.kind == other.kind)
            && (self.state != 4 || self.message == other.message)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notification {
    pub title: String,
    pub body: String,
}

pub(crate) const NOTIFICATION_BATCH_LIMIT: usize = 16;

#[derive(Default)]
pub(crate) struct Effects {
    pub replies: Vec<Vec<u8>>,
    // Some(None) is a root clear; None means there was no root report.
    pub status: Option<Option<ProgramStatus>>,
    pub status_changes: Vec<(ProgramStatus, Instant)>,
    pub title: Option<String>,
    pub bells: u32,
    pub notifications: Vec<(Instant, Notification)>,
    pub clipboard: Option<String>,
    pub ignored_status: u64,
    pub dropped_clipboard: u64,
    pub callback_panicked: bool,
    pub held_since: Option<Instant>,
    pub hold_ended: bool,
}

pub(super) struct Receiver {
    pub size: Size,
    effects: Effects,
    pub(super) replaying: bool,
    // While terminal_paste runs, WRITE_PTY belongs to that mailbox command,
    // not to VT-generated replies that enter at the end of the mailbox.
    pub(super) paste_output: Option<Vec<u8>>,
    held: bool,
    held_since: Option<Instant>,
    pub(super) hold_timed_out: bool,
    pub(super) fallback_pending: bool,
    #[cfg(test)]
    pub trace: bool,
    #[cfg(test)]
    pub reports: Vec<ProgramStatus>,
    #[cfg(test)]
    pub title_changes: usize,
}

impl Receiver {
    pub fn new(size: Size) -> Self {
        Self {
            size,
            effects: Effects::default(),
            replaying: false,
            paste_output: None,
            held: false,
            held_since: None,
            hold_timed_out: false,
            fallback_pending: false,
            #[cfg(test)]
            trace: false,
            #[cfg(test)]
            reports: Vec::new(),
            #[cfg(test)]
            title_changes: 0,
        }
    }

    pub fn drain(&mut self) -> Effects {
        let mut effects = mem::take(&mut self.effects);
        if self.held {
            effects.held_since = self.held_since;
        } else {
            self.held_since = None;
            self.hold_timed_out = false;
            self.fallback_pending = false;
        }
        effects
    }

    pub(super) fn release_render_hold(&mut self) {
        self.held_since = None;
        self.hold_timed_out = false;
        self.fallback_pending = false;
    }

    pub(super) fn render_held(&self, now: Instant) -> bool {
        self.held
            && !self.fallback_pending
            && self
                .held_since
                .is_some_and(|start| now.saturating_duration_since(start) < super::HOLD_LIMIT)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub(super) struct Size {
    pub rows: u16,
    pub cols: u16,
    pub w: u32,
    pub h: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Text {
    ptr: *const u8,
    len: usize,
}

impl Text {
    const EMPTY: Self = Self::borrowed(b"");

    const fn borrowed(bytes: &'static [u8]) -> Self {
        Self {
            ptr: bytes.as_ptr(),
            len: bytes.len(),
        }
    }

    fn bytes(&self) -> &[u8] {
        if self.len == 0 {
            &[]
        } else {
            // SAFETY: for nonempty text Ghostty lends initialized bytes
            // for the callback, or the pointer and length are from a static slice.
            unsafe { slice::from_raw_parts(self.ptr, self.len) }
        }
    }

    fn plain(&self) -> String {
        String::from_utf8_lossy(self.bytes()).into_owned()
    }

    fn cleaned(&self) -> String {
        let mut text = self.plain();
        text.retain(crate::text::is_display_char);
        text
    }
}

#[repr(C)]
struct StatusReport {
    state: u32,
    kind: u32,
    progress: i8,
    id: Text,
    app: Text,
    title: Text,
    message: Text,
}

#[repr(C)]
struct NotificationRequest {
    title: Text,
    body: Text,
}

#[repr(C)]
struct ClipboardContent {
    mime: Text,
    data: Text,
}

#[repr(C)]
struct ClipboardRequest {
    location: u32,
    contents: *const ClipboardContent,
    contents_len: usize,
    name: Text,
    granted: bool,
    can_remember: bool,
    ctx: *const c_void,
    reply: unsafe extern "C" fn(*const ClipboardRequest, *const ClipboardReply),
}

#[repr(C)]
struct ClipboardReply {
    size: usize,
    result: u32,
    remember: bool,
}

fn callback<T>(userdata: *mut c_void, fallback: T, f: impl FnOnce(&mut Receiver) -> T) -> T {
    // SAFETY: only registered by Terminal; the receiver is fixed in its
    // heap allocation and never borrowed by the caller during an engine call.
    // TITLE is explicitly callback-safe and does not trigger another callback.
    let receiver = unsafe { &mut *userdata.cast::<Receiver>() };
    match catch_unwind(AssertUnwindSafe(|| f(receiver))) {
        Ok(value) => value,
        Err(payload) => {
            mem::forget(payload);
            receiver.effects.callback_panicked = true;
            fallback
        }
    }
}

extern "C" fn write_pty(_: Handle, data: *mut c_void, ptr: *const u8, len: usize) {
    callback(data, (), |r| {
        if len != 0 && !r.replaying {
            // SAFETY: Ghostty supplies a nonempty borrowed slice for this call.
            let bytes = unsafe { slice::from_raw_parts(ptr, len) };
            if let Some(paste) = &mut r.paste_output {
                paste.extend_from_slice(bytes);
            } else {
                r.effects.replies.push(bytes.to_vec());
            }
        }
    });
}

extern "C" fn program_status(_: Handle, data: *mut c_void, report: *const StatusReport) {
    callback(data, (), |r| {
        // SAFETY: Ghostty supplies a valid borrowed report for this call.
        let report = unsafe { &*report };
        if report.id.len != 0 {
            r.effects.ignored_status = r.effects.ignored_status.saturating_add(1);
            return;
        }
        let status = ProgramStatus {
            state: report.state,
            kind: report.kind,
            progress: report.progress,
            app: report.app.cleaned(),
            message: report.message.cleaned(),
        };
        #[cfg(test)]
        if r.trace {
            r.reports.push(status.clone());
        }
        if r.effects
            .status_changes
            .last()
            .is_none_or(|(last, _)| last.app != status.app || !last.same_state(&status))
        {
            r.effects
                .status_changes
                .push((status.clone(), Instant::now()));
        }
        r.effects.status = Some((status.state != 5).then_some(status));
    });
}

/// Caller holds exclusive access to the terminal, or is in its title callback.
pub(super) unsafe fn title(terminal: Handle) -> Option<String> {
    let mut title = Text::EMPTY;
    // SAFETY: DATA_TITLE=12 writes a GhosttyString and is callback-safe.
    (unsafe { ghostty_terminal_get(terminal, 12, ptr::from_mut(&mut title).cast()) } == SUCCESS)
        .then(|| title.cleaned())
}

extern "C" fn title_changed(terminal: Handle, data: *mut c_void) {
    callback(data, (), |r| {
        // SAFETY: Ghostty lends the live terminal for this title callback.
        if let Some(title) = unsafe { title(terminal) } {
            r.effects.title = Some(title);
            #[cfg(test)]
            {
                r.title_changes += 1;
            }
        }
    });
}

extern "C" fn bell(_: Handle, data: *mut c_void) {
    callback(data, (), |r| {
        if !r.replaying {
            r.effects.bells = r.effects.bells.saturating_add(1);
        }
    });
}

extern "C" fn notification(_: Handle, data: *mut c_void, request: *const NotificationRequest) {
    callback(data, (), |r| {
        if r.replaying {
            return;
        }
        // SAFETY: Ghostty supplies a valid borrowed request for this call.
        let request = unsafe { &*request };
        if r.effects.notifications.len() < NOTIFICATION_BATCH_LIMIT {
            r.effects.notifications.push((
                Instant::now(),
                Notification {
                    title: request.title.cleaned(),
                    body: request.body.cleaned(),
                },
            ));
        }
    });
}

extern "C" fn clipboard(_: Handle, data: *mut c_void, request: *const ClipboardRequest) {
    let accepted = callback(data, false, |r| {
        // SAFETY: Ghostty supplies a valid borrowed request and contents.
        let request = unsafe { &*request };
        // Only the standard system clipboard (location 0). A request
        // without any text/plain representation is also denied.
        if r.replaying || request.location != 0 || request.contents_len == 0 {
            return false;
        }
        // SAFETY: the nonempty contents array has contents_len initialized
        // entries and Ghostty lends it immutably for the callback.
        let contents = unsafe { slice::from_raw_parts(request.contents, request.contents_len) };
        let Some(content) = contents.iter().find(|c| {
            c.mime
                .bytes()
                .split(|b| *b == b';')
                .next()
                .is_some_and(|mime| mime.trim_ascii().eq_ignore_ascii_case(b"text/plain"))
        }) else {
            return false;
        };
        if content.data.len > CLIPBOARD_LIMIT {
            r.effects.dropped_clipboard = r.effects.dropped_clipboard.saturating_add(1);
            return false;
        }
        let Ok(text) = std::str::from_utf8(content.data.bytes()) else {
            return false;
        };
        r.effects.clipboard = Some(text.to_owned());
        true
    });
    if accepted {
        let reply = ClipboardReply {
            size: mem::size_of::<ClipboardReply>(),
            result: 0, // GHOSTTY_CLIPBOARD_WRITE_RESULT_SUCCESS
            remember: false,
        };
        // SAFETY: the header permits this synchronous reply while request
        // is live. The Receiver borrow has ended: an acknowledgement can
        // call WRITE_PTY and borrow it again.
        unsafe { ((*request).reply)(request, &reply) };
    }
}

extern "C" fn render_hold(_: Handle, data: *mut c_void, held: bool) {
    callback(data, (), |r| {
        if held && !r.held {
            // Keep adjacent l/h on the same deadline until IO has actually
            // scheduled its fallback wakeup; otherwise a feed crossing the
            // deadline could postpone that wakeup indefinitely.
            if r.held_since.is_none() || r.hold_timed_out {
                r.held_since = Some(Instant::now());
                r.hold_timed_out = false;
            }
        }
        r.held = held;
        r.effects.hold_ended |= !held;
    });
}

extern "C" fn xtversion(_: Handle, data: *mut c_void) -> Text {
    callback(data, Text::EMPTY, |_| {
        Text::borrowed(concat!("anyOne ", env!("CARGO_PKG_VERSION")).as_bytes())
    })
}

extern "C" fn size(_: Handle, data: *mut c_void, out: *mut Size) -> bool {
    callback(data, false, |r| {
        // SAFETY: Ghostty supplies writable storage for a GhosttySizeReportSize.
        unsafe { out.write(r.size) };
        true
    })
}

pub(super) unsafe fn install(terminal: Handle, receiver: *mut Receiver) -> bool {
    let colors: [(i32, [u8; 3]); 3] = [
        (12, [0xcd, 0xd3, 0xde]),
        (13, [0x1b, 0x1d, 0x2b]),
        (14, [0xf2, 0xd5, 0xcf]),
    ];
    let options = [
        (1, receiver.cast_const().cast()),
        (2, write_pty as *const c_void),
        (3, bell as *const c_void),
        (5, xtversion as *const c_void),
        (6, title_changed as *const c_void),
        (7, size as *const c_void),
        (16, ptr::from_ref(&0u64).cast()),
        (27, clipboard as *const c_void),
        // Ghostty app v1.3 default `scrollback-limit` (bytes); see 05 D-18.
        (28, ptr::from_ref(&10_000_000usize).cast()),
        (29, ptr::from_ref(&10_000usize).cast()),
        (30, notification as *const c_void),
        // CLIPBOARD_WRITE_MAX_BYTES: allow one excess byte through the
        // OSC 5522 engine buffer so the host can count the boundary reject.
        (40, ptr::from_ref(&(CLIPBOARD_LIMIT + 1)).cast()),
        (42, render_hold as *const c_void),
        (47, program_status as *const c_void),
    ];
    options
        .into_iter()
        .chain(colors.iter().map(|(opt, rgb)| (*opt, rgb.as_ptr().cast())))
        .all(|(opt, value)| {
            // SAFETY: caller has exclusive access to the live terminal and
            // keeps userdata alive through free. The option numbers and
            // callback signatures match GhosttyTerminalOption; live scalar
            // and RGB storage is copied synchronously by set.
            unsafe { ghostty_terminal_set(terminal, opt, value) == SUCCESS }
        })
}

#[cfg(test)]
#[test]
fn clipboard_replies_only_to_accepted_standard_text() {
    unsafe extern "C" fn record(request: *const ClipboardRequest, reply: *const ClipboardReply) {
        // SAFETY: the test request borrows this cell throughout the callback.
        let record = unsafe {
            &*(*request)
                .ctx
                .cast::<std::cell::Cell<Option<(usize, u32, bool)>>>()
        };
        // SAFETY: clipboard passes its initialized stack reply and keeps
        // it live for this synchronous call.
        let reply = unsafe { &*reply };
        record.set(Some((reply.size, reply.result, reply.remember)));
    }
    let mut receiver = Receiver::new(Size {
        rows: 1,
        cols: 1,
        w: 1,
        h: 1,
    });
    for (location, mime, accepted) in [
        (0, b"text/plain".as_slice(), true),
        (0, b"text/plain ; charset=utf-8".as_slice(), true),
        (1, b"text/plain".as_slice(), false),
        (2, b"text/plain".as_slice(), false),
        (0, b"image/png".as_slice(), false),
    ] {
        let reply = std::cell::Cell::new(None);
        let content = ClipboardContent {
            mime: Text::borrowed(mime),
            data: Text::borrowed(b"value"),
        };
        let request = ClipboardRequest {
            location,
            contents: &content,
            contents_len: 1,
            name: Text::EMPTY,
            granted: false,
            can_remember: true,
            ctx: ptr::from_ref(&reply).cast(),
            reply: record,
        };
        clipboard(
            ptr::null_mut(),
            ptr::from_mut(&mut receiver).cast(),
            &request,
        );
        let effects = receiver.drain();
        assert_eq!(effects.clipboard.as_deref(), accepted.then_some("value"));
        assert_eq!(
            reply.get(),
            accepted.then_some((mem::size_of::<ClipboardReply>(), 0u32, false))
        );
    }
}

#[cfg(test)]
#[test]
fn clipboard_limits_decoded_representation() {
    // https://sw.kovidgoyal.net/kitty/clipboard/#writing-to-the-clipboard
    // Base64 encodings of repeated 'a' and of `text/plain ; charset=utf-8`.
    fn data_packet(size: usize) -> Vec<u8> {
        let mut bytes = b"\x1b]5522;type=wdata:mime=dGV4dC9wbGFpbiA7IGNoYXJzZXQ9dXRmLTg=;".to_vec();
        bytes.extend(b"YWFh".repeat(size / 3));
        bytes.extend_from_slice([b"".as_slice(), b"YQ==", b"YWE="][size % 3]);
        bytes.extend_from_slice(b"\x1b\\");
        bytes
    }

    const CHUNK: usize = 1536;
    let packet = data_packet(CHUNK);
    let mut terminal = super::Terminal::new(80, 24).unwrap();
    let mut write = |size: usize| {
        terminal.write(b"\x1b]5522;type=write\x1b\\");
        for _ in 0..size / CHUNK {
            terminal.write(&packet);
        }
        terminal.write(&data_packet(size % CHUNK));
        terminal.write(b"\x1b]5522;type=wdata\x1b\\");
        terminal.drain()
    };

    let accepted = write(1);
    assert_eq!(accepted.clipboard.as_deref(), Some("a"));
    assert!(
        accepted
            .replies
            .iter()
            .any(|r| r.starts_with(b"\x1b]5522;type=write:status=DONE"))
    );

    let boundary = write(CLIPBOARD_LIMIT + 1);
    assert!(boundary.clipboard.is_none());
    assert_eq!(boundary.dropped_clipboard, 1);

    let beyond_engine_cap = write(CLIPBOARD_LIMIT + 2);
    assert!(beyond_engine_cap.clipboard.is_none());
    assert_eq!(beyond_engine_cap.dropped_clipboard, 0);
    assert!(
        beyond_engine_cap
            .replies
            .iter()
            .any(|r| r.starts_with(b"\x1b]5522;type=write:status=EFBIG"))
    );
}

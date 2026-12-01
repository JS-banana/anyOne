pub mod peer;

use anyone_core::ffi::*;
use std::ffi::c_void;
use std::ptr;
use std::sync::Arc;
use std::sync::atomic::{AtomicPtr, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

pub const TIMEOUT: Duration = Duration::from_secs(7);

pub fn borrowed(text: &str) -> AnyoneText {
    AnyoneText {
        ptr: text.as_ptr(),
        len: text.len(),
    }
}

unsafe fn string(text: AnyoneText) -> String {
    if text.len == 0 {
        return String::new();
    }
    // SAFETY: the caller holds the ABI text borrow until this returns.
    String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(text.ptr, text.len) }).into_owned()
}

#[derive(Debug)]
pub struct Event {
    pub id: u64,
    pub kind: AnyoneEventKind,
    pub exit: AnyoneExitKind,
    pub value: i32,
    pub title: String,
    pub clipboard: Option<String>,
    pub at: Instant,
    pub dropped_replies: u64,
    pub thread: u32,
    pub reentry: Option<(AnyoneStatus, String, AnyoneStatus)>,
    pub reentrant_spawn: Option<(AnyoneStatus, u64)>,
}

struct Context {
    send: Sender<Event>,
    rt: AtomicPtr<AnyoneRuntime>,
    reenter: bool,
}

unsafe extern "C" fn callback(ctx: *mut c_void, ev: *const AnyoneEvent) {
    // SAFETY: Context is owned by the test helper, and the event is borrowed.
    let (ctx, ev) = unsafe { (&*ctx.cast::<Context>(), &*ev) };
    let at = Instant::now();
    // SAFETY: the ABI lends the event's title bytes for this callback.
    let title = unsafe { string(ev.title) };
    let mut reentrant_spawn = None;
    let reentry = if ctx.reenter && title == "reenter" {
        let rt = ctx.rt.load(Ordering::Acquire);
        // SAFETY: active callback pins the runtime; the input is static.
        let spawned = unsafe { spawn_session(rt, &["/usr/bin/true"], "/tmp", 80, 24) };
        reentrant_spawn = Some((spawned.status, spawned.id));
        // SAFETY: the active callback keeps rt live until it returns;
        // the write uses a three-byte literal and reentrant free does not
        // consume the handle or wait for the worker.
        Some(unsafe {
            (
                anyone_session_write(rt, ev.id, b"go\n".as_ptr(), 3),
                read_screen(rt, ev.id).unwrap_or_default(),
                anyone_runtime_free(rt),
            )
        })
    } else if ctx.reenter && title == "close-reentrantly" {
        let rt = ctx.rt.load(Ordering::Acquire);
        // SAFETY: active callback pins the runtime.
        Some((
            unsafe { anyone_session_close(rt, ev.id) },
            String::new(),
            AnyoneStatus::AnyoneOk,
        ))
    } else {
        None
    };
    // SAFETY: current pthread is live until the callback returns.
    let thread = unsafe { libc::pthread_mach_thread_np(libc::pthread_self()) };
    let _ = ctx.send.send(Event {
        id: ev.id,
        kind: ev.kind,
        exit: ev.exit_kind,
        value: ev.exit_value,
        title,
        clipboard: ev.has_clipboard.then(|| {
            // SAFETY: a present clipboard range is borrowed from the
            // event and copied before this callback returns.
            unsafe { string(ev.clipboard) }
        }),
        at,
        dropped_replies: ev.dropped_replies,
        thread,
        reentry,
        reentrant_spawn,
    });
}

unsafe fn read_screen(rt: *const AnyoneRuntime, id: u64) -> Result<String, AnyoneStatus> {
    // SAFETY: the caller keeps the runtime live for this call.
    let screen = unsafe { anyone_session_screen_text(rt, id) };
    let result = if screen.status == AnyoneStatus::AnyoneOk {
        // SAFETY: the owned screen result still holds any nonempty byte range.
        Ok(unsafe { string(screen.text) })
    } else {
        Err(screen.status)
    };
    // SAFETY: the unmodified result is freed once, after copying its text.
    unsafe { anyone_screen_text_free(screen) };
    result
}

unsafe fn spawn_session(
    rt: *const AnyoneRuntime,
    argv: &[&str],
    cwd: &str,
    cols: u16,
    rows: u16,
) -> AnyoneSpawnResult {
    let argv: Vec<_> = argv.iter().map(|arg| borrowed(arg)).collect();
    let spec = AnyoneSpawnSpec {
        argv: argv.as_ptr(),
        argc: argv.len(),
        cwd: borrowed(cwd),
        cols,
        rows,
        cell_width_px: 8,
        cell_height_px: 16,
    };
    // SAFETY: argv/cwd are live for the call; caller keeps rt live.
    unsafe { anyone_session_spawn(rt, &spec) }
}

pub struct Runtime {
    pub raw: *mut AnyoneRuntime,
    pub events: Receiver<Event>,
    _ctx: Arc<Context>,
}

impl Runtime {
    pub fn new(reenter: bool) -> Self {
        let (send, events) = mpsc::channel();
        let ctx = Arc::new(Context {
            rt: AtomicPtr::new(ptr::null_mut()),
            send,
            reenter,
        });
        // SAFETY: the heap context is retained until after runtime_free.
        let raw = unsafe {
            anyone_runtime_new(
                Some(callback),
                Arc::as_ptr(&ctx).cast_mut().cast(),
                ptr::null(),
                0,
            )
        };
        assert!(!raw.is_null(), "runtime_new failed");
        ctx.rt.store(raw, Ordering::Release);
        Self {
            raw,
            events,
            _ctx: ctx,
        }
    }

    pub fn spawn(&self, argv: &[&str], cwd: &str, cols: u16, rows: u16) -> AnyoneSpawnResult {
        // SAFETY: this helper owns the runtime for the duration of the call.
        unsafe { spawn_session(self.raw, argv, cwd, cols, rows) }
    }

    pub fn shell(&self, script: &str) -> u64 {
        self.shell_in(script, "/tmp", 120, 32).id
    }

    pub fn shell_in(&self, script: &str, cwd: &str, cols: u16, rows: u16) -> AnyoneSpawnResult {
        let result = self.spawn(&["/bin/sh", "-c", script], cwd, cols, rows);
        assert_eq!(result.status, AnyoneStatus::AnyoneOk);
        assert_ne!(result.id, 0);
        result
    }

    pub fn write(&self, id: u64, bytes: &[u8]) -> AnyoneStatus {
        // SAFETY: self owns the live runtime and bytes stays readable until
        // the call copies it.
        unsafe { anyone_session_write(self.raw, id, bytes.as_ptr(), bytes.len()) }
    }

    pub fn visible(&self, id: u64) {
        assert_eq!(
            // SAFETY: self owns the live runtime for this call.
            unsafe { anyone_session_set_visible(self.raw, id, true) },
            AnyoneStatus::AnyoneOk
        );
    }

    pub fn close(&self, id: u64) -> AnyoneStatus {
        // SAFETY: self owns the live runtime; close takes a session ID, not the handle.
        unsafe { anyone_session_close(self.raw, id) }
    }

    pub fn screen(&self, id: u64) -> Result<String, AnyoneStatus> {
        // SAFETY: self owns the live runtime until after read_screen returns.
        unsafe { read_screen(self.raw, id) }
    }

    pub fn until(&self, mut predicate: impl FnMut(&Event) -> bool) -> Event {
        let end = Instant::now() + TIMEOUT;
        loop {
            let event = self
                .events
                .recv_timeout(end.saturating_duration_since(Instant::now()))
                .expect("timed out waiting for IO event");
            if predicate(&event) {
                return event;
            }
        }
    }

    pub fn exited(&self, id: u64) -> Event {
        self.until(|ev| ev.id == id && ev.exit != AnyoneExitKind::AnyoneNoExit)
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        // SAFETY: owner, with no outside calls in progress; callback context
        // remains live until the worker joins.
        let status = unsafe { anyone_runtime_free(self.raw) };
        if !std::thread::panicking() {
            assert_eq!(status, AnyoneStatus::AnyoneOk);
        }
    }
}

pub fn deadline(name: &str, test: impl FnOnce()) {
    println!("test {name} ...");
    let (send, recv) = mpsc::channel();
    let name = name.to_owned();
    let watchdog = std::thread::spawn(move || {
        if recv
            .recv_timeout(Duration::from_secs(9))
            .is_err_and(|err| err == mpsc::RecvTimeoutError::Timeout)
        {
            eprintln!("{name}: exceeded 9 second watchdog");
            std::process::abort();
        }
    });
    test();
    let _ = send.send(());
    watchdog.join().unwrap();
}

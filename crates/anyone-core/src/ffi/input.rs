use super::{AnyoneRuntime, AnyoneStatus, AnyoneText, boundary, input, result_status, runtime};
use crate::{
    io,
    vt::{
        input::{KEY_TEXT_LIMIT, KeyEvent},
        pointer::Scroll,
    },
};

pub const ANYONE_MOUSE_PRESS: u32 = 0;
pub const ANYONE_MOUSE_RELEASE: u32 = 1;
pub const ANYONE_MOUSE_MOTION: u32 = 2;
pub const ANYONE_MOUSE_NONE: u32 = 0;
pub const ANYONE_MOUSE_LEFT: u32 = 1;
pub const ANYONE_MOUSE_RIGHT: u32 = 2;
pub const ANYONE_MOUSE_MIDDLE: u32 = 3;
pub const ANYONE_SCROLL_LINE_LIMIT: u32 = 256;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct AnyoneMouseEvent {
    /// ANYONE_MOUSE_PRESS, ANYONE_MOUSE_RELEASE or ANYONE_MOUSE_MOTION.
    pub action: u32,
    /// For motion, the held button or ANYONE_MOUSE_NONE (hover).
    pub button: u32,
    /// Pixels relative to the top-left of the grid, excluding padding.
    pub x_px: f64,
    pub y_px: f64,
    pub modifiers: u16,
    /// 1–3 for press, 0–3 otherwise. No repeat-click decisions on the IO thread.
    pub click_count: u8,
}

/// Queues a pointer event without taking the session's terminal lock.
/// Pointer input is also accepted on read-only replay sessions.
///
/// # Safety
/// Pass a live runtime or NULL and a readable event for the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_session_mouse(
    rt: *const AnyoneRuntime,
    id: u64,
    event: *const AnyoneMouseEvent,
) -> AnyoneStatus {
    boundary(AnyoneStatus::AnyoneSystemError, || {
        result_status((|| {
            // SAFETY: the caller keeps the event and runtime live for the call.
            let (rt, mut event) = unsafe { (runtime(rt)?, input(event, 1)?[0]) };
            if event.action > ANYONE_MOUSE_MOTION
                || event.button > ANYONE_MOUSE_MIDDLE
                || (event.action != ANYONE_MOUSE_MOTION && event.button == ANYONE_MOUSE_NONE)
                || (event.action == ANYONE_MOUSE_PRESS && event.click_count == 0)
                || event.click_count > 3
                || !event.x_px.is_finite()
                || !event.y_px.is_finite()
                || event.modifiers & !KEY_MODS != 0
            {
                return Err(io::Error::Invalid);
            }
            event.modifiers &= !ANYONE_MOD_LEFT_OPTION;
            rt.mouse(id, event)
        })())
    })
}

/// Queues wheel input (up is positive), accumulating partial lines on the IO
/// thread. Accepts finite deltas within ±256 lines and finite pixel positions.
/// Positions have the same origin and units as AnyoneMouseEvent.
///
/// # Safety
/// Pass a live runtime or NULL.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_session_scroll(
    rt: *const AnyoneRuntime,
    id: u64,
    delta_lines: f64,
    x_px: f64,
    y_px: f64,
    mods: u16,
) -> AnyoneStatus {
    boundary(AnyoneStatus::AnyoneSystemError, || {
        let limit = f64::from(ANYONE_SCROLL_LINE_LIMIT);
        if !(-limit..=limit).contains(&delta_lines)
            || !x_px.is_finite()
            || !y_px.is_finite()
            || mods & !KEY_MODS != 0
        {
            return AnyoneStatus::AnyoneInvalidArgument;
        }
        let scroll = Scroll {
            lines: delta_lines,
            x_px,
            y_px,
            modifiers: mods & !ANYONE_MOD_LEFT_OPTION,
        };
        // SAFETY: caller keeps the runtime live for the call.
        result_status(unsafe { runtime(rt).and_then(|rt| rt.scroll(id, scroll)) })
    })
}

/// Queues selection of all content, including retained scrollback.
///
/// # Safety
/// Pass a live runtime or NULL.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_session_select_all(
    rt: *const AnyoneRuntime,
    id: u64,
) -> AnyoneStatus {
    boundary(AnyoneStatus::AnyoneSystemError, || {
        // SAFETY: the caller keeps the runtime live for the call.
        result_status(unsafe { runtime(rt).and_then(|rt| rt.select_all(id)) })
    })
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
/// Device sides; both may be set. An unsided Option falls back to left.
pub const ANYONE_MOD_RIGHT_OPTION: u16 = 1 << 8;
pub const ANYONE_MOD_LEFT_OPTION: u16 = 1 << 9;
pub(crate) const OPTION_MODS: u16 =
    ANYONE_MOD_OPTION | ANYONE_MOD_RIGHT_OPTION | ANYONE_MOD_LEFT_OPTION;

/// Pure policy check shared by the VT encoder and the host's IME routing.
/// option_as_alt is an AnyoneOptionAsAlt value; unknown values don't map to Alt.
#[unsafe(no_mangle)]
pub extern "C" fn anyone_option_maps_to_alt(option_as_alt: u32, modifiers: u16) -> bool {
    use super::AnyoneOptionAsAlt::*;
    if modifiers & ANYONE_MOD_OPTION == 0 {
        return false;
    }
    let right = modifiers & ANYONE_MOD_RIGHT_OPTION != 0;
    let left = modifiers & ANYONE_MOD_LEFT_OPTION != 0 || !right;
    match option_as_alt {
        n if n == AnyoneAltBoth as u32 => true,
        n if n == AnyoneAltLeft as u32 => left,
        n if n == AnyoneAltRight as u32 => right,
        _ => false,
    }
}
const KEY_MODS: u16 =
    ANYONE_MOD_SHIFT | ANYONE_MOD_CONTROL | OPTION_MODS | ANYONE_MOD_COMMAND | ANYONE_MOD_CAPS_LOCK;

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
                // SAFETY: the caller keeps each entry's nonempty byte range
                // initialized and readable for this call, without mutation.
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::RealDaemon;
    use anyoned::protocol::Size;
    use std::time::Duration;

    #[test]
    #[ignore = "PTY echo latency through anyoned"]
    fn bench_key_to_dirty() {
        let daemon = RealDaemon::new();
        // Keep the original back-to-back measurement and also measure keys
        // spaced far enough apart for the 4 ms Dirty interval to have elapsed.
        measure_key_to_dirty(&daemon, Duration::ZERO);
        measure_key_to_dirty(&daemon, Duration::from_millis(10));
    }

    fn measure_key_to_dirty(daemon: &RealDaemon, idle: Duration) {
        let (send, recv) = std::sync::mpsc::channel();
        let rt = AnyoneRuntime::owned(daemon.runtime(Box::new(move |_, event| {
            let ready = matches!(event, io::Event::Summary(s) if s.title == "echo-ready");
            if ready || matches!(event, io::Event::Dirty) {
                let _ = send.send((ready, std::time::Instant::now()));
            }
        })));
        let id = rt.0.spawn(io::Spawn {
            argv: ["/bin/sh", "-c", r#"/bin/stty raw -echo || exit 2; printf '\033]2;echo-ready\007'; exec /bin/cat"#]
                .map(Into::into).into(),
            cwd: daemon.home().into(),
            size: Size { cols: 220, rows: 2, cell_w: 8, cell_h: 16 },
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
                // SAFETY: rt owns the live worker; key is on the stack and
                // both of its byte ranges borrow static strings.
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
        rt.0.close(id).unwrap();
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
}

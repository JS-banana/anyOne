//! Byte-accurate capture from the slave PTY, not from the VT screen.
use crate::support::{Runtime, TIMEOUT, borrowed};
use anyone_core::ffi::{AnyoneStatus::*, *};
use std::sync::{
    atomic::{AtomicPtr, Ordering},
    mpsc,
};
use std::time::{Duration, Instant};

struct Capture<'a> {
    rt: &'a Runtime,
    id: u64,
    file: tempfile::NamedTempFile,
}

impl<'a> Capture<'a> {
    fn new(rt: &'a Runtime, modes: &str) -> Self {
        let file = tempfile::NamedTempFile::new_in("/tmp").unwrap();
        let session = rt.spawn(
            &[
                "/bin/sh",
                "-c",
                r#"
                /bin/stty raw -echo || exit 2
                printf '%s\033]2;capture-ready\007' "$1"
                exec /bin/cat > "$2"
            "#,
                "sh",
                modes,
                file.path().to_str().unwrap(),
            ],
            "/tmp",
            80,
            24,
        );
        assert_eq!(session.status, AnyoneOk);
        let id = session.id;
        rt.until(|ev| ev.id == id && ev.title == "capture-ready");
        Self { rt, id, file }
    }

    fn key(
        &self,
        action: u32,
        code: u16,
        mods: u16,
        text: &str,
        unmodified: &str,
        composing: bool,
    ) {
        assert_eq!(
            // SAFETY: self borrows the live runtime, and the temporary
            // event and both borrowed strings live until the call returns.
            unsafe {
                anyone_session_key(
                    self.rt.raw,
                    self.id,
                    &AnyoneKeyEvent {
                        action,
                        key_code: code,
                        modifiers: mods,
                        text: borrowed(text),
                        unmodified: borrowed(unmodified),
                        composing,
                    },
                )
            },
            AnyoneOk
        );
    }

    fn write(&self, bytes: &[u8]) {
        assert_eq!(self.rt.write(self.id, bytes), AnyoneOk);
    }

    fn paste(&self, text: &str, allow_unsafe: bool) -> AnyoneStatus {
        // SAFETY: self borrows the live runtime and text remains readable for the call.
        unsafe { anyone_session_paste(self.rt.raw, self.id, borrowed(text), allow_unsafe) }
    }

    fn finish(self) -> Vec<u8> {
        // A unique trailer lets the test see short and empty encodings too,
        // without guessing how long the slave needs to drain input.
        let trailer = b"\x1fanyOne-capture-end\x1f";
        self.write(trailer);
        let end = Instant::now() + TIMEOUT;
        loop {
            let mut bytes = std::fs::read(self.file.path()).unwrap();
            if bytes.ends_with(trailer) {
                bytes.truncate(bytes.len() - trailer.len());
                assert_eq!(self.rt.close(self.id), AnyoneOk);
                return bytes;
            }
            assert!(Instant::now() < end, "capture timeout: {bytes:02x?}");
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}

pub fn key_protocols() {
    const S: u16 = ANYONE_MOD_SHIFT;
    const O: u16 = ANYONE_MOD_OPTION;
    const C: u16 = ANYONE_MOD_CONTROL;
    const P: u32 = ANYONE_KEY_PRESS;
    const R: u32 = ANYONE_KEY_RELEASE;
    // Columns: legacy, Kitty 1, Kitty 5, Kitty 7, modifyOtherKeys=2, DECCKM.
    // S1's wire table, plus Ghostty 1.0.2 key_encode.zig/function_keys.zig:
    // Kitty adds alternate codes (bit 4) and event types (bit 2):
    // encodeSpecial keeps :1 for arrows while encodeFull omits it. The
    // Enter/Backspace/Tab exception applies while report-all is off.
    // Consumed Shift keeps layout text literal in Kitty without report-all.
    // Ghostty 1.0.2's legacy modifyOtherKeys=2 uses raw modifiers and its
    // IsControlInput range (0x40–0x7f), before C0/fixterms mapping.
    let alt_enter = [
        "\x1b\r",
        "\x1b[13;3u",
        "\x1b[13;3u",
        "\x1b[13;3u",
        "\x1b[27;3;13~",
        "\x1b\r",
    ];
    #[rustfmt::skip]
    let cases = [
        ("Return",        P, 0x24, 0, "", "", ["\r"; 6]),
        ("Shift+Return",  P, 0x24, S, "", "", ["\x1b[27;2;13~", "\x1b[13;2u", "\x1b[13;2u", "\x1b[13;2u", "\x1b[27;2;13~", "\x1b[27;2;13~"]),
        ("Option+Return", P, 0x24, O, "", "", alt_enter),
        ("Right Option+Return", P, 0x24, O | ANYONE_MOD_RIGHT_OPTION, "", "", alt_enter),
        ("Escape",        P, 0x35, 0, "", "", ["\x1b", "\x1b[27u", "\x1b[27u", "\x1b[27u", "\x1b", "\x1b"]),
        ("Ctrl+C",        P, 0x08, C, "c", "c", ["\x03", "\x1b[99;5u", "\x1b[99;5u", "\x1b[99;5u", "\x1b[27;5;99~", "\x03"]),
        ("Ctrl+O",        P, 0x1f, C, "o", "o", ["\x0f", "\x1b[111;5u", "\x1b[111;5u", "\x1b[111;5u", "\x1b[27;5;111~", "\x0f"]),
        ("Ctrl+V",        P, 0x09, C, "v", "v", ["\x16", "\x1b[118;5u", "\x1b[118;5u", "\x1b[118;5u", "\x1b[27;5;118~", "\x16"]),
        ("Up",            P, 0x7e, 0, "", "", ["\x1b[A", "\x1b[A", "\x1b[A", "\x1b[1;1:1A", "\x1b[A", "\x1bOA"]),
        ("Down",          P, 0x7d, 0, "", "", ["\x1b[B", "\x1b[B", "\x1b[B", "\x1b[1;1:1B", "\x1b[B", "\x1bOB"]),
        ("Right",         P, 0x7c, 0, "", "", ["\x1b[C", "\x1b[C", "\x1b[C", "\x1b[1;1:1C", "\x1b[C", "\x1bOC"]),
        ("Left",          P, 0x7b, 0, "", "", ["\x1b[D", "\x1b[D", "\x1b[D", "\x1b[1;1:1D", "\x1b[D", "\x1bOD"]),
        ("Shift+Up",      P, 0x7e, S, "", "", ["\x1b[1;2A", "\x1b[1;2A", "\x1b[1;2A", "\x1b[1;2:1A", "\x1b[1;2A", "\x1b[1;2A"]),
        ("Backspace",     P, 0x33, 0, "", "", ["\x7f"; 6]),
        ("Tab",           P, 0x30, 0, "", "", ["\t"; 6]),
        ("a",             P, 0x00, 0, "a", "a", ["a"; 6]),
        ("Option+g",      P, 0x05, O, "g", "g", ["\x1bg", "\x1b[103;3u", "\x1b[103;3u", "\x1b[103;3u", "\x1b[27;3;103~", "\x1bg"]),
        ("Shift+A",       P, 0x00, S, "A", "a", ["A", "A", "A", "A", "\x1b[27;2;65~", "A"]),
        ("Shift+2",       P, 0x13, S, "@", "2", ["@", "@", "@", "@", "\x1b[27;2;64~", "@"]),
        ("Shift+/",       P, 0x2c, S, "?", "/", ["?"; 6]),
        ("Shift+-",       P, 0x1b, S, "_", "-", ["_", "_", "_", "_", "\x1b[27;2;95~", "_"]),
        ("Shift+1",       P, 0x12, S, "!", "1", ["!"; 6]),
        ("Shift+Space",   P, 0x31, S, " ", " ", [" ", "\x1b[32;2u", "\x1b[32;2u", "\x1b[32;2u", "\x1b[27;2;32~", " "]),
        ("Ctrl+Shift+C",  P, 0x08, C | S, "C", "c", ["\x1b[99;6u", "\x1b[99;6u", "\x1b[99:67;6u", "\x1b[99:67;6u", "\x1b[27;6;67~", "\x1b[99;6u"]),
        ("Left Shift",    P, 0x38, S, "", "", [""; 6]),
        ("Release Shift", R, 0x38, 0, "", "", [""; 6]),
        ("Release a",     R, 0x00, 0, "a", "a", ["", "", "", "\x1b[97;1:3u", "", ""]),
        ("Release Up",    R, 0x7e, 0, "", "", ["", "", "", "\x1b[1;1:3A", "", ""]),
        ("Release Enter", R, 0x24, 0, "", "", [""; 6]),
        ("Repeat Up", ANYONE_KEY_REPEAT, 0x7e, 0, "", "", ["\x1b[A", "\x1b[A", "\x1b[A", "\x1b[1;1:2A", "\x1b[A", "\x1bOA"]),
    ];
    let rt = Runtime::new(false);
    for (mode, setup) in [
        "",
        "\x1b[>1u",
        "\x1b[>5u",
        "\x1b[>7u",
        "\x1b[>4;2m",
        "\x1b[?1h",
    ]
    .into_iter()
    .enumerate()
    {
        let capture = Capture::new(&rt, setup);
        for (_, action, code, mods, text, base, _) in cases {
            capture.key(action, code, mods, text, base, false);
            capture.write(b"\0");
        }
        capture.key(P, 0x00, 0, "a", "a", true);
        let bytes = capture.finish();
        let mut fields = bytes.split(|&b| b == 0);
        for (name, .., expected) in cases {
            assert_eq!(
                fields.next().unwrap(),
                expected[mode].as_bytes(),
                "key {name}, setup {setup:?}"
            );
        }
        assert_eq!(fields.next().unwrap(), b"", "preedit key must not write");
        assert!(fields.next().is_none());
    }
    let report_all = Capture::new(&rt, "\x1b[>8u");
    report_all.key(P, 0x38, S, "", "", false);
    report_all.key(P, 0x00, S, "A", "a", false);
    report_all.key(R, 0x38, 0, "", "", false);
    assert_eq!(report_all.finish(), b"\x1b[57441;2u\x1b[97;2u");

    let report_all_events = Capture::new(&rt, "\x1b[>10u");
    report_all_events.key(P, 0x38, S, "", "", false);
    report_all_events.key(R, 0x38, 0, "", "", false);
    assert_eq!(report_all_events.finish(), b"\x1b[57441;2u\x1b[57441;1:3u");

    // Real TUI combinations from S2: Kitty takes precedence over modifyOtherKeys.
    let capture = Capture::new(&rt, "\x1b[>5u\x1b[>4;2m");
    capture.key(P, 0x24, O, "", "", false);
    capture.key(P, 0x09, C, "v", "v", false);
    capture.key(P, 0x00, S, "A", "a", false);
    assert_eq!(capture.finish(), b"\x1b[13;3u\x1b[118;5uA");
}

pub fn pointer_reports_at_the_pty() {
    let rt = Runtime::new(false);
    // If 1003 is reset but 1002 remains set, only held motion is reported.
    let capture = Capture::new(&rt, "\x1b[?1049;1007;1002;1003;1006h\x1b[?1003l");
    let mouse = |action, button, x_px, modifiers, click_count| {
        let event = AnyoneMouseEvent {
            action,
            button,
            x_px,
            modifiers,
            click_count,
            y_px: 17.0,
        };
        assert_eq!(
            // SAFETY: the capture borrows the live runtime, and event outlives this call.
            unsafe { anyone_session_mouse(rt.raw, capture.id, &event) },
            AnyoneOk
        );
    };
    mouse(ANYONE_MOUSE_PRESS, ANYONE_MOUSE_LEFT, 9.0, 0, 1);
    mouse(ANYONE_MOUSE_MOTION, ANYONE_MOUSE_LEFT, 17.0, 0, 0);
    mouse(ANYONE_MOUSE_RELEASE, ANYONE_MOUSE_LEFT, 17.0, 0, 0);
    mouse(ANYONE_MOUSE_MOTION, ANYONE_MOUSE_NONE, 1.0, 0, 0);
    mouse(
        ANYONE_MOUSE_PRESS,
        ANYONE_MOUSE_LEFT,
        9.0,
        ANYONE_MOD_SHIFT,
        1,
    );
    mouse(
        ANYONE_MOUSE_MOTION,
        ANYONE_MOUSE_LEFT,
        17.0,
        ANYONE_MOD_SHIFT,
        0,
    );
    mouse(
        ANYONE_MOUSE_RELEASE,
        ANYONE_MOUSE_LEFT,
        17.0,
        ANYONE_MOD_SHIFT,
        0,
    );
    // SAFETY: rt owns the runtime through both scalar-only calls.
    unsafe {
        assert_eq!(
            anyone_session_scroll(rt.raw, capture.id, 0.5, 9.0, 17.0, 0),
            AnyoneOk
        );
        assert_eq!(
            anyone_session_scroll(rt.raw, capture.id, 0.5, 9.0, 17.0, ANYONE_MOD_SHIFT),
            AnyoneOk
        );
    }
    assert_eq!(
        capture.finish(),
        b"\x1b[<0;2;2M\x1b[<32;3;2M\x1b[<0;3;2m\x1b[<68;2;2M"
    );

    let capture = Capture::new(&rt, "\x1b[?1049;1007;1h\x1b[>7u");
    assert_eq!(
        // SAFETY: rt still owns the runtime through the scalar-only call.
        unsafe { anyone_session_scroll(rt.raw, capture.id, -2.0, 9.0, 17.0, 0) },
        AnyoneOk
    );
    assert_eq!(capture.finish(), b"\x1bOB\x1bOB");
}

pub fn caps_lock_preserves_layout_text() {
    const CAPS: u16 = ANYONE_MOD_CAPS_LOCK;
    const SHIFT: u16 = ANYONE_MOD_SHIFT;
    let rt = Runtime::new(false);
    for setup in ["", "\x1b[>1u", "\x1b[>5u", "\x1b[>7u", "\x1b[>8u"] {
        let capture = Capture::new(&rt, setup);
        capture.key(ANYONE_KEY_PRESS, 0x00, CAPS | SHIFT, "a", "a", false);
        capture.write(b"|");
        capture.key(ANYONE_KEY_PRESS, 0x00, CAPS, "A", "a", false);
        capture.write(b"|");
        capture.key(ANYONE_KEY_PRESS, 0x13, CAPS | SHIFT, "@", "2", false);
        capture.write(b"|");
        capture.key(ANYONE_KEY_PRESS, 0x31, CAPS | SHIFT, " ", " ", false);
        let expected: &[u8] = if setup == "\x1b[>8u" {
            // Report-all still carries the physical key and original modifiers.
            b"\x1b[97;66u|\x1b[97;65u|\x1b[50;66u|\x1b[32;66u"
        } else if setup.is_empty() {
            b"a|A|@| "
        } else {
            b"a|A|@|\x1b[32;66u"
        };
        assert_eq!(capture.finish(), expected, "Caps Lock, setup {setup:?}");
    }
}

pub fn committed_text_and_focus() {
    let rt = Runtime::new(false);
    let text = "中文 e\u{301} 🧑🏽‍🚀";
    // All Kitty flag combinations include report-all and associated-text
    // separately as well as together. No physical key or unshifted codepoint.
    for flag in 0..=31 {
        let focus = flag % 2 == 1;
        let modes = if flag == 0 {
            String::new()
        } else {
            format!("\x1b[>{flag}u{}", if focus { "\x1b[?1004h" } else { "" })
        };
        let capture = Capture::new(&rt, &modes);
        // SAFETY: rt is live and borrowed(text) points to static UTF-8.
        unsafe {
            assert_eq!(anyone_session_focus(rt.raw, capture.id, true), AnyoneOk);
            assert_eq!(
                anyone_session_text(rt.raw, capture.id, borrowed(text)),
                AnyoneOk
            );
            assert_eq!(anyone_session_focus(rt.raw, capture.id, false), AnyoneOk);
        }
        let expected = if focus {
            format!("\x1b[I{text}\x1b[O")
        } else {
            text.into()
        };
        assert_eq!(capture.finish(), expected.as_bytes(), "Kitty flags={flag}");
    }
    let capture = Capture::new(&rt, "\x1b[>31u");
    let text = "中".repeat(2000);
    assert_eq!(
        // SAFETY: rt and the initialized string are live throughout the call.
        unsafe { anyone_session_text(rt.raw, capture.id, borrowed(&text)) },
        AnyoneWouldBlock
    );
    let raw = AtomicPtr::new(rt.raw);
    let id = capture.id;
    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                assert_eq!(
                    // SAFETY: the scoped thread joins before rt or text is
                    // dropped, and text is only shared immutably.
                    unsafe {
                        anyone_session_text(raw.load(Ordering::Relaxed), id, borrowed(&text))
                    },
                    AnyoneOk
                );
            })
            .join()
            .unwrap();
    });
    assert_eq!(capture.finish(), text.as_bytes());
}

pub fn paste_and_paths() {
    let rt = Runtime::new(false);
    let capture = Capture::new(&rt, "");
    assert_eq!(capture.paste("a\nb", false), AnyoneUnsafe);
    assert_eq!(capture.paste("a\x1b[201~b", false), AnyoneUnsafe);
    assert_eq!(capture.paste("a\x1bXb", false), AnyoneUnsafe);
    capture.write(b"before|");
    assert_eq!(capture.paste("a\nb", true), AnyoneOk);
    assert_eq!(capture.paste("a\x1b[201~b", true), AnyoneOk);
    capture.write(b"|after");
    assert_eq!(capture.finish(), b"before|a\rba [201~b|after");

    let capture = Capture::new(&rt, "\x1b[?2004h");
    assert_eq!(capture.paste("a\nb", false), AnyoneOk);
    assert_eq!(capture.paste("a\x1bXb", false), AnyoneUnsafe);
    assert_eq!(capture.paste("a\x1b[201~b", false), AnyoneUnsafe);
    assert_eq!(capture.paste("a\x1b[201~b", true), AnyoneOk);
    let paths = [
        "/tmp/plain.txt",
        "a b",
        "'x'",
        "a\"b",
        "$HOME",
        "`echo x`",
        "中文",
        "a\nb",
        "-dash",
        "-a b",
    ];
    let paths = paths.map(borrowed);
    assert_eq!(
        // SAFETY: the initialized array, its static strings and the live
        // runtime outlast the call; paths.len() counts entries.
        unsafe { anyone_session_paste_paths(rt.raw, capture.id, paths.as_ptr(), paths.len()) },
        AnyoneOk
    );
    assert_eq!(capture.finish(), concat!(
        "\x1b[200~a\nb\x1b[201~",
        "\x1b[200~a [201~b\x1b[201~",
        "\x1b[200~/tmp/plain.txt 'a b' ''\\''x'\\''' 'a\"b' '$HOME' '`echo x`' '中文' 'a\nb' ./-dash './-a b'\x1b[201~",
    ).as_bytes());

    let capture = Capture::new(&rt, "");
    let paths = [borrowed("a\nb")];
    // SAFETY: paths is a live array of one entry borrowing a static string,
    // and rt remains live through both calls.
    unsafe {
        assert_eq!(
            anyone_session_paste_paths(rt.raw, capture.id, paths.as_ptr(), 1),
            AnyoneUnsafe
        );
        assert_eq!(
            anyone_session_paste_paths_confirmed(rt.raw, capture.id, paths.as_ptr(), 1),
            AnyoneOk
        );
    }
    assert_eq!(capture.finish(), b"'a\rb'");
}

pub fn mixed_writes_from_two_threads() {
    let rt = Runtime::new(false);
    let capture = Capture::new(&rt, "");
    let raw = AtomicPtr::new(rt.raw);
    let id = capture.id;
    let (pressed, wait_for_press) = mpsc::sync_channel(0);
    let (wrote, wait_for_write) = mpsc::sync_channel(0);
    std::thread::scope(|scope| {
        let raw = &raw;
        scope.spawn(move || {
            let rt = raw.load(Ordering::Relaxed);
            for _ in 0..64 {
                let event = AnyoneKeyEvent {
                    action: ANYONE_KEY_PRESS,
                    key_code: 0,
                    modifiers: 0,
                    text: borrowed("a"),
                    unmodified: borrowed("a"),
                    composing: false,
                };
                // SAFETY: the scoped thread joins before the runtime owner
                // drops; this event is local and its text refers to literals.
                assert_eq!(unsafe { anyone_session_key(rt, id, &event) }, AnyoneOk);
                pressed.send(()).unwrap();
                wait_for_write.recv().unwrap();
            }
        });
        scope.spawn(move || {
            let rt = raw.load(Ordering::Relaxed);
            for _ in 0..64 {
                wait_for_press.recv().unwrap();
                assert_eq!(
                    // SAFETY: the scoped thread joins before the runtime
                    // owner drops, and the literal has one readable byte.
                    unsafe { anyone_session_write(rt, id, b"b".as_ptr(), 1) },
                    AnyoneOk
                );
                wrote.send(()).unwrap();
            }
        });
    });
    assert_eq!(capture.finish(), b"ab".repeat(64));
}

pub fn rejects_invalid_input() {
    let rt = Runtime::new(false);
    let capture = Capture::new(&rt, "");
    let id = capture.id;
    let mut event = AnyoneKeyEvent {
        action: 999,
        key_code: 0,
        modifiers: 0,
        text: borrowed("a"),
        unmodified: borrowed("a"),
        composing: false,
    };
    let bad = AnyoneText {
        ptr: b"\xff".as_ptr(),
        len: 1,
    };
    let long = "a".repeat(65);
    // SAFETY: rt is live, non-NULL events and text ranges are initialized
    // and readable through each call, and a NULL event is rejected before
    // borrowing it. Invalid UTF-8 is still a valid byte buffer.
    unsafe {
        assert_eq!(
            anyone_session_key(rt.raw, id, std::ptr::null()),
            AnyoneInvalidArgument
        );
        assert_eq!(
            anyone_session_key(rt.raw, id, &event),
            AnyoneInvalidArgument
        );
        event.action = ANYONE_KEY_PRESS;
        event.modifiers = 1 << 15;
        assert_eq!(
            anyone_session_key(rt.raw, id, &event),
            AnyoneInvalidArgument
        );
        event.modifiers = 0;
        event.text = bad;
        assert_eq!(
            anyone_session_key(rt.raw, id, &event),
            AnyoneInvalidArgument
        );
        event.text = borrowed(&long);
        assert_eq!(
            anyone_session_key(rt.raw, id, &event),
            AnyoneInvalidArgument
        );
        event.text = borrowed("a");
        event.unmodified = borrowed(&long);
        assert_eq!(
            anyone_session_key(rt.raw, id, &event),
            AnyoneInvalidArgument
        );
        assert_eq!(anyone_session_text(rt.raw, id, bad), AnyoneInvalidArgument);
        assert_eq!(
            anyone_session_paste(rt.raw, id, bad, false),
            AnyoneInvalidArgument
        );
        assert_eq!(
            anyone_session_paste_paths(rt.raw, id, &borrowed("x\0y"), 1),
            AnyoneInvalidArgument
        );
        assert_eq!(
            anyone_session_focus(rt.raw, u64::MAX, false),
            AnyoneUnknownSession
        );
    }
    assert!(capture.finish().is_empty());
}

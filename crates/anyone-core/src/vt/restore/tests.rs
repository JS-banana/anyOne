use super::*;
use crate::vt::input::{KeyEncoder, KeyEvent};

// libghostty-vt 1.0.2 modes.h: bit 15 distinguishes ANSI from DEC private.
const ANSI: &[u16] = &[2, 4, 12, 20];
const DEC: &[u16] = &[
    1, 3, 4, 5, 6, 7, 8, 9, 12, 25, 40, 45, 47, 66, 67, 69, 1000, 1002, 1003, 1004, 1005, 1006,
    1007, 1015, 1016, 1035, 1036, 1039, 1045, 1047, 1048, 1049, 2004, 2026, 2027, 2031, 2033, 2048,
    5522,
];

fn kitty(t: &Terminal) -> u8 {
    let mut flags = 0u8;
    // SAFETY: DATA_KITTY_KEYBOARD_FLAGS (8) writes a uint8_t to flags.
    let result =
        unsafe { ghostty_terminal_get(t.handle.as_ptr(), 8, ptr::from_mut(&mut flags).cast()) };
    assert_eq!(result, SUCCESS);
    flags
}

fn compare_keys(src: &Terminal, dst: &Terminal) {
    let mut keys = KeyEncoder::new().unwrap();
    for (code, mods, text, unmodified) in [
        (0x24, 1, "", ""),   // Shift+Enter
        (0x22, 2, "", "i"),  // Ctrl+I
        (0x07, 4, "x", "x"), // Alt+x
        (0x7b, 0, "", ""),   // left
        (0x7e, 0, "", ""),   // up
        (0x35, 0, "", ""),   // Escape
        (0x24, 2, "", ""),   // Ctrl+Enter
        (0x4c, 0, "", ""),   // keypad Enter
        (0x53, 0, "1", "1"), // keypad 1
    ] {
        let key = KeyEvent {
            action: 1,
            key_code: code,
            modifiers: mods,
            text: text.into(),
            unmodified: unmodified.into(),
            composing: false,
        };
        let before = keys.key(src, &key).unwrap();
        assert_eq!(
            keys.key(dst, &key).unwrap(),
            before,
            "key {code:#x}, mods {mods}"
        );
    }
}

#[test]
fn restores_modes_keys_and_effects_on_both_screens() {
    for alt in [false, true] {
        for (cursor, style, blink) in [
            (1, 1, true),
            (2, 1, false),
            (3, 2, true),
            (4, 2, false),
            (5, 0, true),
            (6, 0, false),
        ] {
            let mut src = Terminal::new(80, 24).unwrap();
            if alt {
                src.write(b"\x1b[=1;1u\x1b[?1049h\x1b[=5;1u");
            }
            let mouse = [1000, 1002, 1003][(cursor - 1) % 3];
            src.write(format!(
                "\x1b[>4;2m\x1b[?{mouse}h\x1b[?1006h\x1b[?1004h\x1b[?2004h\x1b[?1h\x1b=\x1b[?25l\x1b[{cursor} q"
            ).as_bytes());
            src.write(concat!(
                "\x1b[1;31;44m字\x1b[0m\x1b[3;5r\x1b(0",
                "\x1b]2;Ti\u{202e}tle\u{0085}\u{2068}\x07",
                "\x1b]7501;state=blocked:kind=question:app=test:progress=23:msg=Ojs9IOS4reaWhz8=\x07",
            ).as_bytes());
            assert!(src.at_ground());
            assert_eq!(src.alternate_screen(), alt);
            assert_eq!(kitty(&src), if alt { 5 } else { 0 });
            assert!(src.mode(mouse) && src.mode(1006) && !src.mode(25));
            let status = src.drain().status.unwrap().unwrap();
            assert_eq!(status.message, ":;= 中文?");
            assert_eq!(status.progress, 23);

            let bytes = src.restore_bytes(Some(&status)).unwrap();
            assert!(bytes.len() <= MAX_RESTORE);
            assert!(
                bytes
                    .windows(5)
                    .any(|w| w == [0x1b, b'[', b'0' + cursor as u8, b' ', b'q'])
            );
            assert!(!bytes.windows(6).any(|w| w == b"\x1b[3;5r"));
            assert!(bytes.windows(3).any(|w| w == "字".as_bytes()));
            let mut dst = Terminal::new(80, 24).unwrap();
            dst.write(&bytes);
            assert!(dst.at_ground());
            assert_eq!(dst.alternate_screen(), alt);
            for mode in DEC.iter().copied().chain(ANSI.iter().map(|n| n | 0x8000)) {
                assert_eq!(
                    dst.mode(mode),
                    src.mode(mode),
                    "mode {mode:#x}, alt={alt}, cursor={cursor}"
                );
            }
            assert_eq!(kitty(&dst), kitty(&src));
            assert_eq!(src.restore_cursor().unwrap(), (style, blink));
            assert_eq!(dst.restore_cursor().unwrap(), (style, blink));
            assert_eq!(dst.title().as_deref(), Some("Title"));
            let effects = dst.drain();
            assert_eq!(effects.bells, 0);
            assert_eq!(effects.status, Some(Some(status)));
            assert!(dst.screen_text().unwrap().trim().is_empty());
            compare_keys(&src, &dst);
            dst.write(b"q");
            assert!(
                dst.screen_text().unwrap().starts_with('─'),
                "active charset was not restored"
            );
        }
    }
}

#[test]
fn omits_absent_status_fields_and_rejects_oversized_payloads() {
    let mut src = Terminal::new(1, 1).unwrap();
    src.write(b"\x1b[31mZ\x1b]7501;state=working:progress=0\x07");
    let mut status = src.drain().status.unwrap().unwrap();
    assert!(status.app.is_empty() && status.message.is_empty());
    #[repr(C)]
    struct Text {
        ptr: *const u8,
        len: usize,
    }
    let raw = "a\x07b\x1bc\u{202e}d";
    let title = Text {
        ptr: raw.as_ptr(),
        len: raw.len(),
    };
    // SAFETY: OPT_TITLE (10) copies the borrowed GhosttyString during this call.
    let result = unsafe {
        crate::vt::ghostty_terminal_set(src.handle.as_ptr(), 10, ptr::from_ref(&title).cast())
    };
    assert_eq!(result, SUCCESS);
    let bytes = src.restore_bytes(Some(&status)).unwrap();
    assert!(bytes.ends_with(b"\x1b]2;abcd\x1b\\\x1b]7501;state=working:progress=0\x1b\\"));
    let mut dst = Terminal::new(1, 1).unwrap();
    dst.write(&bytes);
    let effects = dst.drain();
    assert_eq!(effects.bells, 0);
    assert_eq!(effects.status, Some(Some(status.clone())));
    assert_eq!(dst.title().as_deref(), Some("abcd"));
    assert_eq!(dst.screen_text().unwrap(), "");
    assert!(dst.at_ground());

    status.message = "x".repeat(MAX_RESTORE);
    assert_eq!(
        src.restore_bytes(Some(&status)),
        Err(RestoreError::TooLarge)
    );
    let none = src.restore_bytes(None).unwrap();
    assert!(!none.windows(7).any(|w| w == b"\x1b]7501;"));
}

#[test]
#[ignore = "release mode-snapshot benchmark on a 200×50 alternate screen"]
fn bench_restore() {
    use std::{hint::black_box, time::Instant};

    let mut t = Terminal::new(200, 50).unwrap();
    t.write(b"\x1b[?1049h\x1b[=5;1u\x1b[?2004h\x1b[?1006h\x1b[6 q\x1b]2;benchmark\x07\x1b]7501;state=working:app=bench:progress=23\x07");
    let status = t.drain().status.unwrap().unwrap();
    let mut repaint = b"\x1b[H\x1b[31m".to_vec();
    for row in 0..50 {
        if row != 0 {
            repaint.extend_from_slice(b"\r\n");
        }
        repaint.extend_from_slice(&[b'x'; 199]);
    }
    t.write(&repaint);
    let size = t.restore_bytes(Some(&status)).unwrap().len();
    let mut samples = Vec::with_capacity(2000);
    for _ in 0..2000 {
        t.write(&repaint); // Make every row dirty, but time only the snapshot.
        let start = Instant::now();
        let bytes = black_box(t.restore_bytes(Some(&status)).unwrap());
        samples.push(start.elapsed());
        assert_eq!(bytes.len(), size);
    }
    samples.sort_unstable();
    let micros = |p: usize| samples[(p * samples.len()).div_ceil(100) - 1].as_secs_f64() * 1e6;
    println!(
        "restore: {} samples, alternate 200×50 with all rows dirty, {size} bytes; P50={:.2} µs, P99={:.2} µs",
        samples.len(),
        micros(50),
        micros(99)
    );
}

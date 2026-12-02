use super::{frames::*, *};
use crate::vt::HOLD_LIMIT;

#[test]
fn restore_checks_rate_limit_deduplicate_and_ignore_daemon_errors() {
    let uuid = test_uuid();
    let home = temp();
    let shared = Shared {
        queue: kqueue::Queue::new().unwrap(),
        inbox: Mutex::default(),
        atlas: Mutex::default(),
    };
    let (mut driver, mut peer) = driver(&shared, home.path());
    let callback: &Callback = &|_, _| {};
    let id = inject_attach(&mut driver, &mut peer, SIZE, 2, callback);
    let start = Instant::now();
    driver.output(uuid, 0, b"a", callback);
    assert_eq!(
        driver
            .sessions
            .get_mut(&id)
            .unwrap()
            .tick(id, callback, start),
        (None, None)
    );
    driver.output(uuid, 1, b"b", callback);
    let (_, initial) = driver
        .sessions
        .get_mut(&id)
        .unwrap()
        .tick(id, callback, start);
    let Request::Restore {
        request_id,
        uuid: actual,
        at: 2,
        bytes,
    } = initial.unwrap()
    else {
        panic!("expected restore at replay boundary")
    };
    assert_eq!(actual, uuid);
    assert!(bytes.len() <= protocol::MAX_RESTORE);
    driver.message(
        Message::Error {
            request_id,
            code: ErrorCode::TooLarge,
            message: "test rejection".into(),
        },
        callback,
    );
    assert_eq!(driver.restore_errors, 1);
    assert!(!driver.sessions[&id].write_closed && driver.sessions[&id].summary.exit.is_none());

    // Keep changing the snapshot throughout a burst and use a deterministic clock.
    let mut at = 2;
    let mut sent = 1;
    for ms in (10..1000).step_by(10) {
        let input = format!("\x1b]2;title-{ms}\x07");
        driver.output(uuid, at, input.as_bytes(), callback);
        at += input.len() as u64;
        let (_, frame) = driver.sessions.get_mut(&id).unwrap().tick(
            id,
            callback,
            start + Duration::from_millis(ms),
        );
        if let Some(Request::Restore { at: actual, .. }) = frame {
            assert_eq!(actual, at);
            assert_eq!(ms % 250, 0);
            sent += 1;
        }
    }
    assert_eq!(sent, 4, "4 checks can send in [0, 1s)");
    let s = driver.sessions.get_mut(&id).unwrap();
    let (_, tail) = s.tick(id, callback, start + Duration::from_secs(1));
    assert!(matches!(tail, Some(Request::Restore { at: actual, .. }) if actual == at));
    driver.output(uuid, at, b"\x1b[0m", callback);
    assert_eq!(
        driver.sessions.get_mut(&id).unwrap().tick(
            id,
            callback,
            start + Duration::from_millis(1250)
        ),
        (None, None)
    );
}

#[test]
fn restore_waits_for_ground_and_times_out_a_synchronized_frame() {
    let uuid = test_uuid();
    let callback: &Callback = &|_, _| {};
    for partial in [b"\x1b[?20".as_slice(), b"\x1b]2;incomplete", b"\xe4\xb8"] {
        let mut s = Session::new(
            Some(uuid),
            Arc::new(Mutex::new(Driver::terminal(SIZE).unwrap())),
            SIZE,
        );
        let effects = s.feed(partial);
        let start = Instant::now();
        s.effects(effects, start, true);
        s.mark_restore_pending();
        let retry = start + Duration::from_millis(250);
        assert_eq!(s.tick(1, callback, start), (Some(retry), None));
        assert_eq!(s.tick(1, callback, retry), (None, None));
        let effects = s.feed(b"\x18\x1b[?2004h"); // Cancel the partial sequence, then return to ground.
        s.effects(effects, retry, true);
        s.mark_restore_pending();
        assert!(
            s.tick(1, callback, retry + Duration::from_millis(250))
                .1
                .is_some()
        );
    }

    for end_early in [false, true] {
        let mut s = Session::new(
            Some(uuid),
            Arc::new(Mutex::new(Driver::terminal(SIZE).unwrap())),
            SIZE,
        );
        let effects = s.feed(b"\x1b[?2026h\x1b[?25l");
        let held_since = effects.held_since.unwrap();
        let due = held_since + HOLD_LIMIT;
        s.effects(effects, held_since, true);
        s.mark_restore_pending();
        assert_eq!(s.tick(1, callback, held_since), (Some(due), None));
        assert_eq!(
            s.tick(1, callback, due - Duration::from_millis(1)),
            (Some(due), None)
        );
        if end_early {
            let effects = s.feed(b"\x1b[?25h\x1b[?2026l");
            let now = held_since + Duration::from_millis(50);
            s.effects(effects, now, true);
            s.mark_restore_pending();
            assert!(s.tick(1, callback, now).1.is_some());
        } else {
            assert!(s.tick(1, callback, due).1.is_some());
        }
    }
}

#[test]
fn trailing_snapshot_restores_truncated_alt_screen_and_kitty_input() {
    let daemon = Embedded::with_ring_capacity(MAX_DATA);
    let home = daemon.home.path();
    let rt = daemon.runtime(Box::new(|_, _| {}));
    let (id, uuid) = spawn(
        &rt,
        home,
        &[
            "/bin/sh",
            "-c",
            r#"
        /bin/stty raw -echo
        printf 'primary'
        /bin/sleep .02
        printf '\033[?1049h\033[=5;1u\033[?2004h\033[?1004h\033[?1000h\033[?1002h\033[?1003h\033[?1006halt-ready'
        /bin/sleep .30
        : > quiet
        while [ ! -f flood ]; do /bin/sleep .01; done
        /usr/bin/yes 'plain output' 2>/dev/null | /usr/bin/head -c 131072
        printf '\r\nretained'
        exec /bin/cat >capture
    "#,
        ],
    );
    screen_has(&rt, id, "alt-ready");
    eventually(|| home.join("quiet").exists());
    // Flood only after disconnect: later live output must not rescue a
    // missing tail check. The small ring then evicts all the original modes.
    drop(rt);
    fs::write(home.join("flood"), b"").unwrap();
    let mut peer = observer(home);
    let prefix_len = b"primary\x1b[?1049h\x1b[=5;1u\x1b[?2004h\x1b[?1004h\x1b[?1000h\x1b[?1002h\x1b[?1003h\x1b[?1006halt-ready".len();
    let tail = (prefix_len + 2 * MAX_DATA + b"\r\nretained".len()) as u64;
    eventually(|| {
        snapshot(&mut peer, uuid).is_some_and(|s| s.head > prefix_len as u64 && s.tail == tail)
    });
    send(
        &mut peer,
        Request::Attach {
            request_id: 3,
            uuid,
            from: 0,
        },
    )
    .unwrap();
    let Message::Attached {
        truncated: true,
        restore,
        ..
    } = recv(&mut peer).unwrap()
    else {
        panic!("expected truncated history")
    };
    for seq in [
        b"\x1b[?1049h".as_slice(),
        b"\x1b[=5;1u",
        b"\x1b[?2004h",
        b"\x1b[?1006h",
    ] {
        assert!(
            restore.windows(seq.len()).any(|w| w == seq),
            "missing {seq:?} in {restore:?}"
        );
    }
    drop(peer);

    let (callback, rx) = events();
    let rt = daemon.runtime(callback);
    let id = rt.attach(uuid, SIZE).unwrap();
    observe(&rx, |event| {
        matches!(event, Seen::Summary(session, _) if session == id).then_some(())
    });
    screen_has(&rt, id, "retained");
    {
        let screen = rt.screen(id).unwrap();
        let mut t = screen.lock().unwrap();
        assert!(t.alternate_screen());
        assert!(t.mouse_mode().motion);
        assert_eq!(t.focus(true).unwrap(), b"\x1b[I");
        assert_eq!(
            t.paste(b"word", false).ok().unwrap(),
            b"\x1b[200~word\x1b[201~"
        );
        t.write(b"\x1b[?1000$p\x1b[?1002$p\x1b[?1003$p\x1b[?1006$p");
        assert_eq!(
            t.drain().replies.concat(),
            b"\x1b[?1000;1$y\x1b[?1002;1$y\x1b[?1003;1$y\x1b[?1006;1$y"
        );
    }
    rt.key(id, shift_enter()).unwrap();
    file_is(&home.join("capture"), b"\x1b[13;2u");
    rt.close(id).unwrap();
}

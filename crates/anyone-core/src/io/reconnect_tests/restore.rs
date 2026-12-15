use super::{frames::*, runtime::RestoreQueued, *};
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
    // Isolate the restore deadline from background scrollback maintenance.
    driver.command(Command::Visible(id, true), callback);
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

    // A mode change alone has no summary timer to service the restore tail.
    let mode = b"\x1b[?2004h";
    driver.output(uuid, 2, mode, callback);
    assert_eq!(
        driver
            .sessions
            .get_mut(&id)
            .unwrap()
            .tick(id, callback, start + Duration::from_millis(10),),
        (Some(start + Duration::from_millis(250)), None)
    );

    // Keep changing the snapshot throughout a burst and use a deterministic clock.
    let mut at = 2 + mode.len() as u64;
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
            Arc::new(Mutex::new(
                Driver::terminal(SIZE, &Default::default()).unwrap(),
            )),
            SIZE,
        );
        // A visible session has no competing compression deadline.
        s.visible = true;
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
            Arc::new(Mutex::new(
                Driver::terminal(SIZE, &Default::default()).unwrap(),
            )),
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

fn observe_restores(rt: &Runtime) -> Receiver<RestoreQueued> {
    let (send, recv) = mpsc::channel();
    rt.shared.inbox.lock().unwrap().restore_observer = Some(send);
    recv
}

fn wait_for_restore(rx: &Receiver<RestoreQueued>, id: u64, at: u64) -> bool {
    let until = Instant::now() + WAIT;
    loop {
        let snapshot = rx
            .recv_timeout(until.saturating_duration_since(Instant::now()))
            .unwrap_or_else(|error| panic!("expected Restore for session {id} at {at}: {error}"));
        if (snapshot.id, snapshot.at) == (id, at) {
            return snapshot.timer_woke;
        }
    }
}

#[test]
fn trailing_snapshot_restores_truncated_alt_screen_and_kitty_input() {
    const PRIMARY: &[u8] = b"primary\x1b]2;primary\x07";
    const ALT: &[u8] = b"\x1b[?2026h\x1b[?1049h\x1b[=5;1u\x1b[?2004h\x1b[?1004h\x1b[?1000h\x1b[?1002h\x1b[?1003h\x1b[?1006halt-ready";
    let daemon = Embedded::with_ring_capacity(MAX_DATA);
    let home = daemon.home.path();
    let (callback, rx) = events();
    let rt = daemon.runtime(callback);
    let restores = observe_restores(&rt);
    let (id, uuid) = spawn(
        &rt,
        home,
        &[
            "/bin/sh",
            "-c",
            r#"
        /bin/stty raw -echo
        printf 'primary\033]2;primary\007'
        /bin/dd bs=1 count=1 of=/dev/null 2>/dev/null || exit 2
        printf '\033[?2026h\033[?1049h\033[=5;1u\033[?2004h\033[?1004h\033[?1000h\033[?1002h\033[?1003h\033[?1006halt-ready'
        while [ ! -f flood ]; do /bin/sleep .01; done
        /usr/bin/yes 'plain output' 2>/dev/null | /usr/bin/head -c 131072
        printf '\r\nretained'
        exec /bin/cat >capture
    "#,
        ],
    );
    wait_for_restore(&restores, id, PRIMARY.len() as u64);
    // A List reply on this socket fences earlier queued Restore frames.
    assert_eq!(list(&rt, &rx)[0].tail, PRIMARY.len() as u64);
    rt.write(id, b"x").unwrap();

    let prefix_len = PRIMARY.len() + ALT.len();
    // The synchronized frame forces a tail check even if the test thread
    // was descheduled for >250 ms before releasing the child. Since it goes
    // silent with the hold active, no later Output can trigger the snapshot.
    assert!(
        wait_for_restore(&restores, id, prefix_len as u64),
        "expected a timer-driven snapshot"
    );
    assert_eq!(list(&rt, &rx)[0].tail, prefix_len as u64);
    // Flood only after disconnect: later live output must not rescue a
    // missing tail check. The small ring then evicts all the original modes.
    drop(rt);
    fs::write(home.join("flood"), b"").unwrap();
    let mut peer = observer(home);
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

#[test]
fn restore_preserves_visible_dirty_rows() {
    use crate::ffi::{AnyoneRuntime, anyone_render_frame};
    use AnyoneRenderResult::{AnyoneDrawn, AnyoneUnchanged};
    const FIRST: &[u8] = b"first\r\nlast\x1b[H\x1b]2;restore-ready\x07";
    const CHANGED: &[u8] = b"\x1b[2;1HZ\x1b[H\x1b]2;restore-changed\x07";

    let daemon = Embedded::new();
    let (callback, rx) = events();
    let rt = daemon.runtime(callback);
    let restores = observe_restores(&rt);
    let (id, _) = spawn(
        &rt,
        daemon.home.path(),
        &[
            "/bin/sh",
            "-c",
            r#"
        /bin/stty -echo -opost
        printf 'first\r\nlast\033[H\033]2;restore-ready\007'
        IFS= read -r go || exit 2
        printf '\033[2;1HZ\033[H\033]2;restore-changed\007'
        exec /bin/cat >/dev/null
    "#,
        ],
    );
    // Snapshot an untouched hidden session, then exercise its first visible frame.
    wait_for_restore(&restores, id, FIRST.len() as u64);
    rt.visible(id, true).unwrap();
    observe(&rx, |event| {
        matches!(event, Seen::Dirty(session) if session == id).then_some(())
    });
    rt.reset_glyphs(32, 32);

    let mut cells = [AnyoneRenderCell::default(); 80 * 24];
    let mut frame = AnyoneFrame::default();
    let draw = |handle: &AnyoneRuntime, cells: &mut [AnyoneRenderCell], frame: &mut AnyoneFrame| {
        // SAFETY: the runtime and disjoint output buffers are live, and only this thread renders.
        unsafe { anyone_render_frame(handle, id, cells.as_mut_ptr(), size_of_val(cells), frame) }
    };
    let handle = AnyoneRuntime::from_test_runtime(rt);
    assert_eq!(draw(&handle, &mut cells, &mut frame), AnyoneDrawn);
    let first_slots = (cells[0].slot, cells[80].slot);
    assert!(first_slots.0 != 0 && first_slots.1 != 0);
    assert_eq!(draw(&handle, &mut cells, &mut frame), AnyoneUnchanged);

    let go = b"go\n";
    // SAFETY: handle is live and the command reads the three-byte literal during the call.
    let write = unsafe { crate::ffi::anyone_session_write(&handle, id, go.as_ptr(), go.len()) };
    assert_eq!(write, crate::ffi::AnyoneStatus::AnyoneOk);
    wait_for_restore(&restores, id, (FIRST.len() + CHANGED.len()) as u64);
    // The cursor returned to its old position. An existing glyph on the
    // first row and the new glyph on the second must both survive Restore.
    assert_eq!(draw(&handle, &mut cells, &mut frame), AnyoneDrawn);
    assert_eq!(cells[0].slot, first_slots.0);
    assert!(cells[80].slot != 0 && cells[80].slot != first_slots.1);
    // SAFETY: handle owns the runtime and this is its session.
    let close = unsafe { crate::ffi::anyone_session_close(&handle, id) };
    assert_eq!(close, crate::ffi::AnyoneStatus::AnyoneOk);
}

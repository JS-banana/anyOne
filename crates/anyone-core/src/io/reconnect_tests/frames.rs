use super::*;
use crate::vt::input::{KEY_RESERVATION, PASTE_FRAMING};

fn output(uuid: Uuid, offset: u64, bytes: &[u8]) -> Message {
    Message::Output {
        uuid,
        offset,
        bytes: bytes.to_vec(),
    }
}

pub(super) fn assert_quiet(peer: &mut UnixStream) {
    peer.set_nonblocking(true).unwrap();
    assert_eq!(
        peer.read(&mut [0]).unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    peer.set_nonblocking(false).unwrap();
}

#[test]
fn a_single_output_frame_switches_effects_and_releases_deferred_input_at_end() {
    let uuid = test_uuid();
    let home = temp();
    let listener = bind(home.path());
    let (callback, rx) = events();
    let rt = Arc::new(Runtime::start(callback, None, Some(home.path().into())).unwrap());
    let attach = {
        let rt = Arc::clone(&rt);
        thread::spawn(move || rt.attach(uuid, SIZE))
    };
    let mut peer = accept(&listener);
    assert!(matches!(request(&mut peer), Request::Hello { .. }));
    respond(
        &mut peer,
        Message::Hello {
            request_id: 1,
            protocol: protocol::VERSION,
            daemon_version: "test".into(),
            pid: 42,
            alive_sessions: 1,
        },
    );
    let Request::Attach {
        request_id,
        uuid: requested,
        from: 0,
    } = request(&mut peer)
    else {
        panic!("expected attach from zero")
    };
    assert_eq!(requested, uuid);

    let before = b"partial\x1b]7501;state=blocked:kind=permission:app=test\x07\x1b[?1003h";
    let history = concat!(
        "\x1b[c\x1b[6n\x1b[?1004$p\x1b[>q\x1b[?u\x1b[?2048h",
        "\x1b]4;0;?\x07\x1b]10;?\x07\x1b]11;?\x07\x1b]7501;?\x07",
        "\x07\x1b]777;notify;history;not sent\x07\x1b]52;c;aGlzdG9yeQ==\x07",
        "\x1b[>5u\x1b[?1004h\x1b[?2004h\x1b]7501;state=idle:app=test\x07",
        // One live query also straddles the boundary. It is answered because
        // its final byte was not present at attach time.
        "\x1b[H\x1b[6"
    )
    .as_bytes();
    let live = b"n\x1b]777;notify;live;delivered\x07\x1b]52;c;bGl2ZQ==\x07\x07";
    let end = (history.len() + before.len()) as u64;
    respond(
        &mut peer,
        Message::Attached {
            request_id,
            uuid,
            pid: 42,
            size: SIZE,
            start: 0,
            end,
            truncated: false,
            restore: Vec::new(),
            exit: None,
        },
    );
    let id = attach.join().unwrap().unwrap();
    rt.visible(id, true).unwrap();
    respond(&mut peer, output(uuid, 0, before));
    screen_has(&rt, id, "partial");
    rt.reset_glyphs(64, 64);
    assert_eq!(
        rt.render_frame(id, &mut [], &mut AnyoneFrame::default()),
        AnyoneRenderResult::AnyoneUnchanged
    );

    rt.write(id, b"raw").unwrap();
    rt.key(id, shift_enter()).unwrap();
    rt.focus(id, true).unwrap();
    rt.text(id, "text".into()).unwrap();
    let paste = {
        let rt = Arc::clone(&rt);
        thread::spawn(move || rt.paste(id, "word".into(), false))
    };
    let reserved = 3 + KEY_RESERVATION + 3 + 4 + PASTE_FRAMING + 4;
    eventually(|| rt.shared.inbox.lock().unwrap().sessions[&id].pending == reserved);
    rt.selection_text(id).unwrap(); // Fences processing of the queued commands.
    assert_eq!(
        rt.shared.inbox.lock().unwrap().sessions[&id].pending,
        reserved
    );
    assert_eq!(rt.write(id, &vec![0; WRITE_LIMIT]), Err(Error::QueueFull));
    assert_quiet(&mut peer);
    assert!(rx.try_recv().is_err(), "partial replay published an event");

    // Deliberately one Output frame, not two adjacent frames at the boundary.
    respond(
        &mut peer,
        output(uuid, before.len() as u64, &[history, live].concat()),
    );
    assert_eq!(paste.join().unwrap(), Ok(()));
    assert!(
        matches!(rx.recv_timeout(WAIT).unwrap(), Seen::Mouse(session, mode) if session == id && mode.reporting)
    );
    let Seen::Summary(_, history) = rx.recv_timeout(WAIT).unwrap() else {
        panic!("expected replay summary")
    };
    assert_eq!(history.status.unwrap().state, 0);
    assert_eq!(history.bells, 0);
    assert!(history.notifications.is_empty() && history.clipboard.is_none());
    assert_eq!((history.dropped_replies, history.dropped_clipboard), (0, 0));
    assert!(matches!(rx.recv_timeout(WAIT).unwrap(), Seen::Dirty(session) if session == id));
    let summary = observe(&rx, |event| match event {
        Seen::Summary(_, s) => Some(s),
        _ => None,
    });
    assert_eq!(summary.notifications[0].note.body, "delivered");
    assert_eq!(summary.clipboard.as_deref(), Some("live"));
    assert_eq!(summary.bells, 1);
    let expected = b"raw\x1b[13;2u\x1b[Itext\x1b[200~word\x1b[201~\x1b[1;1R";
    let mut actual = Vec::new();
    let mut restored = false;
    while actual.len() < expected.len() || !restored {
        match request(&mut peer) {
            Request::Input {
                uuid: target,
                bytes,
                ..
            } => {
                assert_eq!(target, uuid);
                actual.extend(bytes);
            }
            Request::Restore {
                uuid: target, at, ..
            } if !restored => {
                assert_eq!((target, at), (uuid, end + live.len() as u64));
                restored = true;
            }
            other => panic!("expected live input or restore, got {other:?}"),
        }
    }
    assert_eq!(actual, expected);
    assert_quiet(&mut peer);
}

pub(super) fn driver<'a>(shared: &'a Shared, home: &Path) -> (Driver<'a>, UnixStream) {
    let mut driver = Driver::new(shared, None, Some(home.into()), None);
    let (stream, peer) = UnixStream::pair().unwrap();
    peer.set_read_timeout(Some(WAIT)).unwrap();
    stream.set_nonblocking(true).unwrap();
    driver.socket = Some(Socket::new(stream, &shared.queue).unwrap());
    (driver, peer)
}

pub(super) fn flush(driver: &mut Driver<'_>) {
    driver
        .socket
        .as_mut()
        .unwrap()
        .send_round(&driver.shared.queue, true)
        .unwrap();
}

pub(super) fn inject_attach(
    driver: &mut Driver<'_>,
    peer: &mut UnixStream,
    target: Size,
    end: u64,
    callback: &Callback,
) -> u64 {
    let uuid = test_uuid();
    let (reply, result) = mpsc::sync_channel(1);
    driver.attach(
        uuid,
        target,
        Default::default(),
        super::AttachReply::Blocking(reply),
        callback,
    );
    flush(driver);
    let Request::Attach {
        request_id,
        from: 0,
        uuid: requested,
    } = request(peer)
    else {
        panic!("expected attach")
    };
    assert_eq!(uuid, requested);
    driver.message(
        Message::Attached {
            request_id,
            uuid,
            pid: 42,
            size: SIZE,
            start: 0,
            end,
            truncated: false,
            restore: vec![],
            exit: None,
        },
        callback,
    );
    result.try_recv().unwrap().unwrap()
}

#[test]
fn lagged_replaces_screen_and_reattaches_both_during_replay_and_live() {
    let uuid = test_uuid();
    for (during_replay, switch_before_lag) in [(true, false), (false, false), (false, true)] {
        let home = temp();
        let rt = Runtime {
            shared: Arc::new(Shared {
                queue: kqueue::Queue::new().unwrap(),
                inbox: Mutex::default(),
                atlas: Mutex::default(),
            }),
            id: thread::current().id(),
            thread: Mutex::new(None),
        };
        let shared = &*rt.shared;
        let (mut driver, mut peer) = driver(shared, home.path());
        let (callback, rx) = events();
        let first = b"old\x1b]2;obsolete\x07\x1b]7501;state=working:app=test\x07";
        let at = first.len() as u64;
        let id = inject_attach(
            &mut driver,
            &mut peer,
            SIZE,
            at + u64::from(during_replay),
            &*callback,
        );
        driver.message(output(uuid, 0, first), &*callback);
        let (paste_reply, paste_result) = mpsc::sync_channel(1);
        let mut frame = AnyoneFrame::default();
        let mut cells = [MaybeUninit::<AnyoneRenderCell>::uninit(); 80 * 24];
        if during_replay {
            driver.input(id, Input::Paste("drop".into(), false, paste_reply));
        } else {
            rt.reset_glyphs(64, 64);
            assert_eq!(
                rt.render_frame(id, &mut cells, &mut frame),
                AnyoneRenderResult::AnyoneDrawn
            );
            assert!(frame.missing_count > 0);
            if switch_before_lag {
                let other = driver.replay(Vec::new(), SIZE).unwrap();
                assert_eq!(
                    rt.render_frame(other, &mut cells, &mut AnyoneFrame::default()),
                    AnyoneRenderResult::AnyoneDrawn
                );
            }
        }
        driver.write(id, b"discard".to_vec(), true);
        let old = Arc::downgrade(&driver.sessions[&id].screen);
        driver.message(Message::Lagged { uuid, at }, &*callback);
        let session = &driver.sessions[&id];
        assert!(!std::ptr::eq(old.as_ptr(), Arc::as_ptr(&session.screen)));
        assert!(session.summary.title.is_empty() && session.summary.status.is_none());
        assert!(session.replaying());
        {
            let inbox = shared.inbox.lock().unwrap();
            let access = &inbox.sessions[&id];
            assert!(!access.writable);
            assert_eq!(access.pending, 0);
            assert!(Arc::ptr_eq(&session.screen, &access.screen));
        }
        if during_replay {
            assert_eq!(paste_result.try_recv(), Ok(Err(Error::NotRunning)));
        }
        assert!(
            old.upgrade().is_none(),
            "glyphs must not pin the old screen"
        );
        if !during_replay && !switch_before_lag {
            // SAFETY: there was no newer frame or atlas reset. The atlas
            // owns the glyph payload even though lagged dropped the VT.
            let glyph = unsafe { &*frame.missing };
            // SAFETY: this text is owned by the same live glyph payload.
            let text = unsafe { std::slice::from_raw_parts(glyph.text.ptr, glyph.text.len) };
            assert_eq!(text, b"o");
        }
        flush(&mut driver);
        let Request::Attach {
            request_id,
            uuid: retry_uuid,
            from,
        } = request(&mut peer)
        else {
            panic!("expected reattach, not old input")
        };
        assert_eq!((retry_uuid, from), (uuid, at));
        assert_quiet(&mut peer);
        while rx.try_recv().is_ok() {}
        let next = b"recovered\x1b]2;new title\x07";
        let start = at + 1;
        driver.message(
            Message::Attached {
                request_id,
                uuid,
                pid: 42,
                size: SIZE,
                start,
                end: start + next.len() as u64,
                truncated: true,
                restore: b"\x1b[?1004h".to_vec(),
                exit: None,
            },
            &*callback,
        );
        driver.message(output(uuid, start, next), &*callback);
        let s = &driver.sessions[&id];
        assert_eq!(
            s.screen.lock().unwrap().screen_text().unwrap().trim_end(),
            "recovered"
        );
        let summary = observe(&rx, |ev| match ev {
            Seen::Summary(_, s) => Some(s),
            _ => None,
        });
        assert_eq!(summary.title, "new title");
        assert!(summary.status.is_none() && summary.exit.is_none() && !summary.io_error);
        assert!(shared.inbox.lock().unwrap().sessions[&id].writable);
    }
}

#[test]
fn resident_host_resize_skips_same_size_and_in_band_report() {
    let home = temp();
    let shared = Shared {
        queue: kqueue::Queue::new().unwrap(),
        inbox: Mutex::default(),
        atlas: Mutex::default(),
    };
    let (mut driver, mut peer) = driver(&shared, home.path());
    let enable = b"\x1b[?2048h";
    let id = inject_attach(&mut driver, &mut peer, SIZE, 0, &|_, _| {});
    driver.message(output(test_uuid(), 0, enable), &|_, _| {});
    let session = driver.sessions.get_mut(&id).unwrap();
    assert!(!session.replaying() && session.redraw.is_none());
    session.visible = true;
    shared.inbox.lock().unwrap().commands.clear();
    driver.command(Command::Resize(id, SIZE), &|_, _| {});
    flush(&mut driver);
    assert_quiet(&mut peer);
    assert!(shared.inbox.lock().unwrap().commands.is_empty());
    assert!(driver.sessions[&id].dirty_due.is_none());

    let changed = Size {
        cols: SIZE.cols + 1,
        ..SIZE
    };
    driver.command(Command::Resize(id, changed), &|_, _| {});
    flush(&mut driver);
    assert!(matches!(request(&mut peer), Request::Resize { size, .. } if size == changed));
    assert!(driver.sessions[&id].dirty_due.is_some());
    assert!(shared.inbox.lock().unwrap().commands.iter().any(|command| {
        matches!(command, Command::Write(session, bytes, false) if *session == id && bytes.starts_with(b"\x1b[48;"))
    }));
}

#[test]
fn replay_done_waits_for_synchronized_output_before_dirty() {
    let uuid = test_uuid();
    let home = temp();
    let shared = Shared {
        queue: kqueue::Queue::new().unwrap(),
        inbox: Mutex::default(),
        atlas: Mutex::default(),
    };
    let (mut driver, mut peer) = driver(&shared, home.path());
    let (callback, rx) = events();
    let history = b"\x1b[?2026hheld";
    let end = history.len() as u64;
    let id = inject_attach(&mut driver, &mut peer, SIZE, end, &*callback);
    driver.command(Command::Visible(id, true), &*callback);
    driver.message(output(uuid, 0, history), &*callback);
    driver
        .sessions
        .get_mut(&id)
        .unwrap()
        .tick(id, &*callback, Instant::now());
    assert!(matches!(rx.try_recv().unwrap(), Seen::Mouse(session, _) if session == id));
    assert!(matches!(rx.try_recv().unwrap(), Seen::Summary(session, _) if session == id));
    assert!(
        rx.try_recv().is_err(),
        "replay must respect the live sync hold"
    );
    driver.message(output(uuid, end, b"\x1b[?2026l"), &*callback);
    driver
        .sessions
        .get_mut(&id)
        .unwrap()
        .tick(id, &*callback, Instant::now());
    assert!(matches!(rx.try_recv().unwrap(), Seen::Dirty(session) if session == id));
}

#[test]
fn stale_input_credits_do_not_release_new_attachment_reservations() {
    let uuid = test_uuid();
    let home = temp();
    let shared = Shared {
        queue: kqueue::Queue::new().unwrap(),
        inbox: Mutex::default(),
        atlas: Mutex::default(),
    };
    let (mut driver, mut peer) = driver(&shared, home.path());
    let callback: &Callback = &|_, _| {};
    let id = inject_attach(&mut driver, &mut peer, SIZE, 0, callback);
    let pending = || shared.inbox.lock().unwrap().sessions[&id].pending;
    let reserve = |bytes| {
        shared
            .inbox
            .lock()
            .unwrap()
            .sessions
            .get_mut(&id)
            .unwrap()
            .pending += bytes
    };
    let ack = |driver: &mut Driver<'_>, bytes| {
        driver.message(Message::InputFlushed { uuid, bytes }, callback)
    };

    reserve(64 + 32);
    let [_, rejected] = [64, 32].map(|len| {
        driver.write(id, vec![b'x'; len], true);
        flush(&mut driver);
        let Request::Input {
            request_id, bytes, ..
        } = request(&mut peer)
        else {
            panic!("expected input")
        };
        assert_eq!(bytes.len(), len);
        request_id
    });
    driver.message(Message::Lagged { uuid, at: 0 }, callback);
    flush(&mut driver);
    let Request::Attach { request_id, .. } = request(&mut peer) else {
        panic!("expected reattach")
    };
    ack(&mut driver, 4); // Also consumes old credits while the UUID is unlinked.
    driver.message(
        Message::Attached {
            request_id,
            uuid,
            pid: 42,
            size: SIZE,
            start: 0,
            end: 0,
            truncated: false,
            restore: vec![],
            exit: None,
        },
        callback,
    );
    assert_eq!(pending(), 0);

    reserve(KEY_RESERVATION);
    ack(&mut driver, 16); // Arrives after reservation, before encoding.
    assert_eq!(pending(), KEY_RESERVATION);
    driver.input(id, Input::Key(shift_enter()));
    flush(&mut driver);
    let Request::Input { bytes, .. } = request(&mut peer) else {
        panic!("expected encoded key")
    };
    assert_eq!(bytes, b"\x1b[27;2;13~");
    assert_eq!(pending(), bytes.len());

    driver.message(
        Message::Error {
            request_id: rejected,
            code: ErrorCode::Busy,
            message: String::new(),
        },
        callback,
    );
    ack(&mut driver, 20); // Old credits still cannot release a fully-sent new frame.
    assert_eq!(pending(), bytes.len());
    reserve(KEY_RESERVATION);
    ack(&mut driver, 24 + bytes.len() as u32); // One frame can acknowledge both attachments.
    assert_eq!(pending(), KEY_RESERVATION);
    ack(&mut driver, 100); // No complete input frames remain.
    assert_eq!(pending(), KEY_RESERVATION);
}

#[test]
fn rejected_user_frame_reports_once_without_exposing_its_bytes_or_retrying() {
    let home = temp();
    let shared = Shared {
        queue: kqueue::Queue::new().unwrap(),
        inbox: Mutex::default(),
        atlas: Mutex::default(),
    };
    let (mut driver, mut peer) = driver(&shared, home.path());
    let callback: &Callback = &|_, _| {};
    let id = inject_attach(&mut driver, &mut peer, SIZE, 0, callback);
    for user in [false, true] {
        driver.write(id, b"private-test-input".to_vec(), user);
        flush(&mut driver);
        let Request::Input { request_id, .. } = request(&mut peer) else {
            panic!("expected input")
        };
        driver.message(
            Message::Error {
                request_id,
                code: ErrorCode::QueueFull,
                message: String::new(),
            },
            callback,
        );
        let session = driver.sessions.get_mut(&id).unwrap();
        assert_eq!(session.summary.input_rejected, user);
        assert!(!format!("{:?}", session.summary).contains("private-test-input"));
        session.publish_summary(id, callback);
        assert!(!session.summary.input_rejected);
        flush(&mut driver);
        assert_quiet(&mut peer);
    }
}

#[test]
fn rejected_pointer_actions_warn_without_marking_keyboard_input() {
    use crate::{
        ffi::{
            ANYONE_MOUSE_LEFT, ANYONE_MOUSE_MOTION, ANYONE_MOUSE_PRESS, ANYONE_MOUSE_RELEASE,
            AnyoneMouseEvent,
        },
        vt::pointer::{MOUSE_RESERVATION, Scroll},
    };
    let home = temp();
    let shared = Shared {
        queue: kqueue::Queue::new().unwrap(),
        inbox: Mutex::default(),
        atlas: Mutex::default(),
    };
    let (mut driver, mut peer) = driver(&shared, home.path());
    let callback: &Callback = &|_, _| {};
    let id = inject_attach(&mut driver, &mut peer, SIZE, 0, callback);
    driver.sessions.get_mut(&id).unwrap().summary.has_user_input = false;
    driver.message(output(test_uuid(), 0, b"\x1b[?1003;1006h"), callback);
    let mouse = AnyoneMouseEvent {
        action: ANYONE_MOUSE_PRESS,
        button: ANYONE_MOUSE_LEFT,
        x_px: 0.1,
        y_px: 8.0,
        modifiers: 0,
        click_count: 1,
    };
    let wheel = Scroll {
        lines: 1.0,
        x_px: 0.0,
        y_px: 0.0,
        modifiers: 0,
    };
    let wheel_reservation = wheel.reserved();
    for (pointer, reserve, warn) in [
        (Pointer::Mouse(mouse), MOUSE_RESERVATION, true),
        (
            Pointer::Mouse(AnyoneMouseEvent {
                action: ANYONE_MOUSE_MOTION,
                x_px: 39.9,
                ..mouse
            }),
            MOUSE_RESERVATION,
            false,
        ),
        (
            Pointer::Mouse(AnyoneMouseEvent {
                action: ANYONE_MOUSE_RELEASE,
                ..mouse
            }),
            MOUSE_RESERVATION,
            true,
        ),
        (Pointer::Scroll(wheel), wheel_reservation, true),
    ] {
        driver.pointer(id, pointer, reserve);
        flush(&mut driver);
        let Request::Input { request_id, .. } = request(&mut peer) else {
            panic!("expected pointer input")
        };
        driver.message(
            Message::Error {
                request_id,
                code: ErrorCode::QueueFull,
                message: String::new(),
            },
            callback,
        );
        let session = driver.sessions.get_mut(&id).unwrap();
        assert_eq!(session.summary.input_rejected, warn);
        assert!(!session.summary.has_user_input);
        session.publish_summary(id, callback);
    }
}

#[test]
fn rejection_before_lag_is_reported_once_after_reattach() {
    let home = temp();
    let shared = Shared {
        queue: kqueue::Queue::new().unwrap(),
        inbox: Mutex::default(),
        atlas: Mutex::default(),
    };
    let (mut driver, mut peer) = driver(&shared, home.path());
    let uuid = test_uuid();
    let (callback, rx) = events();
    let id = inject_attach(&mut driver, &mut peer, SIZE, 0, &*callback);
    while rx.try_recv().is_ok() {}
    driver.write(id, b"test".to_vec(), true);
    flush(&mut driver);
    let Request::Input { request_id, .. } = request(&mut peer) else {
        panic!("expected input")
    };
    driver.message(
        Message::Error {
            request_id,
            code: ErrorCode::QueueFull,
            message: String::new(),
        },
        &*callback,
    );
    driver.message(Message::Lagged { uuid, at: 0 }, &*callback);
    flush(&mut driver);
    let Request::Attach { request_id, .. } = request(&mut peer) else {
        panic!("expected reattach")
    };
    driver.message(
        Message::Attached {
            request_id,
            uuid,
            pid: 42,
            size: SIZE,
            start: 0,
            end: 0,
            truncated: false,
            restore: vec![],
            exit: None,
        },
        &*callback,
    );
    let rejected = observe(&rx, |ev| match ev {
        Seen::Summary(_, s) if s.replay_baseline => Some(s.input_rejected),
        _ => None,
    });
    assert!(rejected);
    assert!(!driver.sessions[&id].summary.input_rejected);
    assert_quiet(&mut peer);
}

#[test]
fn first_input_credit_cannot_make_older_stream_offsets_eligible() {
    let home = temp();
    let shared = Shared {
        queue: kqueue::Queue::new().unwrap(),
        inbox: Mutex::default(),
        atlas: Mutex::default(),
    };
    let (mut driver, mut peer) = driver(&shared, home.path());
    driver.remote_event = Some(Box::new(|_| {}));
    let callback: &Callback = &|_, _| {};
    let uuid = test_uuid();
    let id = inject_attach(&mut driver, &mut peer, SIZE, 0, callback);
    driver.sessions.get_mut(&id).unwrap().summary.has_user_input = false;
    driver.write(id, b"x".to_vec(), true);
    flush(&mut driver);
    let request_id = loop {
        match request(&mut peer) {
            Request::List { request_id } => break request_id,
            Request::Restore { .. } => (),
            other => panic!("unexpected request before boundary: {other:?}"),
        }
    };
    assert!(matches!(request(&mut peer), Request::Input { bytes, .. } if bytes == b"x"));
    let old = b"\x1b]7501;state=working:app=codex\x07\x1b]7501;state=idle:app=codex\x07";
    let new = b"\x1b]7501;state=working:app=codex\x07\x1b]7501;state=done:app=codex\x07";
    driver.message(
        Message::Sessions {
            request_id,
            sessions: vec![protocol::Session {
                uuid,
                pid: 42,
                size: SIZE,
                head: 0,
                tail: old.len() as u64,
                exit: None,
                group_alive: true,
            }],
        },
        callback,
    );
    driver.message(Message::InputFlushed { uuid, bytes: 1 }, callback);
    assert!(!driver.sessions[&id].summary.has_user_input);
    driver.message(
        output(uuid, 0, &[old.as_slice(), new.as_slice()].concat()),
        callback,
    );
    let summary = &driver.sessions[&id].summary;
    assert!(summary.has_user_input);
    assert_eq!(
        summary
            .status_changes
            .iter()
            .map(|change| change.has_user_input)
            .collect::<Vec<_>>(),
        [false, false, true, true]
    );
}

#[test]
fn explicit_close_during_lagged_recovery_sends_close_and_ignores_late_attach() {
    let uuid = test_uuid();
    for close_already_queued in [false, true] {
        let home = temp();
        let shared = Shared {
            queue: kqueue::Queue::new().unwrap(),
            inbox: Mutex::default(),
            atlas: Mutex::default(),
        };
        let (mut driver, mut peer) = driver(&shared, home.path());
        let (callback, rx) = events();
        let id = inject_attach(&mut driver, &mut peer, SIZE, 0, &*callback);
        // Runtime::close removes Access immediately, but IO may see Lagged
        // before processing the queued Close command.
        let remove_access = || {
            shared.inbox.lock().unwrap().sessions.remove(&id).unwrap();
        };
        if close_already_queued {
            remove_access();
        }
        driver.message(Message::Lagged { uuid, at: 0 }, &*callback);
        flush(&mut driver);
        let recovery = if close_already_queued {
            assert_quiet(&mut peer);
            None
        } else {
            let Request::Attach {
                request_id,
                uuid: recovered,
                ..
            } = request(&mut peer)
            else {
                panic!("expected in-flight recovery")
            };
            assert_eq!(recovered, uuid);
            remove_access();
            Some(request_id)
        };
        driver.command(Command::Close(id), &*callback);
        flush(&mut driver);
        assert_eq!(
            request(&mut peer),
            Request::Close {
                request_id: 0,
                uuid
            }
        );
        while rx.try_recv().is_ok() {}
        if let Some(request_id) = recovery {
            driver.message(
                Message::Attached {
                    request_id,
                    uuid,
                    pid: 42,
                    size: SIZE,
                    start: 0,
                    end: 0,
                    truncated: false,
                    restore: vec![],
                    exit: None,
                },
                &*callback,
            );
        }
        assert!(
            driver.sessions.is_empty() && driver.remote.is_empty() && driver.attaching.is_empty()
        );
        assert!(rx.try_recv().is_err());
        flush(&mut driver);
        assert_quiet(&mut peer);
    }
}

#[test]
fn failed_reattach_disconnects_and_detached_after_exit_is_ignored() {
    let uuid = test_uuid();
    for failed in [false, true] {
        let home = temp();
        let shared = Shared {
            queue: kqueue::Queue::new().unwrap(),
            inbox: Mutex::default(),
            atlas: Mutex::default(),
        };
        let (mut driver, mut peer) = driver(&shared, home.path());
        let (callback, rx) = events();
        let id = inject_attach(&mut driver, &mut peer, SIZE, 0, &*callback);
        while rx.try_recv().is_ok() {}
        let expected = if failed {
            driver.message(Message::Lagged { uuid, at: 0 }, &*callback);
            flush(&mut driver);
            let Request::Attach { request_id, .. } = request(&mut peer) else {
                panic!("expected recover request")
            };
            driver.message(
                Message::Error {
                    request_id,
                    code: ErrorCode::UnknownSession,
                    message: String::new(),
                },
                &*callback,
            );
            Exit::Unknown
        } else {
            let exit = Exit::Code(2);
            driver.message(Message::Exit { uuid, exit }, &*callback);
            driver.message(Message::Detached { uuid }, &*callback);
            exit
        };
        driver.sessions.get_mut(&id).unwrap().tick(
            id,
            &*callback,
            Instant::now() + Duration::from_secs(1),
        );
        assert!(
            matches!(rx.try_recv().unwrap(), Seen::Summary(_, s) if s.exit == Some(expected) && s.io_error == failed)
        );
        assert!(rx.try_recv().is_err());
        assert!(!shared.inbox.lock().unwrap().sessions[&id].writable);
    }
}

#[test]
fn first_input_uses_the_write_receipt_when_list_times_out() {
    for early_receipt in [false, true] {
        let home = temp();
        let shared = Shared {
            queue: kqueue::Queue::new().unwrap(),
            inbox: Mutex::default(),
            atlas: Mutex::default(),
        };
        let (mut driver, mut peer) = driver(&shared, home.path());
        driver.remote_event = Some(Box::new(|_| {}));
        let uuid = test_uuid();
        let callback: &Callback = &|_, _| {};
        let id = inject_attach(&mut driver, &mut peer, SIZE, 0, callback);
        driver.sessions.get_mut(&id).unwrap().summary.has_user_input = false;
        driver.write(id, b"x".to_vec(), true);
        flush(&mut driver);
        let request_id = loop {
            match request(&mut peer) {
                Request::List { request_id } => break request_id,
                Request::Restore { .. } => (),
                other => panic!("{other:?}"),
            }
        };
        assert!(matches!(request(&mut peer), Request::Input { bytes, .. } if bytes == b"x"));
        let expire = |driver: &mut Driver| {
            let session = driver.sessions.get_mut(&id).unwrap();
            let (_, due) = session.input_fence.unwrap();
            assert_eq!(session.input_fence_deadline(due), None);
        };
        if !early_receipt {
            expire(&mut driver);
            assert!(!driver.sessions[&id].summary.has_user_input);
        }
        driver.message(Message::InputFlushed { uuid, bytes: 1 }, callback);
        let reports = b"\x1b]7501;state=working:app=codex\x07\x1b]7501;state=done:app=codex\x07";
        driver.message(output(uuid, 0, reports), callback);
        if early_receipt {
            let unexpected: &Callback = &|_, event| assert!(!matches!(event, Event::Summary(_)));
            let session = driver.sessions.get_mut(&id).unwrap();
            session.tick(id, unexpected, session.input_fence.unwrap().1);
            expire(&mut driver);
        }
        driver.message(
            Message::Sessions {
                request_id,
                sessions: vec![],
            },
            callback,
        );
        let summary = &driver.sessions[&id].summary;
        assert!(summary.has_user_input);
        assert_eq!(summary.status_changes.len(), 2);
        assert!(
            summary
                .status_changes
                .iter()
                .all(|change| change.has_user_input)
        );
    }
}

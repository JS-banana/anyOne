use super::{session::DIRTY_INTERVAL, *};
use crate::{
    ffi::{ANYONE_MOUSE_MOTION, AnyoneMouseEvent},
    test_support::{Embedded, RealDaemon, SIZE, eventually},
    vt::{AnyoneFrame, AnyoneRenderResult, Effects, HOLD_LIMIT, pointer::Scroll},
};
use anyoned::protocol::{Exit, MAX_DATA};
use std::{ffi::OsString, sync::mpsc, thread, time::Duration};

#[test]
fn concurrent_cold_spawns_share_the_daemon_that_wins_the_lock() {
    use crate::test_support::{recv, send, wire};
    use std::{fs, os::unix::net::UnixListener};

    let daemon = RealDaemon::new();
    let home = daemon.home();
    let [first, second] = [(); 2].map(|()| daemon.runtime(Box::new(|_, _| {})));
    let log = home.join("run/anyoned.start.log");
    // Both clients start the real binary after losing the fake endpoint
    // during hello. The loser of the lock race must use the winner's socket.
    fs::create_dir(home.join("run")).unwrap();
    let path = home.join("run/anyoned.sock");
    let listener = UnixListener::bind(&path).unwrap();
    let spawn = |runtime: &Runtime| {
        runtime
            .spawn(Spawn {
                argv: vec!["/usr/bin/true".into()],
                cwd: home.into(),
                size: SIZE,
            })
            .unwrap_or_else(|error| {
                panic!(
                    "{error:?}; binary={:?}; start.log={:?}",
                    daemon.executable(),
                    fs::read_to_string(&log)
                )
            })
            .uuid
    };
    let uuids = thread::scope(|scope| {
        let a = scope.spawn(|| spawn(&first));
        let b = scope.spawn(|| spawn(&second));
        let sockets = [(); 2].map(|()| {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            wire::read_frame(&mut socket).unwrap();
            socket
        });
        fs::remove_file(path).unwrap();
        drop(listener);
        drop(sockets);
        [a.join().unwrap(), b.join().unwrap()].map(|uuid| Uuid::new(uuid).unwrap())
    });
    eventually(|| {
        fs::read_to_string(&log).is_ok_and(|log| log.contains("anyoned lock is already held"))
    });
    let (mut socket, _) = daemon.peer().unwrap();
    send(&mut socket, Request::List { request_id: 2 }).unwrap();
    let Message::Sessions {
        request_id: 2,
        sessions,
    } = recv(&mut socket).unwrap()
    else {
        panic!("expected both sessions from the same daemon");
    };
    assert_eq!(sessions.len(), uuids.len());
    assert!(
        uuids
            .iter()
            .all(|uuid| sessions.iter().any(|session| session.uuid == *uuid))
    );
}

fn screen() -> Terminal {
    Terminal::new(SIZE.cols, SIZE.rows).unwrap()
}

#[test]
fn cancelled_search_does_not_scroll_or_replace_the_selection() {
    use crate::ffi::ANYONE_FIND_FIRST;
    let rt = Runtime::new(Box::new(|_, _| {}), None).unwrap();
    let id = rt.replay(b"", SIZE).unwrap();
    let screen = rt.screen(id).unwrap();
    {
        let mut terminal = screen.lock().unwrap();
        terminal.write(b"target in history\r\n");
        terminal.write(&b"line\r\n".repeat(3000));
        terminal.write(b"visible");
    }
    let selected = rt.find(id, "visible", ANYONE_FIND_FIRST, || false).unwrap();
    assert_eq!((selected.index, selected.total), (1, 1));
    assert_eq!(selected.extent, Some((u32::from(SIZE.rows), 7)));
    let original = screen.lock().unwrap().viewport_offset();
    let checks = std::cell::Cell::new(0);
    let result = rt.find(id, "target", ANYONE_FIND_FIRST, || {
        checks.set(checks.get() + 1);
        checks.get() == 3
    });
    assert_eq!(result, Err(Error::Stopped));
    assert_eq!(screen.lock().unwrap().viewport_offset(), original);
    assert_eq!(rt.selection_text(id).unwrap(), "visible");
    let found = rt.find(id, "target", ANYONE_FIND_FIRST, || false).unwrap();
    assert_eq!((found.index, found.total), (1, 1));
    assert_eq!(found.extent, Some((1, 6)));
    assert!(screen.lock().unwrap().viewport_offset() < original);
    assert_eq!(rt.selection_text(id).unwrap(), "target");
    rt.shutdown().unwrap();
}

#[test]
fn theme_changes_order_with_new_terminals_and_keep_program_color_overrides() {
    let rt = Runtime::new(Box::new(|_, _| {}), None).unwrap();
    let id = rt.replay(b"", SIZE).unwrap();
    let screen = rt.screen(id).unwrap();
    screen.lock().unwrap().write(b"kept\x1b]11;#102030\x07");
    let mut colors = AnyoneTerminalTheme {
        foreground: 0x242734,
        background: 0xfcfcfe,
        cursor: 0x1d212e,
        ..AnyoneTerminalTheme::default()
    };
    colors.ansi[1] = 0xb52542;
    rt.set_theme(colors).unwrap();
    // A new replay waits for commands enqueued before it, including the change.
    let new = rt.replay(b"", SIZE).unwrap();
    let query = |id| {
        let session = rt.screen(id).unwrap();
        let mut term = session.lock().unwrap();
        term.write(b"\x1b]10;?\x07\x1b]11;?\x1b\\\x1b]12;?\x07\x1b]4;1;?\x07\x1b]4;196;?\x07");
        term.drain().replies.concat()
    };
    assert!(
        query(id).starts_with(b"\x1b]10;rgb:2424/2727/3434\x07\x1b]11;rgb:1010/2020/3030\x1b\\")
    );
    screen.lock().unwrap().write(b"\x1b]111\x07");
    let expected = b"\x1b]10;rgb:2424/2727/3434\x07\x1b]11;rgb:fcfc/fcfc/fefe\x1b\\\x1b]12;rgb:1d1d/2121/2e2e\x07\x1b]4;1;rgb:b5b5/2525/4242\x07\x1b]4;196;rgb:ffff/0000/0000\x07";
    assert_eq!(query(id), expected);
    assert_eq!(query(new), expected);
    assert_eq!(screen.lock().unwrap().cell(0, 0), Some('k'));
    colors.ansi[15] = 0x1000000;
    assert_eq!(rt.set_theme(colors), Err(Error::Invalid));
    rt.shutdown().unwrap();
}

#[test]
fn concurrent_close_leaves_the_published_glyphs_readable() {
    let rt = Runtime::new(Box::new(|_, _| {}), None).unwrap();
    let id = rt.replay(b"", SIZE).unwrap();
    let screen = rt.screen(id).unwrap();
    screen.lock().unwrap().write(b"Z");
    rt.reset_glyphs(32, 8);
    thread::scope(|scope| {
        // Block flattening after the render thread acquires its Screen Arc.
        let atlas = rt.shared.atlas.lock().unwrap();
        let initial = Arc::strong_count(&screen);
        let draw = scope.spawn(|| {
            let mut frame = AnyoneFrame::default();
            let mut cells =
                vec![MaybeUninit::uninit(); usize::from(SIZE.cols) * usize::from(SIZE.rows)];
            assert_eq!(
                rt.render_frame(id, &mut cells, &mut frame),
                AnyoneRenderResult::AnyoneDrawn
            );
            assert_eq!(frame.missing_count, 1);
            // SAFETY: no other frame, atlas reset or runtime free can run here.
            let glyph = unsafe { &*frame.missing };
            // SAFETY: the atlas owns the glyph bytes until the next frame/reset.
            let text = unsafe { std::slice::from_raw_parts(glyph.text.ptr, glyph.text.len) };
            assert_eq!(text, b"Z");
        });
        let deadline = Instant::now() + Duration::from_secs(3);
        while Arc::strong_count(&screen) == initial {
            assert!(
                Instant::now() < deadline,
                "render failed to reach the atlas lock"
            );
            thread::yield_now();
        }
        rt.close(id).unwrap();
        drop(atlas);
        draw.join().unwrap();
    });
    rt.shutdown().unwrap();
    assert_eq!(Arc::strong_count(&screen), 1);
}

#[test]
fn worker_panic_disconnects_waiters() {
    let timeout = Duration::from_secs(3);
    let (failed, failure) = mpsc::channel();
    let rt = Arc::new(
        Runtime::new(
            Box::new(move |id, event| {
                if matches!(event, Event::RuntimeFailed) {
                    failed.send(id).unwrap();
                }
            }),
            None,
        )
        .unwrap(),
    );
    let id = rt.replay(b"", SIZE).unwrap();
    let (entered, paused_for_panic) = mpsc::sync_channel(1);
    let (resume, paused) = mpsc::sync_channel(1);
    rt.submit(|inbox| {
        inbox
            .commands
            .push_back(Command::PanicForTest(entered, paused));
        Ok(())
    })
    .unwrap();
    paused_for_panic.recv_timeout(timeout).unwrap();

    let (done, selected) = mpsc::channel();
    let selection_rt = Arc::clone(&rt);
    let select = thread::spawn(move || done.send(selection_rt.selection_text(id)));
    // Wait until selection has handed its barrier to the paused mailbox.
    let deadline = Instant::now() + timeout;
    while !rt
        .shared
        .inbox
        .lock()
        .unwrap()
        .commands
        .iter()
        .any(|cmd| matches!(cmd, Command::SelectionBarrier(_)))
    {
        assert!(
            Instant::now() < deadline,
            "selection barrier was not queued"
        );
        thread::sleep(Duration::from_millis(1));
    }
    resume.send(()).unwrap();
    assert_eq!(selected.recv_timeout(timeout).unwrap(), Err(Error::Stopped));
    select.join().unwrap().unwrap();
    assert_eq!(failure.recv_timeout(timeout).unwrap(), 0);

    let (done, stopped) = mpsc::channel();
    thread::spawn(move || {
        let result = rt.spawn(Spawn {
            argv: vec!["/usr/bin/true".into()],
            cwd: "/tmp".into(),
            size: SIZE,
        });
        assert!(matches!(result, Err(Error::Stopped)));
        assert_eq!(rt.shutdown(), Err(Error::System));
        drop(rt);
        done.send(()).unwrap();
    });
    stopped.recv_timeout(timeout).unwrap();
    assert_eq!(failure.try_recv(), Err(mpsc::TryRecvError::Disconnected));
}

#[test]
fn panicking_callback_reports_failure_once_and_runtime_drops() {
    let timeout = Duration::from_secs(3);
    let (failed, failure) = mpsc::channel();
    let rt = Runtime::new(
        Box::new(move |id, event| {
            match event {
                Event::Summary(_) | Event::MouseMode(_) => return,
                Event::Dirty => (),
                Event::RuntimeFailed => failed.send(id).unwrap(),
                Event::DaemonIncompatible | Event::Sessions(_) | Event::Detached => return,
            }
            panic!("injected callback panic");
        }),
        None,
    )
    .unwrap();
    let id = rt.replay(b"", SIZE).unwrap();
    rt.visible(id, true).unwrap();
    assert_eq!(failure.recv_timeout(timeout).unwrap(), 0);

    let (done, dropped) = mpsc::channel();
    thread::spawn(move || {
        drop(rt);
        done.send(()).unwrap();
    });
    dropped.recv_timeout(timeout).unwrap();
    assert_eq!(failure.try_recv(), Err(mpsc::TryRecvError::Disconnected));
}

#[test]
fn loop_error_reports_runtime_failure_without_panicking() {
    let (failed, failure) = mpsc::channel();
    let rt = Runtime::new(
        Box::new(move |id, event| {
            if matches!(event, Event::RuntimeFailed) {
                failed.send(id).unwrap();
            }
        }),
        None,
    )
    .unwrap();
    rt.shared.queue.fail_next_add(0, libc::EVFILT_TIMER);
    // A trailing synchronized-output hold asks the loop to arm a timer.
    rt.replay(b"\x1b[?2026hheld", SIZE).unwrap();
    assert_eq!(failure.recv_timeout(Duration::from_secs(3)).unwrap(), 0);
    assert_eq!(rt.shutdown(), Err(Error::System));
    assert_eq!(failure.try_recv(), Err(mpsc::TryRecvError::Disconnected));
}

#[test]
fn saturated_motion_mailbox_still_delivers_mouse_release() {
    use crate::ffi::{ANYONE_MOUSE_LEFT, ANYONE_MOUSE_PRESS, ANYONE_MOUSE_RELEASE};
    let timeout = Duration::from_secs(3);
    let (entered, waiting) = mpsc::sync_channel(1);
    let (resume, paused) = mpsc::sync_channel(1);
    let paused = Mutex::new(Some(paused));
    let rt = Runtime::new(
        Box::new(move |_, event| {
            if matches!(event, Event::Dirty)
                && let Some(paused) = paused.lock().unwrap().take()
            {
                entered.send(()).unwrap();
                paused.recv_timeout(timeout).unwrap();
            }
        }),
        None,
    )
    .unwrap();
    let id = rt.replay(b"alpha beta", SIZE).unwrap();
    let another = rt.replay(b"another", SIZE).unwrap();
    let press = AnyoneMouseEvent {
        action: ANYONE_MOUSE_PRESS,
        button: ANYONE_MOUSE_LEFT,
        x_px: 0.1,
        y_px: 8.0,
        modifiers: 0,
        click_count: 1,
    };
    let drag = AnyoneMouseEvent {
        action: ANYONE_MOUSE_MOTION,
        x_px: 39.9,
        click_count: 0,
        ..press
    };
    rt.mouse(id, press).unwrap();
    rt.visible(id, true).unwrap();
    waiting.recv_timeout(timeout).unwrap();
    for _ in 0..MOTION_QUEUE_LIMIT {
        rt.mouse(id, drag).unwrap();
    }
    assert_eq!(rt.mouse(id, drag), Err(Error::QueueFull));
    rt.mouse(
        id,
        AnyoneMouseEvent {
            action: ANYONE_MOUSE_RELEASE,
            ..drag
        },
    )
    .unwrap();
    rt.mouse(another, press).unwrap();
    rt.scroll(
        another,
        Scroll {
            lines: 1.0,
            x_px: 0.0,
            y_px: 0.0,
            modifiers: 0,
        },
    )
    .unwrap();
    rt.select_all(another).unwrap();
    resume.send(()).unwrap();
    assert_eq!(rt.selection_text(another).unwrap(), "another");
    rt.mouse(id, AnyoneMouseEvent { x_px: 79.9, ..drag })
        .unwrap();
    assert_eq!(rt.selection_text(id).unwrap(), "alpha"); // no drag after the queued release
}

#[test]
fn normal_shutdown_and_drop_do_not_report_runtime_failure() {
    for explicit in [true, false] {
        let (failed, failure) = mpsc::channel();
        let rt = Runtime::new(
            Box::new(move |id, event| {
                if matches!(event, Event::RuntimeFailed) {
                    failed.send(id).unwrap();
                }
            }),
            None,
        )
        .unwrap();
        let id = rt.replay(b"normal shutdown", SIZE).unwrap();
        rt.visible(id, true).unwrap();
        if explicit {
            rt.shutdown().unwrap();
            assert_eq!(failure.try_recv(), Err(mpsc::TryRecvError::Disconnected));
        }
        drop(rt);
        assert_eq!(failure.try_recv(), Err(mpsc::TryRecvError::Disconnected));
    }
}

#[test]
fn invalid_spawn_is_rejected_before_dispatch() {
    let rt = Runtime::new(Box::new(|_, _| {}), None).unwrap();
    rt.shutdown().unwrap();
    let run = |argv: &[&str], cwd: &str| {
        rt.spawn(Spawn {
            argv: argv.iter().map(OsString::from).collect(),
            cwd: cwd.into(),
            size: SIZE,
        })
        .err()
    };
    for (argv, cwd) in [
        (&[][..], "/tmp"),
        (&["bin/sh"][..], "/tmp"),
        (&["/bin/sh"][..], "relative"),
    ] {
        assert_eq!(run(argv, cwd), Some(Error::Invalid));
    }
    assert_eq!(run(&["/bin/sh"], "/tmp"), Some(Error::Stopped));
}

#[test]
fn output_dirty_wakes_after_idle_and_coalesces_bursts() {
    let mut session = Session::new(None, Arc::new(Mutex::new(screen())), SIZE);
    session.visible = true;
    let (tx, rx) = mpsc::channel();
    let callback = move |_, event: Event<'_>| {
        if matches!(event, Event::Dirty) {
            tx.send(()).unwrap();
        }
    };

    // Use core-side logical timestamps, not wall-clock sleeps or PTY thread
    // scheduling, to check the 1 ms idle wake deadline deterministically.
    let first_output = Instant::now() - Duration::from_millis(100);
    session.effects(Effects::default(), first_output, true);
    assert_eq!(session.dirty_due, Some(first_output));
    session.tick(1, &callback, Instant::now()); // deliberately later than the due time
    assert_eq!(rx.try_recv(), Ok(()));

    let last = session.last_dirty.unwrap();
    assert!(last >= first_output + Duration::from_millis(100));
    for ms in [1, 2] {
        session.effects(Effects::default(), last + Duration::from_millis(ms), true);
        assert_eq!(session.dirty_due, Some(last + DIRTY_INTERVAL));
    }
    session.tick(1, &callback, last + Duration::from_millis(3));
    assert_eq!(rx.try_recv(), Err(mpsc::TryRecvError::Empty));
    session.tick(1, &callback, last + DIRTY_INTERVAL);
    assert_eq!(rx.try_recv(), Ok(()));

    let idle_output = session.last_dirty.unwrap() + Duration::from_millis(100);
    session.effects(Effects::default(), idle_output, true);
    assert_eq!(session.dirty_due, Some(idle_output));
    session.tick(1, &callback, idle_output + Duration::from_millis(1));
    assert_eq!(rx.try_recv(), Ok(()));
}

#[test]
fn continuous_hold_keeps_first_deadline() {
    let mut session = Session::new(None, Arc::new(Mutex::new(screen())), SIZE);
    session.visible = true;
    let mut start = None;
    for i in 0..10 {
        let effects = {
            let mut vt = session.screen.lock().unwrap();
            if i != 0 {
                vt.write(b"tail\x1b[?2026l");
            }
            vt.write(b"\x1b[?2026hhead");
            vt.drain()
        };
        let first = *start.get_or_insert(effects.held_since.unwrap());
        assert_eq!(effects.held_since, Some(first));
        assert_eq!(effects.hold_ended, i != 0);
        session.effects(effects, first + Duration::from_millis(i * 100), true);
    }
    let (tx, rx) = mpsc::channel();
    let callback = move |_, event: Event<'_>| {
        if matches!(event, Event::Dirty) {
            tx.send(()).unwrap();
        }
    };
    session.tick(1, &callback, start.unwrap() + HOLD_LIMIT);
    assert_eq!(rx.try_recv(), Ok(()));
}

#[test]
fn socket_watch_failure_rejects_spawn_before_publishing_a_session() {
    let daemon = Embedded::new();
    let rt = daemon.runtime(Box::new(|_, _| {}));
    let spec = || Spawn {
        argv: vec!["/usr/bin/true".into()],
        cwd: daemon.home.path().into(),
        size: SIZE,
    };
    rt.shared.queue.fail_next_add(0, libc::EVFILT_READ);
    assert_eq!(rt.spawn(spec()).err(), Some(Error::System));
    assert!(rt.shared.inbox.lock().unwrap().sessions.is_empty());
    let spawned = rt.spawn(spec()).unwrap();
    rt.close(spawned.id).unwrap();
}

#[test]
fn framed_input_preserves_order_and_returns_all_credit() {
    let daemon = Embedded::new();
    let capture = tempfile::NamedTempFile::new_in(daemon.home.path()).unwrap();
    let (tx, rx) = mpsc::channel();
    let rt = daemon.runtime(Box::new(move |id, event| {
        if matches!(event, Event::Summary(s) if s.title == "ready" && s.exit.is_none()) {
            tx.send(id).unwrap();
        }
    }));
    let argv = [
        "/bin/sh",
        "-c",
        r#"/bin/stty raw -echo; printf '\033]2;ready\007'; exec /bin/cat > "$1""#,
        "sh",
        capture.path().to_str().unwrap(),
    ];
    let id = rt
        .spawn(Spawn {
            argv: argv.map(Into::into).into(),
            cwd: daemon.home.path().into(),
            size: SIZE,
        })
        .unwrap()
        .id;
    assert_eq!(rx.recv_timeout(Duration::from_secs(3)).unwrap(), id);
    let data: Vec<_> = (0..(3 * MAX_DATA + 17)).map(|n| (n % 251) as u8).collect();
    rt.write(id, &data).unwrap();
    rt.write(id, b"tail").unwrap();
    eventually(|| std::fs::metadata(capture.path()).unwrap().len() == (data.len() + 4) as u64);
    let actual = std::fs::read(capture.path()).unwrap();
    assert_eq!(&actual[..data.len()], data);
    assert_eq!(&actual[data.len()..], b"tail");
    eventually(|| rt.shared.inbox.lock().unwrap().sessions[&id].pending == 0);
    // An illegal wire-sized spawn does not affect the already open connection.
    let oversized = Spawn {
        argv: vec!["/bin/sh".into(), "x".repeat(1024 * 1024).into()],
        cwd: daemon.home.path().into(),
        size: SIZE,
    };
    assert_eq!(rt.spawn(oversized).err(), Some(Error::Invalid));
    rt.write(id, b"still connected").unwrap();
    eventually(|| std::fs::metadata(capture.path()).unwrap().len() == (data.len() + 19) as u64);
    rt.close(id).unwrap();
}

#[test]
fn bad_offset_detached_and_failed_resize_isolate_only_the_affected_session() {
    use std::io::Read;
    for cause in 0..3 {
        let shared = Shared {
            queue: kqueue::Queue::new().unwrap(),
            inbox: Mutex::default(),
            atlas: Mutex::default(),
        };
        let mut driver = Driver::new(&shared, None, None, None);
        let (stream, mut peer) = std::os::unix::net::UnixStream::pair().unwrap();
        driver.socket = Some(Socket::new(stream, &shared.queue).unwrap());
        let [slow, fast] = [1, 2].map(|id| {
            let uuid = new_uuid().unwrap();
            driver.register(
                id,
                Session::new(Some(uuid), Arc::new(Mutex::new(screen())), SIZE),
            );
            driver.remote.insert(uuid, id);
            driver.message(
                Message::Output {
                    uuid,
                    offset: 0,
                    bytes: b"retained".to_vec(),
                },
                &|_, _| {},
            );
            uuid
        });
        shared
            .inbox
            .lock()
            .unwrap()
            .sessions
            .get_mut(&1)
            .unwrap()
            .pending = 4;
        driver
            .socket
            .as_mut()
            .unwrap()
            .input(slow, b"test".to_vec(), InputSource::Keyboard);
        let (detached, notice) = mpsc::channel();
        match cause {
            0 => driver.message(
                Message::Output {
                    uuid: slow,
                    offset: 9,
                    bytes: b"bad".to_vec(),
                },
                &|_, _| {},
            ),
            1 => driver.message(Message::Detached { uuid: slow }, &move |id, event| {
                if matches!(event, Event::Detached) {
                    detached.send(id).unwrap();
                }
            }),
            _ => driver.command(Command::Resize(1, Size { cols: 0, ..SIZE }), &|_, _| {}),
        }
        if cause == 1 {
            assert_eq!(notice.try_recv(), Ok(1));
        }
        assert!(driver.socket.is_some() && !driver.remote.contains_key(&slow));
        assert_eq!(driver.remote[&fast], 2);
        let inbox = shared.inbox.lock().unwrap();
        let access = &inbox.sessions[&1];
        assert!(!access.writable);
        assert_eq!(access.pending, 0);
        assert!(inbox.sessions[&2].writable);
        drop(inbox);

        let (tx, rx) = mpsc::channel();
        let session = driver.sessions.get_mut(&1).unwrap();
        assert_eq!(
            session
                .screen
                .lock()
                .unwrap()
                .screen_text()
                .unwrap()
                .trim_end(),
            "retained"
        );
        session.tick(
            1,
            &move |id, event| {
                if let Event::Summary(s) = event {
                    tx.send((id, s.exit, s.io_error)).unwrap();
                }
            },
            Instant::now(),
        );
        if cause == 1 {
            assert!(rx.try_recv().is_err());
            assert!(session.summary.exit.is_none() && !session.summary.io_error);
        } else {
            assert_eq!(rx.try_recv(), Ok((1, Some(Exit::Unknown), true)));
        }
        let socket = driver.socket.as_mut().unwrap();
        socket.input(fast, b"ok".to_vec(), InputSource::Keyboard);
        socket.send_round(&shared.queue, true).unwrap();
        let expected = Request::Input {
            request_id: FIRST_INPUT_REQUEST,
            uuid: fast,
            bytes: b"ok".to_vec(),
        }
        .encode()
        .unwrap();
        let mut bytes = vec![0; expected.len()];
        peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        if cause == 0 {
            let detach = Request::Detach {
                request_id: 0,
                uuid: slow,
            }
            .encode()
            .unwrap();
            let mut frame = vec![0; detach.len()];
            peer.read_exact(&mut frame).unwrap();
            assert_eq!(frame, detach);
        }
        peer.read_exact(&mut bytes).unwrap();
        assert_eq!(bytes, expected);
    }
}

#[test]
fn release_discards_only_its_own_queued_input_before_detach() {
    use std::io::Read;
    let shared = Shared {
        queue: kqueue::Queue::new().unwrap(),
        inbox: Mutex::default(),
        atlas: Mutex::default(),
    };
    let mut driver = Driver::new(&shared, None, None, None);
    let (stream, mut peer) = std::os::unix::net::UnixStream::pair().unwrap();
    peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    driver.socket = Some(Socket::new(stream, &shared.queue).unwrap());
    let [released, kept] = [1, 2].map(|id| {
        let uuid = new_uuid().unwrap();
        driver.register(
            id,
            Session::new(Some(uuid), Arc::new(Mutex::new(screen())), SIZE),
        );
        driver.remote.insert(uuid, id);
        driver.write(id, vec![id as u8], true);
        uuid
    });
    driver.command(Command::Release(1), &|_, _| {});
    driver
        .socket
        .as_mut()
        .unwrap()
        .send_round(&shared.queue, true)
        .unwrap();
    for req in [
        Request::Detach {
            request_id: 0,
            uuid: released,
        },
        Request::Input {
            request_id: FIRST_INPUT_REQUEST,
            uuid: kept,
            bytes: vec![2],
        },
    ] {
        let expected = req.encode().unwrap();
        let mut actual = vec![0; expected.len()];
        peer.read_exact(&mut actual).unwrap();
        assert_eq!(actual, expected);
    }
}

#[test]
fn killed_daemon_disconnects_both_screens_and_next_spawn_restarts() {
    let daemon = RealDaemon::new();
    let (tx, rx) = mpsc::channel();
    let rt = daemon.runtime(Box::new(move |id, event| {
        if let Event::Summary(s) = event {
            tx.send((id, s.title.clone(), s.exit, s.io_error)).unwrap();
        }
    }));
    let spawn = || {
        rt.spawn(Spawn {
            argv: [
                "/bin/sh",
                "-c",
                r#"printf 'screen\033]2;ready\007'; exec /bin/sleep 30"#,
            ]
            .map(Into::into)
            .into(),
            cwd: daemon.home().into(),
            size: SIZE,
        })
        .unwrap()
        .id
    };
    assert!(!daemon.home().join("run/anyoned.sock").exists());
    let ids = [spawn(), spawn()];
    let mut ready = ids.map(|_| rx.recv_timeout(Duration::from_secs(3)).unwrap());
    ready.sort_unstable_by_key(|summary| summary.0);
    assert_eq!(ready, ids.map(|id| (id, "ready".into(), None, false)));
    let old = daemon.process();
    old.signal(libc::SIGKILL).unwrap();
    let mut exits = [0; 2];
    for id in &mut exits {
        let (actual, _, exit, failed) = rx.recv_timeout(Duration::from_secs(3)).unwrap();
        assert!(failed);
        assert_eq!(exit, Some(Exit::Unknown));
        assert_eq!(rt.write(actual, b"no"), Err(Error::NotRunning));
        assert_eq!(rt.screen_text(actual).unwrap().trim_end(), "screen");
        *id = actual;
    }
    exits.sort_unstable();
    assert_eq!(exits, ids);
    let new = spawn();
    assert_ne!(daemon.pid(), old.pid);
    assert_eq!(rx.recv_timeout(Duration::from_secs(3)).unwrap().0, new);
    rt.close(new).unwrap();
}

#[test]
fn suspend_retries_missing_identity_on_the_original_connection() {
    let daemon = RealDaemon::new();
    let rt = daemon.runtime(Box::new(|_, _| {}));
    rt.spawn(Spawn {
        argv: vec!["/bin/sleep".into(), "600".into()],
        cwd: daemon.home().into(),
        size: SIZE,
    })
    .unwrap();
    let shared = Shared {
        queue: kqueue::Queue::new().unwrap(),
        inbox: Mutex::default(),
        atlas: Mutex::default(),
    };
    let (send, received) = mpsc::channel();
    let mut driver = Driver::new(
        &shared,
        Some("/usr/bin/true".into()),
        Some(daemon.home().into()),
        Some(Box::new(move |event| {
            if let RemoteEvent::DaemonRestartReady(result) = event {
                send.send(result).unwrap();
            }
        })),
    );
    assert!(driver.connect(daemon.home(), false).unwrap());
    let (generation, peer) = driver.outdated_daemon.as_mut().unwrap();
    let (generation, pid) = (*generation, peer.pid);
    let expected = peer.process.unwrap();
    // Emulate an unavailable fingerprint during hello, first with a peer
    // whose claimed PID still cannot be verified and then with a matching PID.
    peer.pid = 1;
    peer.process = None;
    driver.suspend_daemon(generation, &|_, _| {});
    assert_eq!(
        received.recv().unwrap(),
        Err(Error::DaemonProcessUnavailable)
    );
    assert!(driver.socket.is_some());

    driver.outdated_daemon.as_mut().unwrap().1.pid = pid;
    driver.suspend_daemon(generation, &|_, _| {});
    assert_eq!(received.recv().unwrap(), Ok(Some(expected)));
    assert!(driver.socket.is_none());
}

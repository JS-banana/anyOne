use super::{
    frames::{assert_quiet, driver, flush, inject_attach},
    *,
};

// WINCH and stdin are deliberately separate fixtures. In particular, a sh
// `read` builtin interrupted by a WINCH trap can lose bytes.
const WINCH: &str = r#"
    use strict;
    use warnings;
    use Time::HiRes qw(clock_gettime CLOCK_MONOTONIC sleep);
    my ($tioc, $alt, $continuous) = @ARGV;
    open my $log, '>', 'winch' or die $!;
    $SIG{WINCH} = sub {
        my $size = pack('S4', 0, 0, 0, 0);
        ioctl(STDIN, $tioc, $size) or die $!;
        my ($rows, $cols) = unpack('S2', $size);
        syswrite $log, sprintf("%.9f %d %d\n", clock_gettime(CLOCK_MONOTONIC), $cols, $rows);
    };
    $| = 1;
    print(($alt ? "\e[?1049h" : ''), 'ready');
    while (1) {
        print "\0" x 1024 if $continuous;
        sleep .002;
    }
"#;

fn records(path: &Path) -> Vec<(f64, u16, u16)> {
    fs::read_to_string(path)
        .unwrap_or_default()
        .split_terminator('\n')
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            Some((
                fields.next()?.parse().ok()?,
                fields.next()?.parse().ok()?,
                fields.next()?.parse().ok()?,
            ))
        })
        .collect()
}

#[test]
fn live_winch_redraw_is_visible_alternate_only_and_keeps_the_interval_under_output() {
    for (alt, continuous, new_cols, new_rows, expected) in [
        (true, false, 80, 24, &[(79, 24), (80, 24)][..]),
        (true, true, 80, 24, &[(79, 24), (80, 24)]),
        (true, false, 72, 20, &[(72, 20)]),
        (false, false, 80, 24, &[]),
        (false, false, 80, 20, &[(80, 20)]),
    ] {
        let daemon = Embedded::new();
        let home = daemon.home.path();
        let rt = daemon.runtime(Box::new(|_, _| {}));
        let log = home.join("winch");
        let (id, uuid) = spawn(
            &rt,
            home,
            &[
                // Darwin 27's /usr/bin/perl launcher does not reliably
                // retain the controlling tty when spawned directly.
                "/bin/sh",
                "-c",
                "exec /usr/bin/perl \"$@\"",
                "sh",
                "-e",
                WINCH,
                &libc::TIOCGWINSZ.to_string(),
                if alt { "1" } else { "0" },
                if continuous { "1" } else { "0" },
            ],
        );
        screen_has(&rt, id, "ready");
        drop(rt);

        let mut peer = observer(home);
        let (callback, rx) = events();
        let rt = daemon.runtime(callback);
        let id = rt
            .attach(
                uuid,
                Size {
                    cols: new_cols,
                    rows: new_rows,
                    cell_w: if alt { 9 } else { SIZE.cell_w },
                    ..SIZE
                },
            )
            .unwrap();
        observe(&rx, |ev| {
            matches!(ev, Seen::Summary(session, _) if session == id).then_some(())
        });
        if alt {
            // No resize, even a single different-grid update, while hidden.
            thread::sleep(Duration::from_millis(65));
            assert!(records(&log).is_empty());
        }
        rt.visible(id, true).unwrap();
        if !expected.is_empty() {
            let deadline = Instant::now() + WAIT;
            loop {
                let seen = records(&log);
                if seen.len() >= expected.len() {
                    break;
                }
                assert!(
                    Instant::now() < deadline,
                    "WINCH: alt={alt}, continuous={continuous}, seen={seen:?}, expected={expected:?}, screen={:?}",
                    (
                        rt.screen_text(id),
                        snapshot(&mut peer, uuid),
                        fs::read_to_string(&log)
                    )
                );
                thread::sleep(Duration::from_millis(2));
            }
        }
        thread::sleep(Duration::from_millis(65));
        let observed = records(&log);
        assert_eq!(
            observed.iter().map(|&(_, c, r)| (c, r)).collect::<Vec<_>>(),
            expected
        );
        if let [first, second] = &observed[..] {
            assert!(second.0 - first.0 >= 0.020, "WINCH records: {observed:?}");
        }
        rt.close(id).unwrap();
    }
}

#[test]
fn hidden_alternate_screen_resizes_locally_if_it_exits_before_first_show() {
    let uuid = test_uuid();
    let home = temp();
    let shared = Shared {
        queue: kqueue::Queue::new().unwrap(),
        inbox: Mutex::default(),
        atlas: Mutex::default(),
    };
    let (mut driver, mut peer) = driver(&shared, home.path());
    let (callback, rx) = events();
    let target = Size {
        cols: 96,
        rows: 28,
        ..SIZE
    };
    let history = b"\x1b[?1049h\x1b[?2048hretained";
    let id = inject_attach(
        &mut driver,
        &mut peer,
        target,
        history.len() as u64,
        &*callback,
    );
    driver.message(
        Message::Output {
            uuid,
            offset: 0,
            bytes: history.to_vec(),
        },
        &*callback,
    );
    assert!(matches!(driver.sessions[&id].redraw, Some(Redraw::WhenVisible(size)) if size == SIZE));
    driver.message(
        Message::Exit {
            uuid,
            exit: Exit::Code(7),
        },
        &*callback,
    );
    driver.command(Command::Visible(id, true), &*callback);
    flush(&mut driver);
    assert_quiet(&mut peer);
    let s = driver.sessions.get_mut(&id).unwrap();
    assert!(s.redraw.is_none() && s.write_closed);
    assert_eq!(
        s.summary.dropped_replies, 0,
        "local resize is not a dropped PTY reply"
    );
    s.tick(id, &*callback, Instant::now() + Duration::from_secs(1));
    assert!(rx.try_iter().any(|event| matches!(event, Seen::Summary(session, s) if session == id && s.exit == Some(Exit::Code(7)) && !s.io_error)));
    let mut atlas = shared.atlas.lock().unwrap();
    atlas.reset(64, 64);
    let mut frame = AnyoneFrame::default();
    let mut cells =
        vec![MaybeUninit::uninit(); usize::from(target.cols) * usize::from(target.rows)];
    let mut screen = s.screen.lock().unwrap();
    assert_eq!(
        screen.render_frame(&mut atlas, &mut cells, &mut frame),
        AnyoneRenderResult::AnyoneDrawn
    );
    assert_eq!((frame.cols, frame.rows), (target.cols, target.rows));
    assert!(screen.screen_text().unwrap().starts_with("retained"));
}

#[test]
fn hidden_alternate_screen_resizes_locally_on_disconnect_or_detached() {
    for detached in [false, true] {
        let home = temp();
        let shared = Shared {
            queue: kqueue::Queue::new().unwrap(),
            inbox: Mutex::default(),
            atlas: Mutex::default(),
        };
        let (mut driver, mut peer) = driver(&shared, home.path());
        let (callback, rx) = events();
        let uuid = test_uuid();
        let target = Size {
            cols: 100,
            rows: 30,
            ..SIZE
        };
        let history = b"\x1b[?1049h\x1b[?2048hretained";
        let id = inject_attach(
            &mut driver,
            &mut peer,
            target,
            history.len() as u64,
            &*callback,
        );
        driver.output(uuid, 0, history, &*callback);
        assert!(
            matches!(driver.sessions[&id].redraw, Some(Redraw::WhenVisible(size)) if size == SIZE)
        );

        if detached {
            driver.message(Message::Detached { uuid }, &*callback);
            assert!(
                rx.try_iter()
                    .any(|e| matches!(e, Seen::Detached(session) if session == id))
            );
            assert!(driver.sessions[&id].summary.exit.is_none());
        } else {
            // Keep the fake socket open to detect any accidentally queued resize.
            driver.disconnect_session(id);
            assert_eq!(driver.sessions[&id].summary.exit, Some(Exit::Unknown));
        }
        driver.command(Command::Visible(id, true), &*callback);
        flush(&mut driver);
        assert_quiet(&mut peer);
        let s = &driver.sessions[&id];
        assert!(s.redraw.is_none() && s.write_closed);
        assert_eq!(
            s.summary.dropped_replies, 0,
            "local resize is not a dropped PTY reply"
        );
        let mut screen = s.screen.lock().unwrap();
        assert!(screen.screen_text().unwrap().starts_with("retained"));
        screen.write(b"\x1b[18t");
        assert_eq!(screen.drain().replies.concat(), b"\x1b[8;30;100t");
    }
}

#[test]
fn deferred_redraw_skips_the_kick_if_the_screen_is_primary_on_first_show() {
    let uuid = test_uuid();
    for rows in [SIZE.rows, SIZE.rows + 1] {
        let home = temp();
        let shared = Shared {
            queue: kqueue::Queue::new().unwrap(),
            inbox: Mutex::default(),
            atlas: Mutex::default(),
        };
        let (mut driver, mut peer) = driver(&shared, home.path());
        let callback: &Callback = &|_, _| {};
        let target = Size {
            rows,
            cell_w: 9,
            ..SIZE
        };
        let history = b"\x1b[?1049halt";
        let end = history.len() as u64;
        let id = inject_attach(&mut driver, &mut peer, target, end, callback);
        driver.message(
            Message::Output {
                uuid,
                offset: 0,
                bytes: history.to_vec(),
            },
            callback,
        );
        assert!(matches!(
            driver.sessions[&id].redraw,
            Some(Redraw::WhenVisible(_))
        ));
        driver.message(
            Message::Output {
                uuid,
                offset: end,
                bytes: b"\x1b[?1049lprimary".to_vec(),
            },
            callback,
        );
        driver.command(Command::Visible(id, true), callback);
        flush(&mut driver);
        if rows != SIZE.rows {
            assert_eq!(
                request(&mut peer),
                Request::Resize {
                    request_id: 0,
                    uuid,
                    size: target
                }
            );
        }
        assert_quiet(&mut peer);
        let s = &driver.sessions[&id];
        assert!(s.redraw.is_none() && s.dirty_due.is_some());
        let mut screen = s.screen.lock().unwrap();
        assert!(screen.screen_text().unwrap().starts_with("primary"));
        screen.write(b"\x1b[16t");
        assert_eq!(screen.drain().replies.concat(), b"\x1b[6;16;9t");
    }
}

#[test]
fn same_size_host_resize_preserves_the_first_visible_redraw() {
    let uuid = test_uuid();
    let home = temp();
    let shared = Shared {
        queue: kqueue::Queue::new().unwrap(),
        inbox: Mutex::default(),
        atlas: Mutex::default(),
    };
    let (mut driver, mut peer) = driver(&shared, home.path());
    let callback: &Callback = &|_, _| {};
    let history = b"\x1b[?1049hready";
    let id = inject_attach(&mut driver, &mut peer, SIZE, history.len() as u64, callback);
    driver.output(uuid, 0, history, callback);
    assert!(matches!(
        driver.sessions[&id].redraw,
        Some(Redraw::WhenVisible(_))
    ));

    driver.command(Command::Visible(id, true), callback);
    flush(&mut driver);
    let Request::Resize {
        request_id, size, ..
    } = request(&mut peer)
    else {
        panic!("expected temporary resize");
    };
    assert_eq!(size, Size { cols: 79, ..SIZE });

    driver.command(Command::Resize(id, SIZE), callback);
    let s = &driver.sessions[&id];
    assert!(matches!(s.redraw, Some(Redraw::Waiting(waiting)) if waiting == request_id));
    assert!(s.screen.lock().unwrap().render_paused);

    driver.message(Message::Ok { request_id }, callback);
    let Some(Redraw::RestoreAt(due)) = driver.sessions[&id].redraw else {
        panic!("expected a restore deadline");
    };
    driver.command(Command::Resize(id, SIZE), callback);
    let s = &driver.sessions[&id];
    assert!(matches!(s.redraw, Some(Redraw::RestoreAt(unchanged)) if unchanged == due));
    assert!(s.screen.lock().unwrap().render_paused);
    flush(&mut driver);
    assert_quiet(&mut peer);
}

#[test]
fn resize_during_redraw_sends_new_target_and_cancels_the_old_deadline() {
    let uuid = test_uuid();
    let home = temp();
    let shared = Shared {
        queue: kqueue::Queue::new().unwrap(),
        inbox: Mutex::default(),
        atlas: Mutex::default(),
    };
    let (mut driver, mut peer) = driver(&shared, home.path());
    let (callback, rx) = events();
    let history = b"\x1b[?1049hready";
    let id = inject_attach(
        &mut driver,
        &mut peer,
        SIZE,
        history.len() as u64,
        &*callback,
    );
    driver.command(Command::Visible(id, true), &*callback);
    let screen = Arc::clone(&driver.sessions[&id].screen);
    let callback: Box<Callback> = Box::new(move |id, event| {
        if matches!(event, Event::Summary(_)) {
            assert!(
                screen.lock().unwrap().render_paused,
                "replay must hand off directly to redraw"
            );
        }
        callback(id, event);
    });
    driver.message(
        Message::Output {
            uuid,
            offset: 0,
            bytes: history.to_vec(),
        },
        &*callback,
    );
    flush(&mut driver);
    let Request::Resize {
        request_id, size, ..
    } = request(&mut peer)
    else {
        panic!("expected temporary resize")
    };
    assert_eq!(size, Size { cols: 79, ..SIZE });
    assert!(rx.try_iter().all(|event| !matches!(event, Seen::Dirty(_))));
    driver.message(
        Message::Output {
            uuid,
            offset: history.len() as u64,
            bytes: b"live".to_vec(),
        },
        &*callback,
    );
    let s = driver.sessions.get_mut(&id).unwrap();
    assert!(matches!(s.redraw, Some(Redraw::Waiting(waiting)) if waiting == request_id));
    assert!(s.screen.lock().unwrap().render_paused);
    s.tick(id, &*callback, Instant::now());
    assert!(rx.try_recv().is_err(), "narrow output must not wake render");
    driver.message(Message::Ok { request_id }, &*callback);
    assert!(matches!(
        driver.sessions[&id].redraw,
        Some(Redraw::RestoreAt(_))
    ));

    let new_size = Size {
        cols: 103,
        rows: 29,
        ..SIZE
    };
    driver.command(Command::Resize(id, new_size), &*callback);
    assert!(driver.sessions[&id].redraw.is_none());
    assert!(!driver.sessions[&id].screen.lock().unwrap().render_paused);
    assert_eq!(driver.sessions[&id].target, new_size);
    flush(&mut driver);
    assert_eq!(
        request(&mut peer),
        Request::Resize {
            request_id: 0,
            uuid,
            size: new_size
        }
    );
}

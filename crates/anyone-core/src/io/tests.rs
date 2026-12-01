use super::{
    kqueue::Queue,
    session::{DIRTY_INTERVAL, RootExit},
    *,
};
use crate::{
    ffi::{ANYONE_MOUSE_MOTION, AnyoneMouseEvent},
    pty::Exit,
    vt::{AnyoneFrame, AnyoneRenderResult, Effects, HOLD_LIMIT, pointer::Scroll},
};
use std::{ffi::OsString, path::Path, ptr, sync::mpsc, thread, time::Duration};

const SIZE: Size = Size {
    cols: 80,
    rows: 24,
    cell_w: 8,
    cell_h: 16,
};

fn shell(script: &str) -> Pty {
    // Supply an explicit environment: unit tests must not mutate the process
    // environment or read the real ANYONE_HOME concurrently with other tests.
    let command = SpawnCommand::prepare(
        &["/bin/sh".into(), "-c".into(), script.into()],
        Path::new("/tmp"),
    )
    .unwrap();
    Pty::spawn(command, SIZE, &[]).unwrap()
}

fn screen() -> Terminal {
    Terminal::new(SIZE.cols, SIZE.rows).unwrap()
}

#[test]
fn kevent_failure_is_session_local() {
    let faulty = shell("exec /bin/sleep 8");
    let pid = faulty.pid();
    let healthy =
        shell("IFS= read -r line; [ \"$line\" = ok ] || exit 90; printf 'still running\\n'");
    let shared = Arc::new(Shared {
        queue: Queue::new().unwrap(),
        inbox: Mutex::default(),
        atlas: Mutex::default(),
    });
    let worker = Arc::clone(&shared);
    let (tx, rx) = mpsc::channel();
    let (ready, started) = mpsc::sync_channel(1);
    let thread = thread::spawn(move || {
        let mut driver = Driver::new(&worker);
        driver.attach(1, faulty, screen()).unwrap();
        driver.attach(2, healthy, screen()).unwrap();
        worker.queue.fail_next_add(1, libc::EVFILT_WRITE);
        ready.send(()).unwrap();
        driver.run(&move |id, event| {
            if let Event::Summary(s) = event
                && let Some(exit) = s.exit
            {
                let _ = tx.send((id, s.io_error, exit));
            }
        })
    });
    let rt = Runtime {
        shared,
        id: thread.thread().id(),
        thread: Mutex::new(Some(thread)),
    };
    started.recv_timeout(Duration::from_secs(3)).unwrap();
    let failed_screen = rt.screen(1).unwrap();
    failed_screen.lock().unwrap().write(b"Z");
    rt.reset_glyphs(32, 8);
    let mut frame = AnyoneFrame::default();
    let mut cells = vec![MaybeUninit::uninit(); usize::from(SIZE.cols) * usize::from(SIZE.rows)];
    assert_eq!(
        rt.render_frame(1, &mut cells, &mut frame),
        AnyoneRenderResult::AnyoneDrawn
    );
    assert_eq!(frame.missing_count, 1);
    assert!(
        rt.shared
            .inbox
            .lock()
            .unwrap()
            .render_borrows
            .contains_key(&1)
    );
    rt.write(1, b"do not reach the PTY\n").unwrap();
    rt.write(2, b"ok\n").unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut exits = [(); 2].map(|()| {
        rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap()
    });
    exits.sort_unstable_by_key(|event| event.0);
    assert_eq!(
        exits,
        [
            (1, true, Exit::Signal(libc::SIGHUP)),
            (2, false, Exit::Code(0))
        ]
    );
    assert_eq!(rt.screen_text(1), Err(Error::Unknown));
    assert!(rt.shared.inbox.lock().unwrap().render_borrows.is_empty());
    assert!(rt.screen_text(2).unwrap().contains("still running"));
    assert_child_reaped(pid);
    rt.shutdown().unwrap();
    assert_eq!(Arc::strong_count(&failed_screen), 1);
    drop(failed_screen);
    // SAFETY: although the VT is gone, the latest glyph payload is guarded
    // by the atlas until the next frame or runtime free.
    let text = unsafe { (*frame.missing).text };
    assert_eq!(
        // SAFETY: the atlas also owns the immutable bytes named by text;
        // no other frame has been rendered and rt still owns the atlas.
        unsafe { std::slice::from_raw_parts(text.ptr, text.len) },
        b"Z"
    );
}

#[test]
fn concurrent_close_does_not_reinsert_render_borrow() {
    let rt = Runtime::new(Box::new(|_, _| {})).unwrap();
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
    assert!(rt.shared.inbox.lock().unwrap().render_borrows.is_empty());
    rt.shutdown().unwrap();
    assert_eq!(Arc::strong_count(&screen), 1);
}

#[test]
fn attach_rejects_failed_registration_and_reaps_child() {
    let shared = Shared {
        queue: Queue::new().unwrap(),
        inbox: Mutex::default(),
        atlas: Mutex::default(),
    };
    let mut driver = Driver::new(&shared);
    for (id, filter) in [(1, libc::EVFILT_READ), (2, libc::EVFILT_PROC)] {
        let child = shell("exec /bin/sleep 8");
        let pid = child.pid();
        shared.queue.fail_next_add(id, filter);
        assert_eq!(driver.attach(id, child, screen()), Err(Error::System));
        assert!(driver.sessions.is_empty());
        assert!(shared.inbox.lock().unwrap().sessions.is_empty());
        assert_child_reaped(pid);
    }
    shared.inbox.lock().unwrap().stopping = true;
    driver
        .run(&|_, _| panic!("rejected spawn published an event"))
        .unwrap();
}

#[test]
fn worker_panic_disconnects_waiters_and_reaps_child() {
    let timeout = Duration::from_secs(3);
    let child = shell("exec /bin/sleep 30");
    let pid = child.pid();
    let (failed, failure) = mpsc::channel();
    let rt = Arc::new(
        Runtime::new(Box::new(move |id, event| {
            if matches!(event, Event::RuntimeFailed) {
                failed.send(id).unwrap();
            }
        }))
        .unwrap(),
    );
    let (attached, session) = mpsc::sync_channel(1);
    let (resume, paused) = mpsc::sync_channel(1);
    rt.submit(|inbox| {
        inbox.commands.push_back(Command::PanicForTest(
            child,
            Box::new(screen()),
            attached,
            paused,
        ));
        Ok(())
    })
    .unwrap();
    let id = session.recv_timeout(timeout).unwrap();

    let (done, pasted) = mpsc::channel();
    let paste_rt = Arc::clone(&rt);
    let paste = thread::spawn(move || done.send(paste_rt.paste(id, "queued".into(), false)));
    // The worker is paused after attaching the child. Wait until paste has
    // handed its reply sender to the mailbox, then let the worker panic.
    let deadline = Instant::now() + timeout;
    while !rt
        .shared
        .inbox
        .lock()
        .unwrap()
        .commands
        .iter()
        .any(|cmd| matches!(cmd, Command::Input(queued, Input::Paste(..)) if *queued == id))
    {
        assert!(Instant::now() < deadline, "paste was not queued");
        thread::sleep(Duration::from_millis(1));
    }
    resume.send(()).unwrap();
    assert_eq!(pasted.recv_timeout(timeout).unwrap(), Err(Error::Stopped));
    paste.join().unwrap().unwrap();
    assert_eq!(failure.recv_timeout(timeout).unwrap(), 0);
    assert_child_reaped(pid);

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
    let rt = Runtime::new(Box::new(move |id, event| {
        match event {
            Event::Summary(_) | Event::MouseMode(_) => return,
            Event::Dirty => (),
            Event::RuntimeFailed => failed.send(id).unwrap(),
        }
        panic!("injected callback panic");
    }))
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
    let rt = Runtime::new(Box::new(move |id, event| {
        if matches!(event, Event::RuntimeFailed) {
            failed.send(id).unwrap();
        }
    }))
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
    let rt = Runtime::new(Box::new(move |_, event| {
        if matches!(event, Event::Dirty)
            && let Some(paused) = paused.lock().unwrap().take()
        {
            entered.send(()).unwrap();
            paused.recv_timeout(timeout).unwrap();
        }
    }))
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
        let rt = Runtime::new(Box::new(move |id, event| {
            if matches!(event, Event::RuntimeFailed) {
                failed.send(id).unwrap();
            }
        }))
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
    let rt = Runtime::new(Box::new(|_, _| {})).unwrap();
    rt.shutdown().unwrap();
    let run = |argv: &[&str], cwd: &str| {
        rt.spawn(Spawn {
            argv: argv.iter().map(OsString::from).collect(),
            cwd: cwd.into(),
            size: SIZE,
        })
        .err()
    };
    let not_executable = tempfile::NamedTempFile::new_in("/tmp").unwrap();
    for (argv, cwd) in [
        (&[][..], "/tmp"),
        (&["bin/sh"][..], "/tmp"),
        (&["/dev/null"][..], "/tmp"),
        (&[not_executable.path().to_str().unwrap()][..], "/tmp"),
        (&["/bin/sh"][..], "relative"),
        (&["/bin/sh"][..], "/dev/null"),
    ] {
        assert_eq!(run(argv, cwd), Some(Error::Invalid));
    }
    assert_eq!(run(&["/bin/sh"], "/tmp"), Some(Error::Stopped));
}

fn assert_child_reaped(pid: libc::pid_t) {
    assert_eq!(
        // SAFETY: this is the spawned child's PID. waitpid accepts NULL
        // status when we only need to check for ECHILD after reaping.
        unsafe { libc::waitpid(pid, ptr::null_mut(), libc::WNOHANG) },
        -1
    );
    assert_eq!(
        io::Error::last_os_error().raw_os_error(),
        Some(libc::ECHILD)
    );
}

#[test]
fn output_dirty_wakes_after_idle_and_coalesces_bursts() {
    let mut session = Session::new(None, Arc::new(Mutex::new(screen())));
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
    let mut session = Session::new(
        Some(shell("exec /bin/sleep 8")),
        Arc::new(Mutex::new(screen())),
    );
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
fn exit_drain_stops_at_eagain_without_eof() {
    let pty = shell("exec /bin/sleep 8");
    let shared = Shared {
        queue: Queue::new().unwrap(),
        inbox: Mutex::default(),
        atlas: Mutex::default(),
    };
    let mut session = Session::new(Some(pty), Arc::new(Mutex::new(screen())));
    // Simulate the observed leader exit while another writer retains the
    // slave. Using a live slave guarantees this exercises EAGAIN, not EOF.
    session.root_exit = RootExit::Exited(Exit::Code(4));
    session.service(&shared, 1, &mut [0; IO_BUDGET], Instant::now());
    assert!(session.read_drained && !session.eof);
    assert_eq!(session.summary.exit, Some(Exit::Code(4)));
}

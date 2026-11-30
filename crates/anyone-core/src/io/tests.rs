use super::*;
use std::path::Path;
use std::ptr;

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
        let mut driver = Driver::new(
            &worker,
            Box::new(move |id, event| {
                if let Event::Summary(s) = event
                    && let Some(exit) = s.exit
                {
                    let _ = tx.send((id, s.io_error, exit));
                }
            }),
        );
        driver.attach(1, faulty, screen()).unwrap();
        driver.attach(2, healthy, screen()).unwrap();
        worker.queue.fail_next_add(1, libc::EVFILT_WRITE);
        ready.send(()).unwrap();
        driver.run()
    });
    let rt = Runtime {
        shared,
        id: thread.thread().id(),
        thread: Mutex::new(Some(thread)),
    };
    started.recv_timeout(Duration::from_secs(3)).unwrap();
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
    assert!(rt.screen_text(2).unwrap().contains("still running"));
    assert_child_reaped(pid);
    rt.shutdown().unwrap();
}

#[test]
fn attach_rejects_failed_registration_and_reaps_child() {
    let shared = Shared {
        queue: Queue::new().unwrap(),
        inbox: Mutex::default(),
        atlas: Mutex::default(),
    };
    let mut driver = Driver::new(
        &shared,
        Box::new(|_, _| panic!("rejected spawn published an event")),
    );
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
    driver.run().unwrap();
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
    // SAFETY: no status buffer is needed to observe ECHILD after reaping.
    assert_eq!(
        unsafe { libc::waitpid(pid, ptr::null_mut(), libc::WNOHANG) },
        -1
    );
    assert_eq!(
        io::Error::last_os_error().raw_os_error(),
        Some(libc::ECHILD)
    );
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
    let callback: Callback = Box::new(move |_, event| {
        if matches!(event, Event::Dirty) {
            tx.send(()).unwrap();
        }
    });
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

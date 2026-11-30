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
    Pty::spawn(
        &["/bin/sh".into(), "-c".into(), script.into()],
        Path::new("/tmp"),
        SIZE,
        &[],
    )
    .unwrap()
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
        driver.attach(1, faulty, screen());
        driver.attach(2, healthy, screen());
        worker.queue.fail_next_write_add(1);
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
    // SAFETY: no status buffer is needed to observe ECHILD after reaping.
    assert_eq!(
        unsafe { libc::waitpid(pid, ptr::null_mut(), libc::WNOHANG) },
        -1
    );
    assert_eq!(
        io::Error::last_os_error().raw_os_error(),
        Some(libc::ECHILD)
    );
    rt.shutdown().unwrap();
}

#[test]
fn exit_drain_stops_at_eagain_without_eof() {
    let pty = shell("exec /bin/sleep 8");
    let shared = Shared {
        queue: Queue::new().unwrap(),
        inbox: Mutex::default(),
    };
    let mut session = Session::new(pty, Arc::new(Mutex::new(screen())));
    // Simulate the observed leader exit while another writer retains the
    // slave. Using a live slave guarantees this exercises EAGAIN, not EOF.
    session.root_exit = RootExit::Exited(Exit::Code(4));
    session.service(&shared, 1, &mut [0; IO_BUDGET], Instant::now());
    assert!(session.read_drained && !session.eof);
    assert_eq!(session.summary.exit, Some(Exit::Code(4)));
}

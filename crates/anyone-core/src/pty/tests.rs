use super::*;

#[test]
fn close_escalates_even_after_root_exits() {
    // This program inherits ignored HUP and TERM in the same process group.
    // The first run keeps the leader alive; the second leaves only the
    // grandchild and verifies that reaping the leader does not end cleanup.
    for keep_leader in [true, false] {
        let script = if keep_leader {
            "trap '' HUP TERM; /bin/sleep 8 & printf 'ready\\n'; wait"
        } else {
            "trap '' HUP TERM; /bin/sleep 8 & printf 'ready\\n'; exit 17"
        };
        let command = SpawnCommand::prepare(
            &["/bin/sh".into(), "-c".into(), script.into()],
            Path::new("/tmp"),
        )
        .unwrap();
        let mut pty = Pty::spawn(
            command,
            Size {
                cols: 80,
                rows: 24,
                cell_w: 8,
                cell_h: 16,
            },
            &[],
        )
        .unwrap();
        let master = pty.master().unwrap();
        let pgid = pty.pid();
        let timeout = Instant::now() + Duration::from_secs(3);
        let mut out = Vec::new();
        while !out.windows(5).any(|bytes| bytes == b"ready") {
            let mut buf = [0u8; 32];
            // SAFETY: live nonblocking master and writable local buffer.
            let n = unsafe { libc::read(master, buf.as_mut_ptr().cast(), buf.len()) };
            if n > 0 {
                out.extend_from_slice(&buf[..n as usize]);
            }
            assert!(Instant::now() < timeout, "child did not become ready");
            std::thread::sleep(Duration::from_millis(1));
        }
        if !keep_leader {
            while pty.reap().is_none() {
                assert!(Instant::now() < timeout, "root did not exit");
                std::thread::sleep(Duration::from_millis(1));
            }
            assert_eq!(pty.reap(), Some(Exit::Code(17)));
        }
        let grace = Duration::from_millis(40);
        let mut close = Closing::start(&mut pty, Instant::now(), grace);
        std::thread::sleep(grace);
        assert!(close.advance(&mut pty, Instant::now(), grace).is_some());
        std::thread::sleep(grace);
        assert!(close.advance(&mut pty, Instant::now(), grace).is_some());
        loop {
            pty.reap();
            let Some(due) = close.advance(&mut pty, Instant::now(), grace) else {
                break;
            };
            assert!(Instant::now() < timeout, "group survived SIGKILL");
            std::thread::sleep(due.saturating_duration_since(Instant::now()));
        }
        assert_eq!(
            pty.reap(),
            Some(if keep_leader {
                Exit::Signal(libc::SIGKILL)
            } else {
                Exit::Code(17)
            })
        );
        // SAFETY: pgid is the spawned leader's positive PID; zero only
        // checks whether the associated process group still exists.
        assert_eq!(unsafe { libc::kill(-pgid, 0) }, -1);
        assert_eq!(io::Error::last_os_error().raw_os_error(), Some(libc::ESRCH));
        assert_eq!(
            // SAFETY: query only the spawned leader; waitpid allows NULL
            // status when checking that the child has already been reaped.
            unsafe { libc::waitpid(pgid, ptr::null_mut(), libc::WNOHANG) },
            -1
        );
        assert_eq!(
            io::Error::last_os_error().raw_os_error(),
            Some(libc::ECHILD)
        );
    }
}

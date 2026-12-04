use super::descendants::Process;
use super::*;

fn shell(script: &str, cwd: &Path) -> Pty {
    let command =
        SpawnCommand::prepare(&["/bin/sh".into(), "-c".into(), script.into()], cwd).unwrap();
    Pty::spawn(
        command,
        Size {
            cols: 80,
            rows: 24,
            cell_w: 8,
            cell_h: 16,
        },
        &[],
    )
    .unwrap()
}

fn eventually<T>(mut check: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if let Some(value) = check() {
            return value;
        }
        assert!(
            Instant::now() < deadline,
            "test process did not reach the expected state"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn assert_pid_gone(pid: libc::pid_t) {
    eventually(|| {
        // SAFETY: signal zero only checks the recorded test PID.
        let rc = unsafe { libc::kill(pid, 0) };
        (rc == -1 && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)).then_some(())
    });
}

struct DetachedProcess(Process);

impl Drop for DetachedProcess {
    fn drop(&mut self) {
        let pid = self.0.identity.pid;
        if Process::read(pid).is_some_and(|current| current.identity == self.0.identity) {
            // SAFETY: this is the original test process, as confirmed above.
            unsafe { libc::kill(pid, libc::SIGKILL) };
        }
    }
}

#[test]
fn emergency_drop_kills_detached_children() {
    let home = tempfile::tempdir_in("/tmp").unwrap();
    let marker = home.path().join("detached.pid");
    let pty = shell(
        r#"
        /usr/bin/perl -MPOSIX -e '
            POSIX::setsid() >= 0 or die "setsid: $!";
            $SIG{HUP} = $SIG{TERM} = "IGNORE";
            open my $file, ">", "detached.pid" or die "open: $!";
            print {$file} "$$\n";
            close $file or die "close: $!";
            exec "/bin/sleep", 60 or die "exec: $!";
        ' </dev/null >/dev/null 2>&1 & wait
    "#,
        home.path(),
    );
    let root = pty.pid();
    let child = DetachedProcess(eventually(|| {
        let pid = std::fs::read_to_string(&marker).ok()?.trim().parse().ok()?;
        Process::read(pid)
    }));
    let pid = child.0.identity.pid;
    assert_eq!(child.0.pgid, pid);
    // No close request has taken a snapshot before this emergency drop.
    drop(pty);
    assert_pid_gone(root);
    assert_pid_gone(pid);
}

#[test]
#[ignore = "manual libproc latency measurement"]
fn measure_descendant_scan_latency() {
    let mut pty = shell(
        r#"
        i=0
        while [ "$i" -lt 24 ]; do
            /bin/sh -c '/bin/sleep 60 & wait' &
            i=$((i+1))
        done
        wait
    "#,
        Path::new("/tmp"),
    );
    let root = pty.pid();
    let pids = eventually(|| {
        let processes = Descendants::default().refresh(Some(root));
        (processes.len() == 48).then_some(processes.into_keys().collect::<Vec<_>>())
    });
    let mut initial = Vec::new();
    let mut refresh = Vec::new();
    for _ in 0..200 {
        let mut descendants = Descendants::default();
        let start = Instant::now();
        let first = descendants.refresh(Some(root));
        initial.push(start.elapsed());
        let start = Instant::now();
        let next = descendants.refresh(Some(root));
        refresh.push(start.elapsed());
        assert_eq!((first.len(), next.len()), (48, 48));
    }
    for (name, mut samples) in [("initial", initial), ("refresh", refresh)] {
        samples.sort_unstable();
        eprintln!(
            "{name} scan, 48 descendants, 200 samples: median {:?}, p95 {:?}, max {:?}",
            samples[100], samples[189], samples[199]
        );
    }
    pty.signal_close(libc::SIGKILL);
    drop(pty);
    assert_pid_gone(root);
    for pid in pids {
        assert_pid_gone(pid);
    }
}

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

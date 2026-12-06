use super::*;

use crate::{close_fixture, process_load};
use std::mem::MaybeUninit;
use std::os::unix::fs::MetadataExt;

const TEST_SIZE: Size = Size {
    cols: 80,
    rows: 24,
    cell_w: 8,
    cell_h: 16,
};

fn command(argv: &[&str], cwd: &Path) -> SpawnCommand {
    let argv: Vec<_> = argv.iter().map(OsString::from).collect();
    SpawnCommand::prepare(&argv, cwd).unwrap()
}

fn shell(script: &str, cwd: &Path) -> Pty {
    Pty::spawn(command(&["/bin/sh", "-c", script], cwd), TEST_SIZE, &[]).unwrap()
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

fn assert_controlling_terminal(argv: &[&str]) {
    let pty = Pty::spawn(command(argv, Path::new("/tmp")), TEST_SIZE, &[]).unwrap();
    let pid = pty.pid();
    let mut name = [0; 128];
    let mut info = MaybeUninit::<libc::proc_bsdinfo>::uninit();
    // SAFETY: the PTY keeps the master and child alive; both queries write
    // to correctly sized local buffers, and success initializes the results.
    let (slave, info) = unsafe {
        cvt(libc::ioctl(
            pty.master().unwrap(),
            TIOCPTYGNAME,
            name.as_mut_ptr(),
        ))
        .unwrap();
        assert_eq!(
            libc::proc_pidinfo(
                pid,
                libc::PROC_PIDTBSDINFO,
                0,
                info.as_mut_ptr().cast(),
                size_of::<libc::proc_bsdinfo>() as c_int,
            ) as usize,
            size_of::<libc::proc_bsdinfo>()
        );
        (CStr::from_ptr(name.as_ptr()), info.assume_init())
    };
    let device = std::fs::metadata(std::ffi::OsStr::from_bytes(slave.to_bytes())).unwrap();
    assert_eq!(info.e_tpgid, pid as u32, "foreground group for {argv:?}");
    assert_eq!(u64::from(info.e_tdev), device.rdev(), "slave for {argv:?}");
    drop(pty);
    assert_pid_gone(pid);
}

#[test]
fn sleep_controls_its_slave() {
    assert_controlling_terminal(&["/bin/sleep", "30"]);
}

#[test]
fn zsh_controls_its_slave() {
    assert_controlling_terminal(&["/bin/zsh", "-f", "-c", "IFS= read -r line"]);
}

#[test]
#[ignore = "release benchmark: Pty::spawn latency"]
fn measure_pty_spawn_latency() {
    const SAMPLES: usize = 300;
    let mut samples = Vec::with_capacity(SAMPLES);
    for index in 0..(20 + SAMPLES) {
        let command = command(&["/usr/bin/true"], Path::new("/tmp"));
        let start = Instant::now();
        let mut pty = Pty::spawn(command, TEST_SIZE, &[]).unwrap();
        let elapsed = start.elapsed();
        assert_eq!(eventually(|| pty.reap()), Exit::Code(0));
        if index >= 20 {
            samples.push(elapsed);
        }
    }
    samples.sort_unstable();
    eprintln!(
        "Pty::spawn, {SAMPLES} samples: P50 {:?}, P95 {:?}",
        (samples[SAMPLES / 2 - 1] + samples[SAMPLES / 2]) / 2,
        samples[SAMPLES * 95 / 100 - 1],
    );
}

#[test]
fn emergency_drop_kills_detached_children() {
    let home = tempfile::tempdir_in("/tmp").unwrap();
    let listener = close_fixture::Listener::new(home.path());
    let script = close_fixture::script(
        r#"
        POSIX::setsid() >= 0 or die "setsid: $!";
        $SIG{HUP} = $SIG{TERM} = "IGNORE";
        print $bus "READY $$\n";
        idle($bus);
    "#,
        "wait",
    );
    let pty = shell(&format!("printf pending-output\n{script}"), home.path());
    let root = pty.pid();
    let mut child = listener.accept();
    let pid = child.ready();
    // No close request has taken a snapshot before this emergency drop.
    drop(pty);
    assert_eq!(child.event(), "");
    assert_pid_gone(root);
    assert_pid_gone(pid);
}

#[test]
fn initial_snapshot_retries_before_delivering_hup() {
    let home = tempfile::tempdir_in("/tmp").unwrap();
    let listener = close_fixture::Listener::new(home.path());
    let mut pty = shell(
        &close_fixture::script(
            r#"
            POSIX::setsid() >= 0 or die "setsid: $!";
            $SIG{HUP} = sub { print $bus "HUP\n"; exit 0 };
            print $bus "READY $$\n";
            idle($bus);
            "#,
            "wait",
        ),
        home.path(),
    );
    let mut worker = listener.accept();
    let pid = worker.ready();
    let root = pty.pid();
    pty.failed_scans = 1;
    let mut closing = Closing::start(&mut pty, Instant::now(), CLOSE_GRACE);
    assert_eq!(closing.signal, 0);
    assert!(!child_waitable(root).unwrap());
    assert!(pty.descendants.is_none());
    let due = closing.due();
    assert!(closing.advance(&mut pty, due, CLOSE_GRACE).is_some());
    assert_eq!(closing.signal, libc::SIGHUP);
    assert_eq!(pty.descendants.as_ref().unwrap().records_len(), 1);
    assert_eq!(worker.event(), "HUP");
    eventually(|| pty.reap());
    assert_pid_gone(root);
    assert_pid_gone(pid);
}

#[test]
fn initial_snapshot_timeout_logs_incomplete_cleanup_once() {
    let mut pty = shell("IFS= read -r line", Path::new("/tmp"));
    pty.failed_scans = usize::MAX;
    let mut closing = Closing::start(&mut pty, Instant::now(), CLOSE_GRACE);
    assert_eq!(closing.signal, 0);
    let deadline = closing.deadline;
    assert!(closing.advance(&mut pty, deadline, CLOSE_GRACE).is_some());
    assert_eq!(closing.signal, libc::SIGHUP);
    let mut notices = Vec::new();
    pty.report_close_issues(|message| notices.push(message));
    assert!(notices.contains(&"PTY cleanup could not verify a process or group"));
    assert!(notices.contains(&"PTY initial process scan timed out; cleanup may be incomplete"));
    pty.report_close_issues(|_| panic!("notice was already reported"));
}

#[test]
#[ignore = "release benchmark: libproc scan latency near 1000 system processes"]
fn measure_descendant_scan_latency() {
    let _load = process_load::Load::reach(950);
    let home = tempfile::tempdir_in("/tmp").unwrap();
    let listener = close_fixture::Listener::new(home.path());
    let script = close_fixture::script(process_load::WORKER_TREE, "wait");
    let pty = shell(&script, home.path());
    let root = pty.pid();
    let mut worker = listener.accept();
    let pid = worker.ready();

    let mut initial = Vec::new();
    let mut refresh = Vec::new();
    let mut system_count = 0..=0;
    for _ in 0..200 {
        let mut descendants = Descendants::default();
        let start = Instant::now();
        let first = descendants.refresh(root, Some(root), None).unwrap();
        initial.push(start.elapsed());
        let start = Instant::now();
        let next = descendants.refresh(root, Some(root), None).unwrap();
        refresh.push(start.elapsed());
        let min = if *system_count.start() == 0 {
            first.min(next)
        } else {
            first.min(next).min(*system_count.start())
        };
        system_count = min..=first.max(next).max(*system_count.end());
        assert_eq!(descendants.records_len(), 48);
    }
    for (name, mut samples) in [("initial", initial), ("refresh", refresh)] {
        samples.sort_unstable();
        eprintln!(
            "{name} scan, {system_count:?} system processes, 48 descendants, 200 samples: median {:?}, p95 {:?}, max {:?}",
            (samples[99] + samples[100]) / 2,
            samples[189],
            samples[199]
        );
    }
    drop(pty);
    assert_eq!(worker.event(), "");
    assert_pid_gone(root);
    assert_pid_gone(pid);
}

#[test]
fn close_escalates_even_after_root_exits() {
    for keep_leader in [true, false] {
        let home = tempfile::tempdir_in("/tmp").unwrap();
        let listener = close_fixture::Listener::new(home.path());
        let root_script = if keep_leader {
            "wait"
        } else {
            "IFS= read -r line; exit 17"
        };
        let script = close_fixture::script(
            r#"
            $SIG{HUP} = $SIG{TERM} = "IGNORE";
            print $bus "READY $$\n";
            idle($bus);
        "#,
            root_script,
        );
        let script = if keep_leader {
            format!("trap '' HUP TERM\n{script}")
        } else {
            // This test has no reader on the master. Avoid echoing the input
            // that asks the root to exit, since Darwin drains a leader's tty
            // output before making it waitable.
            format!("/bin/stty -echo\n{script}")
        };
        let mut pty = shell(&script, home.path());
        let pgid = pty.pid();
        let mut worker = listener.accept();
        let pid = worker.ready();
        if !keep_leader {
            let input = b"done\n";
            // SAFETY: the master is live and input borrows initialized bytes.
            let n =
                unsafe { libc::write(pty.master().unwrap(), input.as_ptr().cast(), input.len()) };
            assert_eq!(n, input.len() as isize);
            assert_eq!(eventually(|| pty.reap()), Exit::Code(17));
        }
        let timeout = Instant::now() + Duration::from_secs(3);
        let grace = Duration::from_millis(40);
        let mut close = Closing::start(&mut pty, Instant::now(), grace);
        loop {
            pty.reap();
            let Some(due) = close.advance(&mut pty, Instant::now(), grace) else {
                break;
            };
            assert!(Instant::now() < timeout, "group survived SIGKILL");
            std::thread::sleep(due.saturating_duration_since(Instant::now()));
        }
        assert_eq!(
            eventually(|| pty.reap()),
            if keep_leader {
                Exit::Signal(libc::SIGKILL)
            } else {
                Exit::Code(17)
            }
        );
        assert_eq!(
            signal_process_group(pgid, 0, false),
            GroupStatus::Gone,
            "root group {pgid}: {}",
            io::Error::last_os_error()
        );
        assert_eq!(worker.event(), "");
        assert_pid_gone(pgid);
        assert_pid_gone(pid);
    }
}

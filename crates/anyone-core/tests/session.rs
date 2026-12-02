//! Custom harness: isolate the environment before starting any test threads.
#[path = "session/input.rs"]
mod input;
#[path = "session/pointer.rs"]
mod pointer;
mod support;

use anyone_core::ffi::*;
use anyoned::protocol::{Message, Request};
use std::ffi::OsString;
use std::io::Write;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::ptr;
use std::time::{Duration, Instant};
use support::{Runtime, deadline, peer};

fn main() {
    let home = tempfile::tempdir_in("/tmp").unwrap();
    std::fs::set_permissions(home.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let cache = home.path().join("env-cache.json");
    let vars = [
        ("PATH", "/usr/bin:/bin"),
        ("TERM", "old"),
        ("TERM_PROGRAM_VERSION", "old"),
        ("CLAUDECODE", "strip"),
        ("OTTY_X", "strip"),
        ("CLAUDE_CODE_X", "strip"),
        ("CLAUDE_CONFIG_DIR", "keep"),
        ("ANYONE_SESSION_ID", "old"),
    ]
    .map(|(k, v)| (OsString::from(k), OsString::from(v)));
    std::fs::write(
        &cache,
        serde_json::to_vec(&serde_json::json!({"mode":"-lc", "variables": vars})).unwrap(),
    )
    .unwrap();
    std::fs::set_permissions(cache, std::fs::Permissions::from_mode(0o600)).unwrap();
    // SAFETY: this custom test main has not created any threads. Rust ignores
    // SIGPIPE in some hosts; set it explicitly so the reset test is meaningful.
    unsafe {
        std::env::set_var("ANYONE_HOME", home.path());
        libc::signal(libc::SIGPIPE, libc::SIG_IGN);
        let mut mask = 0;
        libc::sigemptyset(&mut mask);
        libc::sigaddset(&mut mask, libc::SIGUSR1);
        assert_eq!(
            libc::pthread_sigmask(libc::SIG_BLOCK, &mask, ptr::null_mut()),
            0
        );
    }
    let server = anyoned::server::Server::open(anyoned::server::Config::new(home.path())).unwrap();
    let stop = std::sync::Arc::new(anyoned::server::Stop::default());
    let worker = std::thread::spawn({
        let stop = stop.clone();
        move || server.serve(Some(&stop)).unwrap()
    });
    deadline("ffi_and_reentry", ffi_and_reentry);
    deadline("terminal_environment_and_signals", || {
        terminal_environment_and_signals(home.path())
    });
    deadline(
        "spawn_does_not_inherit_host_fd",
        spawn_does_not_inherit_host_fd,
    );
    deadline("input_resize_and_winch", input_resize_and_winch);
    deadline("drain_exit_before_reporting", drain_exit_before_reporting);
    deadline(
        "reports_exit_while_nohup_retains_slave",
        reports_exit_while_nohup_retains_slave,
    );
    deadline("backpressure_and_fairness", backpressure_and_fairness);
    deadline("dirty_and_summary_limits", dirty_and_summary_limits);
    deadline("synchronized_output", synchronized_output);
    deadline(
        "continuous_sync_frames_keep_waking",
        continuous_sync_frames_keep_waking,
    );
    deadline(
        "osc52_summary_accepts_only_standard_clipboard",
        osc52_summary_accepts_only_standard_clipboard,
    );
    deadline("fd_lifetime_and_shutdown", || {
        fd_lifetime_and_shutdown(home.path());
    });
    deadline("replay_through_abi", replay_through_abi);
    deadline("restore_preserves_visible_dirty_rows", || {
        restore_preserves_visible_dirty_rows(home.path())
    });
    deadline(
        "render_rejects_invalid_abi_arguments",
        render_rejects_invalid_abi_arguments,
    );
    deadline("key_protocols", input::key_protocols);
    deadline(
        "pointer_reports_at_the_pty",
        input::pointer_reports_at_the_pty,
    );
    deadline(
        "caps_lock_preserves_layout_text",
        input::caps_lock_preserves_layout_text,
    );
    deadline("committed_text_and_focus", input::committed_text_and_focus);
    deadline("paste_and_paths", input::paste_and_paths);
    deadline(
        "mixed_writes_from_two_threads",
        input::mixed_writes_from_two_threads,
    );
    deadline("rejects_invalid_input", input::rejects_invalid_input);
    deadline(
        "scrollback_selection_and_typing",
        pointer::scrollback_selection_and_typing,
    );
    deadline(
        "rejects_invalid_pointer_input",
        pointer::rejects_invalid_pointer_input,
    );
    stop.request().unwrap();
    worker.join().unwrap();
    println!("session integration: 24 passed");
}

fn ffi_and_reentry() {
    use AnyoneStatus::*;
    let rt = Runtime::new(true);
    let id = rt.shell(r#"printf 'anyOne-online\n\033]2;reenter\007'; IFS= read -r got; [ "$got" = go ] || exit 90; printf 'anyOne-ok\n'; exit 3"#);
    let event = rt.until(|ev| ev.id == id && ev.title == "reenter");
    assert_eq!(event.reentrant_spawn, Some((AnyoneWouldBlock, 0)));
    let (write, screen, free) = event.reentry.unwrap();
    assert_eq!(write, AnyoneOk);
    assert!(screen.contains("anyOne-online"));
    assert_eq!(free, AnyoneWouldBlock);
    let exit = rt.exited(id);
    assert_eq!((exit.exit, exit.value), (AnyoneExitKind::AnyoneExitCode, 3));
    assert!(rt.screen(id).unwrap().contains("anyOne-ok"));
    assert_eq!(rt.write(id, b""), AnyoneNotRunning);
    assert_eq!(rt.close(id), AnyoneOk);
    assert_eq!(rt.screen(id), Err(AnyoneUnknownSession));
    assert_eq!(rt.close(id), AnyoneUnknownSession);
    assert_eq!(rt.write(id, b"x"), AnyoneUnknownSession);

    let id = rt.shell("printf '\\033]2;close-reentrantly\\007'; exec /bin/sleep 8");
    assert_eq!(
        rt.until(|ev| ev.id == id && ev.title == "close-reentrantly")
            .reentry
            .unwrap()
            .0,
        AnyoneOk
    );
    assert_eq!(rt.screen(id), Err(AnyoneUnknownSession));

    assert_eq!(
        rt.spawn(&["sh"], "/tmp", 80, 24).status,
        AnyoneInvalidArgument
    );
    assert_eq!(
        rt.spawn(&["/tmp/nonexistent-anyone-session-test"], "/tmp", 80, 24)
            .status,
        AnyoneInvalidArgument
    );
    assert_eq!(
        rt.spawn(&["/bin/sh"], "relative", 80, 24).status,
        AnyoneInvalidArgument
    );
    assert_eq!(
        rt.spawn(&["/bin/sh", "x\0y"], "/tmp", 80, 24).status,
        AnyoneInvalidArgument
    );
    assert_eq!(rt.spawn(&[], "/tmp", 80, 24).status, AnyoneInvalidArgument);
    // SAFETY: null and invalid lengths specifically allowed/rejected by the ABI.
    unsafe {
        assert_eq!(anyone_session_spawn(ptr::null(), ptr::null()).id, 0);
        assert_eq!(
            anyone_session_spawn(rt.raw, ptr::null()).status,
            AnyoneInvalidArgument
        );
        assert_eq!(
            anyone_session_write(rt.raw, id, ptr::null(), 1),
            AnyoneInvalidArgument
        );
        assert_eq!(
            anyone_session_write(rt.raw, id, b"x".as_ptr(), usize::MAX),
            AnyoneInvalidArgument
        );
        assert_eq!(
            anyone_session_resize(rt.raw, id, 0, 24, 8, 16),
            AnyoneInvalidArgument
        );
        assert_eq!(
            anyone_session_set_visible(rt.raw, id, true),
            AnyoneUnknownSession
        );
        assert_eq!(
            anyone_session_screen_text(ptr::null(), id).status,
            AnyoneInvalidArgument
        );
        assert_eq!(anyone_runtime_free(ptr::null_mut()), AnyoneOk);
        let without_callback = anyone_runtime_new(None, ptr::null_mut(), ptr::null(), 0);
        assert!(!without_callback.is_null());
        assert_eq!(anyone_runtime_free(without_callback), AnyoneOk);
    }
}

fn terminal_environment_and_signals(cwd: &Path) {
    let rt = Runtime::new(false);
    let script = format!(
        r#"
        [ -t 0 ] && [ -t 1 ] && [ -t 2 ] || exit 91
        [ "$TERM/$COLORTERM/$TERM_PROGRAM/$TERM_PROGRAM_VERSION" = 'xterm-256color/truecolor/anyOne/{}' ] || exit 93
        [ "${{CLAUDECODE+x}}${{OTTY_X+x}}${{CLAUDE_CODE_X+x}}/${{CLAUDE_CONFIG_DIR}}/$LANG" = '/keep/en_US.UTF-8' ] || exit 94
        printf 'pid=%s\nuuid=%s\ncwd=%s\n' "$$" "$ANYONE_SESSION_ID" "$(pwd -P)"
        /usr/bin/tty
        /bin/stty size
        /bin/ps -o pid=,pgid=,sess=,sigmask=,tpgid= -p "$$"
        printf '\033]2;ready\007'
        exec /bin/sleep 8
    "#,
        env!("CARGO_PKG_VERSION")
    );
    let cwd = cwd.canonicalize().unwrap();
    let result = rt.shell_in(&script, cwd.to_str().unwrap(), 120, 32);
    let ev = rt.until(|ev| {
        ev.id == result.id && (ev.title == "ready" || ev.exit != AnyoneExitKind::AnyoneNoExit)
    });
    assert_eq!(
        ev.exit,
        AnyoneExitKind::AnyoneNoExit,
        "early exit {}",
        ev.value
    );
    let text = rt.screen(result.id).unwrap();
    let mut lines = text.lines();
    let pid: libc::pid_t = lines
        .next()
        .unwrap()
        .strip_prefix("pid=")
        .unwrap()
        .parse()
        .unwrap();
    let uuid = lines.next().unwrap().strip_prefix("uuid=").unwrap();
    assert_eq!(uuid.as_bytes(), result.uuid);
    assert_eq!(uuid.len(), 36);
    for (i, b) in uuid.bytes().enumerate() {
        match i {
            8 | 13 | 18 | 23 => assert_eq!(b, b'-'),
            14 => assert_eq!(b, b'4'),
            19 => assert!(b"89ab".contains(&b)),
            _ => assert!(b.is_ascii_hexdigit() && !b.is_ascii_uppercase()),
        }
    }
    assert_eq!(
        lines.next().unwrap().strip_prefix("cwd=").unwrap(),
        cwd.to_str().unwrap()
    );
    assert!(lines.next().unwrap().starts_with("/dev/tty"));
    assert_eq!(lines.next(), Some("32 120")); // pre-spawn TIOCSWINSZ
    let fields: Vec<_> = lines.next().unwrap().split_whitespace().collect();
    assert_eq!(fields.len(), 5);
    assert_eq!(fields[0], pid.to_string());
    assert_eq!(fields[1], pid.to_string());
    // Darwin ps "sess" is a masked kernel address, not a SID.
    // SAFETY: pid is the positive PID reported by the running test child.
    assert_eq!(unsafe { libc::getsid(pid) }, pid);
    assert_eq!(fields[3].trim_start_matches('0'), "");
    assert_eq!(fields[4], pid.to_string()); // child's own foreground group
    // Darwin ps has no sigignore keyword: test inherited SIG_IGN reset by
    // observing a normally fatal SIGPIPE terminate this child after exec.
    // SAFETY: the ready event identifies our live test child; its positive
    // PID addresses only that child, not a group or the whole system.
    assert_eq!(unsafe { libc::kill(pid, libc::SIGPIPE) }, 0);
    let exit = rt.exited(result.id);
    assert_eq!(
        (exit.exit, exit.value),
        (AnyoneExitKind::AnyoneExitSignal, libc::SIGPIPE)
    );
    assert_reaped(pid);
}

fn spawn_does_not_inherit_host_fd() {
    let rt = Runtime::new(false);
    // SAFETY: open returns a new fd; no O_CLOEXEC was requested.
    let fd = unsafe { libc::open(c"/dev/null".as_ptr(), libc::O_RDONLY) };
    assert!(fd > 2);
    // SAFETY: open succeeded and no other owner has taken this descriptor.
    let host_only = unsafe { OwnedFd::from_raw_fd(fd) };
    assert_eq!(
        // SAFETY: host_only keeps the descriptor open; F_GETFD has no third argument.
        unsafe { libc::fcntl(host_only.as_raw_fd(), libc::F_GETFD) },
        0
    );
    let id = rt.shell(&format!(
        "( : <&{fd} ) 2>/dev/null && exit 92; [ ! -e /dev/fd/{fd} ]"
    ));
    let result = rt.exited(id);
    assert_eq!(
        (result.exit, result.value),
        (AnyoneExitKind::AnyoneExitCode, 0)
    );
}

fn input_resize_and_winch() {
    use AnyoneStatus::*;
    let rt = Runtime::new(false);
    // sh's read builtin can lose the last input byte when interrupted by a
    // WINCH trap (M2-a1 rework 3). Let cat read after the signal handler returns.
    let id = rt.shell(
        r#"
        /bin/stty -echo
        resized=0
        trap '/bin/stty size; printf "\033]2;winch\007"; resized=1' WINCH
        printf '\033]2;ready\007'
        while [ "$resized" = 0 ]; do /bin/sleep .01; done
        exec /bin/cat
    "#,
    );
    rt.until(|ev| ev.id == id && ev.title == "ready");
    assert_eq!(
        // SAFETY: rt keeps its live handle for the call; the dimensions are values.
        unsafe { anyone_session_resize(rt.raw, id, 100, 41, 9, 17) },
        AnyoneOk
    );
    rt.until(|ev| ev.id == id && ev.title == "winch");
    let text = rt.screen(id).unwrap();
    assert!(text.contains("41 100"), "{text:?}");
    assert_eq!(rt.write(id, b"only-cat\n"), AnyoneOk);
    rt.visible(id);
    rt.until(|ev| {
        ev.id == id
            && ev.kind == AnyoneEventKind::AnyoneDirty
            && rt.screen(id).unwrap().contains("only-cat")
    });
    assert_eq!(rt.close(id), AnyoneOk);
}

fn drain_exit_before_reporting() {
    let rt = Runtime::new(false);
    let mut data = tempfile::NamedTempFile::new_in("/tmp").unwrap();
    for i in 0..2048 {
        writeln!(data, "{i:04} {:-<94}", "fixture").unwrap();
    }
    assert_eq!(data.as_file().metadata().unwrap().len(), 204_800);
    let result = rt.shell_in(
        &format!("/bin/cat '{}'; exit 7", data.path().display()),
        "/tmp",
        100,
        2070,
    );
    let ev = rt.exited(result.id);
    assert_eq!((ev.exit, ev.value), (AnyoneExitKind::AnyoneExitCode, 7));
    let screen = rt.screen(result.id).unwrap();
    let lines: Vec<_> = screen.lines().filter(|line| !line.is_empty()).collect();
    assert_eq!(lines.len(), 2048);
    for (i, line) in lines.iter().enumerate() {
        assert_eq!(*line, format!("{i:04} {:-<94}", "fixture"));
    }
}

fn reports_exit_while_nohup_retains_slave() {
    let rt = Runtime::new(false);
    let start = Instant::now();
    let id = rt.shell(
        r#"
        trap '' HUP
        exec 3<&0
        /usr/bin/nohup /bin/sleep 30 <&3 >/dev/null 2>&1 &
        printf '%s %s\ndone\n' "$$" "$!"
        exit 4
    "#,
    );
    let event = rt
        .events
        .recv_timeout(Duration::from_secs(1).saturating_sub(start.elapsed()))
        .unwrap();
    assert_eq!(
        (event.id, event.exit, event.value),
        (id, AnyoneExitKind::AnyoneExitCode, 4)
    );
    let text = rt.screen(id).unwrap();
    let mut pids = text
        .lines()
        .next()
        .unwrap()
        .split_whitespace()
        .map(|pid| pid.parse::<libc::pid_t>().unwrap());
    let pgid = pids.next().unwrap();
    let background = pids.next().unwrap();
    assert!(text.lines().any(|line| line == "done"));
    // SAFETY: both positive PIDs were reported by our shell; getpgid checks
    // the background process survived leader exit in the original group.
    assert_eq!(unsafe { libc::getpgid(background) }, pgid);
    assert_reaped(pgid);
    assert_eq!(rt.write(id, b""), AnyoneStatus::AnyoneNotRunning);
    assert_eq!(rt.close(id), AnyoneStatus::AnyoneOk);
    drop(rt);
    // Free only disconnects. The explicitly requested close is executed
    // asynchronously by the daemon, including escalation for nohup children.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        // SAFETY: pgid is the test shell's group; signal 0 only probes it.
        if unsafe { libc::kill(-pgid, 0) } == -1 {
            let error = std::io::Error::last_os_error();
            match error.raw_os_error() {
                Some(libc::ESRCH) => break,
                // Darwin can briefly return EPERM during orphan teardown.
                // Like the daemon, keep waiting for actual group disappearance.
                Some(libc::EPERM) => (),
                _ => panic!("group existence probe failed: {error}"),
            }
        }
        assert!(
            Instant::now() < deadline,
            "explicit close did not clear the group"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn backpressure_and_fairness() {
    use AnyoneStatus::*;
    let rt = Runtime::new(false);
    let stuck = rt.shell("/bin/stty -echo -icanon; printf '\\033]2;stuck\\007'; exec /bin/sleep 8");
    rt.until(|ev| ev.id == stuck && ev.title == "stuck");
    let small = rt.shell("read a; printf '\\033]2;small\\007'");
    let flood = rt.shell("read a; exec /usr/bin/yes flood");
    let full = vec![b'x'; 8 * 1024 * 1024];
    assert_eq!(rt.write(stuck, &full), AnyoneOk);
    assert_eq!(rt.write(stuck, &full), AnyoneQueueFull);
    assert_eq!(rt.write(flood, b"go\n"), AnyoneOk);
    std::thread::sleep(Duration::from_millis(30));
    let start = Instant::now();
    assert_eq!(rt.write(small, b"go\n"), AnyoneOk);
    let ev = rt.until(|ev| ev.id == small && ev.title == "small");
    assert!(
        ev.at - start < Duration::from_millis(200),
        "other session took {:?}",
        ev.at - start
    );
    assert_eq!(rt.close(flood), AnyoneOk);
}

fn dirty_and_summary_limits() {
    let rt = Runtime::new(false);
    let visible = rt.shell("exec /usr/bin/yes visible");
    let hidden = rt.shell("exec /usr/bin/yes hidden");
    rt.visible(visible);
    let first = rt.until(|ev| ev.kind == AnyoneEventKind::AnyoneDirty);
    assert_eq!(first.id, visible);
    let mut count = 1;
    let end = first.at + Duration::from_secs(1);
    while Instant::now() < end
        && let Ok(ev) = rt
            .events
            .recv_timeout(end.saturating_duration_since(Instant::now()))
    {
        if ev.kind == AnyoneEventKind::AnyoneDirty {
            assert_ne!(ev.id, hidden);
            assert_eq!(ev.id, visible);
            count += usize::from(ev.at <= end);
        }
    }
    assert!((1..=260).contains(&count), "dirty={count}");
    assert_eq!(rt.close(visible), AnyoneStatus::AnyoneOk);
    assert_eq!(rt.close(hidden), AnyoneStatus::AnyoneOk);

    let id = rt.shell(
        r#"
        /bin/stty -echo
        printf '\033]2;ready\007'
        while IFS= read -r title; do
            printf '\033]2;%s\007' "$title"
            [ "$title" != 99 ] || exit 0
        done
    "#,
    );
    let ready = rt.until(|ev| ev.id == id && ev.title == "ready");
    let start = Instant::now();
    for i in 0..100 {
        std::thread::sleep(
            (start + Duration::from_millis(i * 10)).saturating_duration_since(Instant::now()),
        );
        assert_eq!(
            rt.write(id, format!("{i}\n").as_bytes()),
            AnyoneStatus::AnyoneOk
        );
    }
    let mut summaries = vec![ready];
    loop {
        let ev = rt.until(|ev| ev.id == id && ev.kind == AnyoneEventKind::AnyoneSummary);
        let done = ev.exit != AnyoneExitKind::AnyoneNoExit;
        summaries.push(ev);
        if done {
            break;
        }
    }
    let final_summary = summaries.last().unwrap();
    assert_eq!(final_summary.title, "99");
    let elapsed = final_summary.at - summaries[0].at;
    let expected = Duration::from_millis(250) * (summaries.len() as u32 - 1);
    // The worker records its deadline before invoking the callback; a
    // scheduler pause can shift the recorded callback timestamp.
    assert!(
        elapsed + Duration::from_millis(75) >= expected,
        "{} summaries over {elapsed:?}",
        summaries.len()
    );
}

fn synchronized_output() {
    let rt = Runtime::new(false);
    let id = rt.shell(
        r#"
        /bin/stty -echo
        IFS= read -r a
        printf '\033[?2026hheld\033]2;held\007'
        IFS= read -r a
        printf '\033[?2026lreleased\033]2;released\007'
        IFS= read -r a
        printf '\033[?2026hsecond\033]2;second\007'
        IFS= read -r a
    "#,
    );
    rt.visible(id);
    rt.until(|ev| ev.id == id && ev.kind == AnyoneEventKind::AnyoneDirty);
    rt.write(id, b"go\n");
    rt.until(|ev| ev.id == id && ev.title == "held");
    assert!(rt.events.recv_timeout(Duration::from_millis(300)).is_err());
    let release_sent = Instant::now();
    assert_eq!(rt.write(id, b"release\n"), AnyoneStatus::AnyoneOk);
    let first = rt.until(|ev| {
        ev.id == id && (ev.kind == AnyoneEventKind::AnyoneDirty || ev.title == "released")
    });
    assert_eq!(
        first.kind,
        AnyoneEventKind::AnyoneDirty,
        "release summary arrived before Dirty"
    );
    assert!(first.at - release_sent <= Duration::from_millis(150));
    rt.until(|ev| ev.id == id && ev.title == "released");
    assert!(rt.screen(id).unwrap().contains("heldreleased"));
    let hold_sent = Instant::now();
    assert_eq!(rt.write(id, b"again\n"), AnyoneStatus::AnyoneOk);
    rt.until(|ev| ev.id == id && ev.title == "second");
    let dirty = rt.until(|ev| ev.id == id && ev.kind == AnyoneEventKind::AnyoneDirty);
    assert!(
        (Duration::from_millis(950)..=Duration::from_secs(2)).contains(&(dirty.at - hold_sent))
    );
}

fn continuous_sync_frames_keep_waking() {
    const WINDOW: Duration = Duration::from_millis(1500);
    let mut file = tempfile::NamedTempFile::new_in("/tmp").unwrap();
    // Keep the adjacent l/h away from regular block boundaries. Each pass
    // ends inside a hold, so repeating cat does not release it between passes.
    let mut frame = [b'x'; 4096];
    let boundary = b"\x1b[?2026l\x1b[?2026h";
    frame[512..512 + boundary.len()].copy_from_slice(boundary);
    for _ in 0..2048 {
        file.write_all(&frame).unwrap();
    }

    let rt = Runtime::new(false);
    let result = rt.spawn(
        &[
            "/bin/sh",
            "-c",
            r#"
        /bin/stty -echo
        printf '\033]2;ready\007'
        IFS= read -r go || exit 1
        printf '\033[?2026h\033]2;streaming\007'
        while /bin/cat "$1"; do :; done
    "#,
            "sh",
            file.path().to_str().unwrap(),
        ],
        "/tmp",
        120,
        32,
    );
    assert_eq!(result.status, AnyoneStatus::AnyoneOk);
    let id = result.id;
    rt.until(|ev| ev.id == id && ev.title == "ready");
    rt.visible(id);
    rt.until(|ev| ev.id == id && ev.kind == AnyoneEventKind::AnyoneDirty);
    assert_eq!(rt.write(id, b"go\n"), AnyoneStatus::AnyoneOk);
    let started = rt.until(|ev| ev.id == id && ev.title == "streaming").at;
    let end = started + Duration::from_millis(3200);
    let mut last = started;
    loop {
        let deadline = end.min(last + WINDOW);
        match rt
            .events
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        {
            Ok(ev) if ev.id == id => {
                assert_eq!(
                    ev.exit,
                    AnyoneExitKind::AnyoneNoExit,
                    "stream ended before test stopped it"
                );
                if ev.kind != AnyoneEventKind::AnyoneDirty {
                    continue;
                }
                assert!(
                    ev.at.min(end) <= last + WINDOW,
                    "Dirty gap: {:?}",
                    ev.at - last
                );
                if ev.at >= end {
                    break;
                }
                last = ev.at;
            }
            Ok(_) => continue,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                assert_eq!(
                    deadline, end,
                    "no Dirty for {WINDOW:?} during continuous holds"
                );
                break;
            }
            Err(error) => panic!("IO events disconnected: {error}"),
        }
    }
    assert_eq!(rt.close(id), AnyoneStatus::AnyoneOk);
}

fn osc52_summary_accepts_only_standard_clipboard() {
    let rt = Runtime::new(false);
    let id = rt.shell(
        r#"
        printf '\033]52;p;ZGVuaWVk\007\033]2;primary\007'
        IFS= read -r go || exit 1
        printf '\033]52;c;YWNjZXB0ZWQ=\007\033]2;standard\007'
        IFS= read -r go
    "#,
    );
    let primary = rt.until(|ev| ev.id == id && ev.kind == AnyoneEventKind::AnyoneSummary);
    assert_eq!(primary.title, "primary");
    assert!(primary.clipboard.is_none());
    assert_eq!(rt.write(id, b"go\n"), AnyoneStatus::AnyoneOk);
    let standard = rt.until(|ev| ev.id == id && ev.title == "standard");
    assert_eq!(standard.clipboard.as_deref(), Some("accepted"));
    assert_eq!(rt.close(id), AnyoneStatus::AnyoneOk);
}

fn replay_through_abi() {
    use AnyoneRenderResult::*;
    use AnyoneStatus::*;
    let rt = Runtime::new(false);
    let mut bytes = vec![0; 64 * 1024 - 1];
    // A query begins in one IO chunk and finishes in the next.
    bytes.extend_from_slice(b"\x1b[6n\x1b[c\x1b]10;?\x07head");
    bytes.resize(128 * 1024 + 1, 0);
    bytes.extend_from_slice(b"\r\ntail");
    // SAFETY: rt and bytes are live; replay copies the initialized byte
    // range before the test modifies it.
    let id = unsafe { anyone_session_replay(rt.raw, bytes.as_ptr(), bytes.len(), 12, 2, 8, 16) };
    assert_ne!(id, 0);
    bytes.fill(b'!'); // Replay owns its copy by now.
    assert_eq!(rt.write(id, b"input"), AnyoneNotRunning);
    let exit = rt.exited(id);
    assert_eq!((exit.exit, exit.value), (AnyoneExitKind::AnyoneExitCode, 0));
    assert_eq!(exit.dropped_replies, 3);
    assert_eq!(rt.screen(id).unwrap(), "head\ntail");

    let mut frame = AnyoneFrame::default();
    let mut cells = [std::mem::MaybeUninit::<AnyoneRenderCell>::uninit(); 24];
    let capacity = std::mem::size_of_val(&cells);
    let cells = cells.as_mut_ptr().cast::<AnyoneRenderCell>();
    // SAFETY: rt owns the handle and this thread serializes rendering and
    // resets. cells and frame are separate, exclusive stack allocations;
    // capacity is the array's byte size. NULL cells with zero capacity and
    // NULL replay bytes are handled before any dereference.
    unsafe {
        assert_eq!(anyone_glyphs_reset(rt.raw, 16, 2), 1);
        assert_eq!(
            anyone_render_frame(rt.raw, id, ptr::null_mut(), 0, &mut frame),
            AnyoneBufferTooSmall
        );
        assert_eq!(
            anyone_render_frame(rt.raw, id, cells, capacity, &mut frame),
            AnyoneDrawn
        );
        assert_eq!(frame.missing_count, 7);
        assert_eq!(
            anyone_render_frame(rt.raw, id, cells, capacity, &mut frame),
            AnyoneUnchanged
        );
        assert_eq!(frame.missing_count, 0);
        assert_eq!(rt.close(id), AnyoneOk);
        assert_eq!(
            anyone_render_frame(rt.raw, id, cells, capacity, &mut frame),
            AnyoneRenderUnknownSession
        );
        assert_eq!(
            anyone_session_replay(rt.raw, ptr::null(), 1, 12, 2, 8, 16),
            0
        );
        let empty = anyone_session_replay(rt.raw, ptr::null(), 0, 12, 2, 8, 16);
        assert_ne!(empty, 0);
        assert_eq!(rt.exited(empty).value, 0);
    }
}

fn restore_preserves_visible_dirty_rows(home: &Path) {
    use AnyoneRenderResult::*;
    use anyoned::{
        protocol::{MAX_DATA, Uuid},
        ring::CAPACITY,
    };

    let rt = Runtime::new(false);
    let script = format!(
        r#"
        /bin/stty -echo -opost
        /bin/dd if=/dev/zero bs={MAX_DATA} count={} 2>/dev/null
        printf 'first\033[H\033]2;restore-ready\007'
        IFS= read -r go || exit 2
        printf '\033[2;1HZ\033[H\033]2;restore-changed\007'
        exec /bin/cat >/dev/null
    "#,
        CAPACITY / MAX_DATA + 1
    );
    let spawned = rt.shell_in(&script, home.to_str().unwrap(), 80, 24);
    let id = spawned.id;
    rt.visible(id);
    rt.until(|ev| ev.id == id && ev.title == "restore-ready");
    let mut frame = AnyoneFrame::default();
    let mut cells = [AnyoneRenderCell::default(); 80 * 24];
    let capacity = size_of_val(&cells);
    let mut draw = || {
        // SAFETY: the live handle and exclusive frame/cell buffers are serialized on this thread.
        unsafe { anyone_render_frame(rt.raw, id, cells.as_mut_ptr(), capacity, &mut frame) }
    };
    // SAFETY: owns the live runtime and renders on this thread only.
    assert_eq!(unsafe { anyone_glyphs_reset(rt.raw, 32, 32) }, 1);
    assert_eq!(draw(), AnyoneDrawn);
    assert_eq!(draw(), AnyoneUnchanged);

    assert_eq!(rt.write(id, b"go\n"), AnyoneStatus::AnyoneOk);
    rt.until(|ev| ev.id == id && ev.title == "restore-changed");
    // The title was the final output and may land in its own PTY read.
    // Allow the 250 ms tail check plus timer coalescing before observing it.
    std::thread::sleep(Duration::from_millis(400));
    // Prove the new snapshot did run before the renderer samples the screen.
    let uuid = Uuid::new(spawned.uuid).unwrap();
    let mut peer = peer::Peer::connect(home);
    peer.send(Request::Attach {
        request_id: 3,
        uuid,
        from: 0,
    });
    let Message::Attached {
        truncated: true,
        restore,
        ..
    } = peer.recv()
    else {
        panic!("expected truncated history")
    };
    assert!(
        restore.ends_with(b"\x1b]2;restore-changed\x1b\\"),
        "restore bytes: {:?}",
        String::from_utf8_lossy(&restore)
    );
    // This session is still visible, with the cursor at its old position;
    // only the new cell can make a frame dirty.
    assert_eq!(draw(), AnyoneDrawn);
    assert_ne!(cells[80].slot, 0);
    peer.send(Request::Close {
        request_id: 4,
        uuid,
    });
    loop {
        if matches!(peer.recv(), Message::Detached { uuid: actual } if actual == uuid) {
            break;
        }
    }
    rt.until(|ev| ev.id == id && ev.kind == AnyoneEventKind::AnyoneDetached);
    assert_eq!(rt.close(id), AnyoneStatus::AnyoneOk);
}

fn render_rejects_invalid_abi_arguments() {
    use AnyoneRenderResult::*;
    let rt = Runtime::new(false);
    // SAFETY: rt is live and replay accepts NULL bytes with length zero.
    let id = unsafe { anyone_session_replay(rt.raw, ptr::null(), 0, 1, 1, 8, 16) };
    assert_ne!(id, 0);
    let mut frame = AnyoneFrame::default();
    let mut cells = [AnyoneRenderCell::default(); 2];
    let capacity = std::mem::size_of::<AnyoneRenderCell>();
    let cells = cells.as_mut_ptr();
    // SAFETY: the live handle and writable stack outputs are used on this
    // thread only. The deliberately NULL or misaligned arguments are
    // rejected by the ABI checks before they can be dereferenced.
    unsafe {
        assert_eq!(
            anyone_render_frame(rt.raw, id, cells, capacity, &mut frame),
            AnyoneRenderError
        );
        assert_eq!(anyone_glyphs_reset(rt.raw, 16, 2), 1);
        assert_eq!(
            anyone_render_frame(ptr::null(), id, cells, capacity, &mut frame),
            AnyoneRenderError
        );
        assert_eq!(
            anyone_render_frame(rt.raw, id, cells, capacity, ptr::null_mut()),
            AnyoneRenderError
        );
        assert_eq!(
            anyone_render_frame(rt.raw, id, ptr::null_mut(), capacity, &mut frame),
            AnyoneRenderError
        );
        let misaligned_out = ptr::from_mut(&mut frame).wrapping_byte_add(1);
        assert_eq!(
            anyone_render_frame(rt.raw, id, cells, capacity, misaligned_out),
            AnyoneRenderError
        );
        assert_eq!(
            anyone_render_frame(rt.raw, id, cells.wrapping_byte_add(1), capacity, &mut frame),
            AnyoneRenderError
        );
        assert_eq!(
            anyone_render_frame(rt.raw, id, ptr::null_mut(), 0, &mut frame),
            AnyoneBufferTooSmall
        );
        assert_eq!(
            anyone_render_frame(rt.raw, id, cells, capacity, &mut frame),
            AnyoneDrawn
        );
    }
}

fn assert_reaped(pid: libc::pid_t) {
    assert_eq!(
        // SAFETY: pid names the test child; waitpid allows NULL status
        // when we only need to observe ECHILD after reaping.
        unsafe { libc::waitpid(pid, ptr::null_mut(), libc::WNOHANG) },
        -1
    );
    assert_eq!(
        std::io::Error::last_os_error().raw_os_error(),
        Some(libc::ECHILD)
    );
}

fn fd_count() -> usize {
    std::fs::read_dir("/dev/fd").unwrap().count()
}

fn fd_lifetime_and_shutdown(home: &Path) {
    let mut observer = peer::Peer::connect(home);
    let baseline = fd_count();
    let rt = Runtime::new(false);
    for _ in 0..20 {
        let id = rt.shell("exit 0");
        assert_eq!(rt.exited(id).value, 0);
        assert_eq!(rt.close(id), AnyoneStatus::AnyoneOk);
    }
    let mut not_executable = tempfile::NamedTempFile::new_in("/tmp").unwrap();
    not_executable
        .write_all(b"not an executable format")
        .unwrap();
    std::fs::set_permissions(
        not_executable.path(),
        std::fs::Permissions::from_mode(0o700),
    )
    .unwrap();
    assert_eq!(
        rt.spawn(&[not_executable.path().to_str().unwrap()], "/tmp", 80, 24)
            .status,
        AnyoneStatus::AnyoneSystemError
    );
    drop(not_executable);
    let mut pids = Vec::new();
    for _ in 0..3 {
        let id = rt.shell("printf '\\033]2;%s\\007' $$; exec /bin/sleep 8");
        let event = rt.until(|ev| ev.id == id && !ev.title.is_empty());
        pids.push(event.title.parse().unwrap());
        assert_eq!(event.dropped_replies, 0);
        assert_ne!(event.thread, 0);
    }
    drop(rt);
    let sessions = observer.list();
    for &pid in &pids {
        let session = sessions.iter().find(|session| session.pid == pid).unwrap();
        assert!(session.group_alive && session.exit.is_none());
        observer.send(Request::Close {
            request_id: 3,
            uuid: session.uuid,
        });
        assert_eq!(observer.recv(), Message::Ok { request_id: 3 });
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let sessions = observer.list();
        if sessions.iter().all(|s| !pids.contains(&s.pid)) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "close did not retire test sessions"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    for pid in pids {
        assert_reaped(pid);
    }
    assert!(fd_count() <= baseline);
}

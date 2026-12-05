use super::*;
use std::mem::MaybeUninit;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::{fs::PermissionsExt, process::CommandExt};
use std::process::Command;
use std::ptr;

#[test]
fn resize_delivers_winch_to_zsh() {
    let daemon = Daemon::new();
    let mut client = daemon.client();
    let id = uuid(300);
    client.spawn_argv(
        daemon.home(),
        id,
        &[
            "/bin/zsh",
            "-f",
            "-c",
            r#"
            /bin/stty -opost
            /bin/stty size
            TRAPWINCH() { /bin/stty size; exit 0 }
            printf ready
            while true; do /bin/sleep .02; done
            "#,
        ],
    );
    assert_eq!(client.output(id, 0, 11), b"24 80\nready");
    client.ok(Request::Resize {
        request_id: 3,
        uuid: id,
        size: Size {
            cols: 100,
            rows: 41,
            ..SIZE
        },
    });
    assert_eq!(client.output(id, 11, 7), b"41 100\n");
    assert_eq!(
        client.recv(),
        Message::Exit {
            uuid: id,
            exit: Exit::Code(0)
        }
    );
}

#[test]
fn zsh_can_open_dev_tty() {
    let daemon = Daemon::new();
    let mut client = daemon.client();
    let id = uuid(301);
    client.spawn_argv(daemon.home(), id, &["/bin/zsh", "-f", "-c", ": </dev/tty"]);
    assert_eq!(
        client.until(|m| matches!(m, Message::Exit { .. })),
        Message::Exit {
            uuid: id,
            exit: Exit::Code(0)
        }
    );
}

#[test]
fn ctrl_c_interrupts_zsh_foreground_command() {
    let daemon = Daemon::new();
    let mut client = daemon.client();
    let id = uuid(302);
    let pid = client.spawn_argv(
        daemon.home(),
        id,
        &[
            "/bin/zsh",
            "-f",
            "-c",
            "/bin/stty icanon isig intr '^C' -echo; printf ready; /bin/sleep 30; :",
        ],
    );
    assert_eq!(client.output(id, 0, 5), b"ready");
    eventually(|| {
        Command::new("/usr/bin/pgrep")
            .args(["-x", "-P", &pid.to_string(), "sleep"])
            .output()
            .unwrap()
            .status
            .success()
    });
    client.send(Request::Input {
        request_id: 3,
        uuid: id,
        bytes: vec![0x03],
    });
    assert_eq!(
        client.until(|m| matches!(m, Message::Exit { .. })),
        Message::Exit {
            uuid: id,
            exit: Exit::Signal(libc::SIGINT)
        }
    );
    eventually(|| {
        // SAFETY: signal zero only checks this test's recorded process group.
        (unsafe { libc::kill(-pid, 0) }) == -1
            && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
    });
}

#[test]
fn spawn_closes_non_cloexec_fds() {
    let daemon = Daemon::new();
    let mut client = daemon.client();
    // SAFETY: open and F_DUPFD return newly owned descriptors without CLOEXEC.
    let (low, high) = unsafe {
        let low = libc::open(c"/dev/null".as_ptr(), libc::O_RDONLY);
        assert!(low > 2);
        let low = OwnedFd::from_raw_fd(low);
        let high = libc::fcntl(low.as_raw_fd(), libc::F_DUPFD, 128);
        assert!(high >= 128);
        (low, OwnedFd::from_raw_fd(high))
    };
    let id = uuid(303);
    client.spawn_argv(
        daemon.home(),
        id,
        &[
            "/usr/bin/perl",
            "-e",
            "for (@ARGV) { exit 1 if open(my $fd, '<&', $_); }",
            &low.as_raw_fd().to_string(),
            &high.as_raw_fd().to_string(),
        ],
    );
    assert_eq!(
        client.until(|m| matches!(m, Message::Exit { .. })),
        Message::Exit {
            uuid: id,
            exit: Exit::Code(0)
        }
    );
}

#[test]
fn spawn_resets_ignored_and_blocked_signals() {
    let home = temp();
    let mut command = binary_command(home.path());
    // SAFETY: this changes signals only in the subprocess using signal-set
    // operations and sigaction/sigprocmask before the daemon binary execs.
    unsafe {
        command.pre_exec(|| {
            let action = libc::sigaction {
                sa_sigaction: libc::SIG_IGN,
                sa_mask: 0,
                sa_flags: 0,
            };
            for signal in [libc::SIGINT, libc::SIGHUP] {
                if libc::sigaction(signal, &action, ptr::null_mut()) == -1 {
                    return Err(std::io::Error::last_os_error());
                }
            }
            let mut mask = 0;
            libc::sigemptyset(&mut mask);
            libc::sigaddset(&mut mask, libc::SIGTERM);
            if libc::sigprocmask(libc::SIG_BLOCK, &mask, ptr::null_mut()) == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut daemon = Binary::spawn(command);
    let mut client = Client::connect(home.path());
    client.hello(VERSION, "spawn signals");
    for signal in [libc::SIGINT, libc::SIGHUP, libc::SIGTERM] {
        let id = uuid(310 + signal as u32);
        let pid = client.spawn_argv(home.path(), id, &["/bin/sleep", "30"]);
        let result = Command::new("/bin/ps")
            .args(["-o", "sigmask=", "-p", &pid.to_string()])
            .output()
            .unwrap();
        assert!(result.status.success());
        assert_eq!(
            u32::from_str_radix(str::from_utf8(&result.stdout).unwrap().trim(), 16),
            Ok(0)
        );
        // SAFETY: signal only the positive PID returned for this test's child.
        assert_eq!(unsafe { libc::kill(pid, signal) }, 0);
        assert_eq!(
            client.recv(),
            Message::Exit {
                uuid: id,
                exit: Exit::Signal(signal)
            }
        );
        assert_gone(pid);
    }
    assert!(daemon.term().success());
}

#[test]
fn embedded_spawn_resets_host_sigpipe() {
    let mut action = MaybeUninit::<libc::sigaction>::uninit();
    // SAFETY: query the current action into correctly sized storage without
    // changing the host's disposition. The Rust test host ignores SIGPIPE.
    let action = unsafe {
        assert_eq!(
            libc::sigaction(libc::SIGPIPE, ptr::null(), action.as_mut_ptr()),
            0
        );
        action.assume_init()
    };
    assert_eq!(action.sa_sigaction, libc::SIG_IGN);

    let daemon = Daemon::new();
    let mut client = daemon.client();
    let id = uuid(310 + libc::SIGPIPE as u32);
    let pid = client.spawn_argv(daemon.home(), id, &["/bin/sleep", "30"]);
    // SAFETY: signal only the positive PID returned for this test's child.
    assert_eq!(unsafe { libc::kill(pid, libc::SIGPIPE) }, 0);
    assert_eq!(
        client.recv(),
        Message::Exit {
            uuid: id,
            exit: Exit::Signal(libc::SIGPIPE)
        }
    );
    assert_gone(pid);
}

#[test]
fn spawn_failures_keep_wire_errors_and_leave_no_children() {
    let home = temp();
    let missing = home.path().join("missing");
    let no_exec = home.path().join("no-exec");
    fs::write(&no_exec, b"no execute permission\n").unwrap();
    fs::set_permissions(&no_exec, fs::Permissions::from_mode(0o600)).unwrap();
    let mut daemon = Binary::launch(home.path(), None);
    let mut client = Client::connect(home.path());
    client.hello(VERSION, "spawn failures");
    for (index, interpreter) in [&missing, &no_exec].into_iter().enumerate() {
        // The executable script passes request validation but its interpreter
        // cannot exec. Test this separately from rejection before fork.
        let script = home.path().join(format!("exec-{index}"));
        fs::write(&script, format!("#!{}\n", interpreter.display())).unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).unwrap();
        let id = uuid(320 + index as u32);
        for (path, code) in [
            (interpreter, ErrorCode::InvalidArgument),
            (&script, ErrorCode::System),
        ] {
            client.send(Request::Spawn {
                request_id: 2,
                uuid: id,
                argv: vec![path.to_str().unwrap().into()],
                cwd: home.path().to_str().unwrap().into(),
                env: vec![],
                size: SIZE,
            });
            assert!(
                matches!(client.recv(), Message::Error { request_id: 2, code: actual, .. } if actual == code)
            );
        }
    }
    assert!(client.list().is_empty());
    let result = Command::new("/bin/ps")
        .args(["-ax", "-o", "ppid="])
        .output()
        .unwrap();
    assert!(result.status.success());
    assert!(
        !str::from_utf8(&result.stdout)
            .unwrap()
            .lines()
            .any(|line| line.trim().parse::<i32>() == Ok(daemon.pid()))
    );
    let id = uuid(322);
    client.spawn_argv(home.path(), id, &["/usr/bin/true"]);
    assert_eq!(
        client.recv(),
        Message::Exit {
            uuid: id,
            exit: Exit::Code(0)
        }
    );
    assert!(daemon.term().success());
}

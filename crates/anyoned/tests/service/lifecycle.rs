use super::*;
use anyoned::server::{self, Config};
use std::os::unix::{
    fs::{MetadataExt, PermissionsExt, symlink},
    net::{UnixListener, UnixStream},
};

fn mode(path: &std::path::Path) -> u32 {
    fs::symlink_metadata(path).unwrap().permissions().mode() & 0o7777
}

#[test]
fn stale_socket_single_instance_and_live_socket_recovery() {
    let home = temp();
    let path = socket(home.path());
    let run = path.parent().unwrap();
    fs::create_dir(run).unwrap();
    fs::set_permissions(home.path(), fs::Permissions::from_mode(0o755)).unwrap();
    fs::set_permissions(run, fs::Permissions::from_mode(0o755)).unwrap();
    drop(UnixListener::bind(&path).unwrap());
    assert!(path.exists());
    let mut daemon = Daemon::start(home, Duration::from_secs(600));
    let mut first = daemon.client();
    let lock = run.join("anyoned.lock");
    let log = run.join("anyoned.log");
    let meta = fs::metadata(&lock).unwrap();
    assert_eq!(mode(daemon.home()), 0o700);
    assert_eq!(mode(run), 0o700);
    assert_eq!(mode(&path), 0o600);
    assert_eq!(mode(&lock), 0o600);
    assert_eq!(mode(&log), 0o600);
    let err = server::run(Config::new(daemon.home()), None).unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::AddrInUse);
    assert!(first.list().is_empty());
    fs::remove_file(&path).unwrap();
    let mut second = daemon.client();
    assert!(second.list().is_empty());
    assert!(first.list().is_empty());
    assert_eq!(mode(&path), 0o600);
    assert!(
        fs::read_to_string(&log)
            .unwrap()
            .contains("rebound missing socket")
    );
    daemon.stop();
    daemon.wait().unwrap();
    assert!(!path.exists());
    let after = fs::metadata(lock).unwrap();
    assert_eq!((after.dev(), after.ino()), (meta.dev(), meta.ino()));
}

#[test]
fn failed_socket_refresh_preserves_sessions_and_retries() {
    let daemon = Daemon::new();
    let mut client = daemon.client();
    let uuid = uuid(31);
    client.spawn(
        daemon.home(),
        uuid,
        "/bin/stty -echo; printf ready; IFS= read -r line; printf '%s' \"$line\"",
    );
    assert_eq!(client.output(uuid, 0, 5), b"ready");
    let path = socket(daemon.home());
    let blocker = daemon.home().join("blocker");
    fs::write(&blocker, b"not a socket").unwrap();
    fs::rename(blocker, &path).unwrap();
    let log = path.with_file_name("anyoned.log");
    eventually(|| {
        fs::read_to_string(&log)
            .unwrap()
            .contains("socket refresh failed")
    });
    assert_eq!(fs::read(&path).unwrap(), b"not a socket");
    assert!(client.list()[0].group_alive);
    client.send(Request::Input {
        request_id: 3,
        uuid,
        bytes: b"alive\n".to_vec(),
    });
    client.until(|m| matches!(m, Message::Output { bytes, .. } if bytes.ends_with(b"alive")));
    fs::remove_file(path).unwrap();
    assert_eq!(daemon.client().list()[0].uuid, uuid);
}

#[test]
fn unavailable_log_does_not_prevent_serving_and_never_follows_symlinks() {
    let home = temp();
    let log = home.path().join("run/anyoned.log");
    let target = home.path().join("target");
    fs::create_dir(home.path().join("run")).unwrap();
    fs::write(&target, b"unchanged").unwrap();
    symlink(&target, &log).unwrap();
    let daemon = Daemon::start(home, Duration::from_secs(600));
    assert!(daemon.client().list().is_empty());
    assert_eq!(fs::read(&target).unwrap(), b"unchanged");
    assert_eq!(fs::read_link(&log).unwrap(), target);
}

#[test]
fn rejects_symlinks_and_does_not_remove_non_socket_or_lock() {
    let temp_dir = temp();
    let home = temp_dir.path().join("home");
    let target = temp_dir.path().join("target");
    fs::create_dir(&target).unwrap();
    symlink(&target, &home).unwrap();
    assert_eq!(
        server::run(Config::new(&home.join(".")), None)
            .unwrap_err()
            .kind(),
        std::io::ErrorKind::PermissionDenied
    );
    fs::remove_file(&home).unwrap();
    fs::create_dir(&home).unwrap();
    let run = home.join("run");
    symlink(&target, &run).unwrap();
    assert_eq!(
        server::run(Config::new(&home), None).unwrap_err().kind(),
        std::io::ErrorKind::PermissionDenied
    );
    fs::remove_file(&run).unwrap();
    fs::create_dir(&run).unwrap();
    let path = socket(&home);
    fs::write(&path, "not a socket").unwrap();
    let lock = run.join("anyoned.lock");
    let dummy = target.join("dummy");
    fs::write(&dummy, "must remain unchanged").unwrap();
    symlink(&dummy, &lock).unwrap();
    assert!(server::run(Config::new(&home), None).is_err());
    assert_eq!(fs::read_link(&lock).unwrap(), dummy);
    fs::remove_file(&lock).unwrap();
    assert_eq!(
        server::run(Config::new(&home), None).unwrap_err().kind(),
        std::io::ErrorKind::PermissionDenied
    );
    assert!(lock.is_file());
    assert_eq!(fs::read_to_string(&path).unwrap(), "not a socket");
    assert_eq!(fs::read_to_string(&dummy).unwrap(), "must remain unchanged");
}

#[test]
fn binary_reports_endpoint_startup_errors_on_stderr() {
    let home = temp();
    let daemon = Daemon::start(home, Duration::from_secs(600));
    let _client = daemon.client();
    let second = binary_command(daemon.home()).output().unwrap();
    assert!(!second.status.success());
    assert!(
        String::from_utf8(second.stderr)
            .unwrap()
            .contains("lock is already held")
    );

    let home = temp();
    symlink(daemon.home(), home.path().join("run")).unwrap();
    let invalid = binary_command(home.path()).output().unwrap();
    assert!(!invalid.status.success());
    assert!(
        String::from_utf8(invalid.stderr)
            .unwrap()
            .contains("not an owned real directory")
    );
}

#[test]
fn reports_overlong_socket_path_without_creating_runtime_files() {
    let short = temp();
    let home = short.path().join("x".repeat(100));
    let path = home.join("run/anyoned.sock");
    let error = server::run(Config::new(&home), None).unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
    assert!(
        error
            .to_string()
            .contains(&format!("{} bytes", path.as_os_str().len()))
    );
    assert!(error.to_string().contains("104"));
    let output = binary_command(&home).output().unwrap();
    assert!(!output.status.success());
    assert!(
        String::from_utf8(output.stderr)
            .unwrap()
            .contains(&error.to_string())
    );
    assert!(!home.exists());
}

#[test]
fn idle_timeout_waits_for_connections_and_orphan_group() {
    let idle = Duration::from_millis(110);
    let (mut daemon, mut client) = Daemon::start_connected(temp(), idle);
    daemon.assert_running_for(idle * 2);
    assert!(client.list().is_empty());
    let uuid = uuid(11);
    let group = client.spawn(
        daemon.home(),
        uuid,
        r#"
        /usr/bin/nohup /bin/sh -c ': >armed; while [ ! -f release ]; do /bin/sleep .1; done' </dev/null >/dev/null 2>&1 &
        while [ ! -f armed ]; do /bin/sleep .05; done
        printf exposed
        exit 5
    "#,
    );
    assert_eq!(client.output(uuid, 0, 7), b"exposed");
    assert_eq!(
        client.recv(),
        Message::Exit {
            uuid,
            exit: Exit::Code(5)
        }
    );
    assert!(client.list()[0].group_alive);
    let path = socket(daemon.home());
    drop(client);
    daemon.assert_running_for(idle * 2);
    assert!(path.exists());
    fs::write(daemon.home().join("release"), []).unwrap();
    daemon.wait().unwrap();
    assert_gone(group);
    assert!(!path.exists());
    assert!(path.with_file_name("anyoned.lock").is_file());
}

#[test]
fn stop_upgrades_all_groups_in_parallel_in_hup_term_kill_order() {
    let mut daemon = Daemon::new();
    let mut client = daemon.client();
    let mut groups = Vec::new();
    for i in 0..3 {
        let uuid = uuid(20 + i);
        let script = format!(
            r#"
            trap 'printf H >>order{i}' HUP
            trap 'printf T >>order{i}' TERM
            printf ready
            while :; do /bin/sleep 1 & wait; done
        "#
        );
        groups.push(client.spawn(daemon.home(), uuid, &script));
        assert_eq!(client.output(uuid, 0, 5), b"ready");
    }
    let start = Instant::now();
    daemon.stop();
    daemon.wait().unwrap();
    let elapsed = start.elapsed();
    assert!(
        elapsed >= Duration::from_secs(4) && elapsed < Duration::from_secs(8),
        "stop took {elapsed:?}"
    );
    for (i, group) in groups.into_iter().enumerate() {
        assert_gone(group);
        assert_eq!(
            fs::read(daemon.home().join(format!("order{i}"))).unwrap(),
            b"HT"
        );
    }
    assert!(!socket(daemon.home()).exists());
}

#[test]
fn binary_uses_pty_with_original_umask_no_inherited_fds_and_stops_on_sigterm() {
    let home = temp();
    let mut daemon = Binary::launch(home.path(), Some(0o027));
    let mut client = Client::connect(home.path());
    client.send(Request::Hello {
        request_id: 1,
        protocol: VERSION,
        client_version: "bin test".into(),
    });
    assert!(
        matches!(client.recv(), Message::Hello { request_id: 1, protocol: VERSION, alive_sessions: 0, pid, .. } if pid == daemon.pid())
    );
    let uuid = uuid(25);
    let pid = client.spawn(
        home.path(),
        uuid,
        r#"
        [ -t 0 ] && [ -t 1 ] && [ -t 2 ] || exit 20
        case $(umask) in 0027|027) ;; *) exit 21 ;; esac
        for fd in /dev/fd/*; do
            case "$fd" in /dev/fd/0|/dev/fd/1|/dev/fd/2) ;; *) [ ! -e "$fd" ] || exit 22 ;; esac
        done
        set -- $(/bin/ps -o sigmask= -p "$$")
        case "$1" in ''|*[!0]*) printf '%s' "$1" >unexpected-mask; exit 23 ;; esac
        printf finished
        exit 7
    "#,
    );
    let first = client.recv();
    assert_eq!(
        first,
        Message::Output {
            uuid,
            offset: 0,
            bytes: b"finished".to_vec()
        },
        "unexpected mask: {:?}",
        fs::read_to_string(home.path().join("unexpected-mask"))
    );
    assert_eq!(
        client.recv(),
        Message::Exit {
            uuid,
            exit: Exit::Code(7)
        }
    );
    assert_gone(pid);
    assert!(daemon.term().success());
    assert!(!socket(home.path()).exists());
    assert!(home.path().join("run/anyoned.lock").is_file());
}

#[test]
fn binary_sigterm_cleans_up_a_single_sleep_without_query_failure() {
    let home = temp();
    let mut daemon = Binary::launch(home.path(), None);
    let mut client = Client::connect(home.path());
    assert_eq!(client.hello(VERSION, "sigterm test"), 0);
    let pid = client.spawn_argv(home.path(), uuid(0), &["/bin/sleep", "600"]);

    assert!(daemon.term().success());
    assert_gone(pid);
    let log = fs::read_to_string(home.path().join("run/anyoned.log")).unwrap();
    assert!(
        !log.contains("PTY cleanup could not verify a process or group"),
        "{log}"
    );
}

#[test]
fn binary_survives_broken_socket_writes_with_default_sigpipe() {
    let home = temp();
    let mut daemon = Binary::launch(home.path(), None);
    let mut healthy = Client::connect(home.path());
    assert_eq!(healthy.hello(VERSION, "control"), 0);
    for _ in 0..12 {
        let mut dead = Client::connect(home.path());
        dead.hello(VERSION, "disconnect during reply");
        dead.0.shutdown(Shutdown::Read).unwrap();
        let list = Request::List { request_id: 11 }.encode().unwrap();
        let _ = dead.0.write_all(&list.repeat(256));
        // Keep the write side open until another round has run, so the daemon
        // can hit EPIPE instead of always observing read EOF first.
        assert!(healthy.list().is_empty());
    }
    assert!(healthy.list().is_empty());
    assert!(daemon.term().success());
    assert!(UnixStream::connect(socket(home.path())).is_err());
}

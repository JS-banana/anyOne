use super::*;
use crate::io::{
    Error, Event, Spawn,
    test_support::{RealDaemon, temp},
};
use anyoned::protocol::Size;
use std::{
    fs,
    os::unix::{
        fs::{PermissionsExt, symlink},
        net::UnixListener,
    },
    path::Path,
    process::{Command, Stdio},
    sync::mpsc,
    thread,
};

fn spec(home: &Path) -> Spawn {
    Spawn {
        argv: ["/usr/bin/true"].into_iter().map(Into::into).collect(),
        cwd: home.into(),
        size: Size {
            cols: 80,
            rows: 24,
            cell_w: 8,
            cell_h: 16,
        },
    }
}

fn receive(socket: &mut UnixStream) -> Request {
    let mut prefix = [0; 4];
    socket.read_exact(&mut prefix).unwrap();
    let mut frame = vec![0; 4 + protocol::frame_len(prefix).unwrap()];
    frame[..4].copy_from_slice(&prefix);
    socket.read_exact(&mut frame[4..]).unwrap();
    Request::decode(&frame).unwrap()
}

#[test]
fn hello_selects_compatible_replace_or_incompatible() {
    let installed = Path::new("/usr/bin/true");
    let installed_version = replacement_version(installed).unwrap();
    let advertised = format!("{installed_version}{}", protocol::RELEASE_SUFFIX);
    let pid = std::process::id() as i32;
    let v1 = protocol::VERSION;
    let v2 = v1 + 1;
    for (version, build, expected, alive, shutdown, result) in [
        (
            v1,
            installed_version.as_str(),
            Some(installed),
            0,
            None,
            Some(false),
        ),
        (
            v1,
            advertised.as_str(),
            Some(installed),
            0,
            None,
            Some(false),
        ),
        (v1, "other", Some(installed), 0, Some(false), None),
        (v1, "other", Some(installed), 1, None, Some(true)),
        (v1, "other", Some(installed), 0, Some(true), Some(true)),
        (v1, "0.1.0", Some(installed), 1, None, Some(true)),
        (
            v1,
            "other",
            Some(Path::new("/dev/null")),
            0,
            None,
            Some(true),
        ),
        (v1, "other", None, 0, None, Some(false)),
        (v2, "other", Some(installed), 0, Some(false), None),
        (v2, "other", Some(installed), 0, Some(true), None),
        (v2, "other", Some(installed), 1, None, None),
    ] {
        let home = temp();
        let listener = listener(home.path());
        let client = UnixStream::connect(home.path().join("run/anyoned.sock")).unwrap();
        let (mut peer, _) = listener.accept().unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let supports_release = build.ends_with(protocol::RELEASE_SUFFIX);
        let build = build.to_owned();
        let worker = std::thread::spawn(move || {
            let Request::Hello {
                request_id,
                protocol,
                client_version,
            } = receive(&mut peer)
            else {
                panic!("first request must be hello");
            };
            assert_eq!(protocol, protocol::VERSION);
            assert_eq!(
                client_version.strip_suffix(protocol::RELEASE_SUFFIX),
                Some(env!("ANYONE_VERSION"))
            );
            let reply = Message::Hello {
                request_id,
                protocol: version,
                daemon_version: build,
                pid,
                alive_sessions: alive,
            }
            .encode()
            .unwrap();
            // Exercise split headers and payloads as well as complete frames.
            for chunk in reply.chunks(3) {
                peer.write_all(chunk).unwrap();
            }
            if let Some(busy) = shutdown {
                let Request::Shutdown { request_id } = receive(&mut peer) else {
                    panic!("old daemon without sessions must be asked to shut down");
                };
                let reply = if busy {
                    Message::Error {
                        request_id,
                        code: ErrorCode::Busy,
                        message: String::new(),
                    }
                } else {
                    Message::Ok { request_id }
                };
                peer.write_all(&reply.encode().unwrap()).unwrap();
            }
            let mut rest = Vec::new();
            peer.read_to_end(&mut rest).unwrap();
            assert!(rest.is_empty());
        });
        let attempt = Attempt {
            deadline: Instant::now() + Duration::from_secs(2),
            stopping: &|| false,
        };
        let handshake = handshake(client, &attempt, expected, expected.is_some()).unwrap();
        match (result, shutdown, handshake) {
            (Some(expected), _, Handshake::Ready(socket, actual, guarded)) => {
                assert_eq!(guarded, supports_release);
                if expected {
                    let Some(OutdatedPeer {
                        process: Some(process),
                        ..
                    }) = actual
                    else {
                        panic!("missing peer identity: {actual:?}");
                    };
                    assert_eq!(process.pid, pid);
                    assert_eq!(Some(process.started_at), observe::start_time(pid).unwrap());
                } else {
                    assert!(actual.is_none());
                }
                assert_eq!(
                    (&socket).read(&mut [0]).unwrap_err().kind(),
                    io::ErrorKind::WouldBlock
                );
            }
            (None, Some(false), Handshake::Replace(old_pid)) => assert_eq!(old_pid, pid),
            (None, _, Handshake::Incompatible) => assert_eq!(version, v2),
            other => panic!("unexpected handshake result: {other:?}"),
        }
        worker.join().unwrap();
    }
}

fn listener(home: &Path) -> UnixListener {
    let run = home.join("run");
    fs::create_dir(&run).unwrap();
    UnixListener::bind(run.join("anyoned.sock")).unwrap()
}

fn acknowledge_shutdown(socket: &mut UnixStream, pid: i32) {
    socket
        .write_all(
            &Message::Hello {
                request_id: 1,
                protocol: protocol::VERSION + 1,
                daemon_version: "old".into(),
                pid,
                alive_sessions: 0,
            }
            .encode()
            .unwrap(),
        )
        .unwrap();
    assert_eq!(receive(socket), Request::Shutdown { request_id: 2 });
    socket
        .write_all(&Message::Ok { request_id: 2 }.encode().unwrap())
        .unwrap();
}

#[test]
fn idle_exit_during_hello_launches_the_real_daemon() {
    let daemon = RealDaemon::new();
    let listener = listener(daemon.home());
    let path = daemon.home().join("run/anyoned.sock");
    let old = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        assert!(matches!(
            receive(&mut socket),
            Request::Hello { request_id: 1, .. }
        ));
        drop(listener);
        fs::remove_file(&path).unwrap();
        drop(socket);
    });
    let rt = daemon.runtime(Box::new(|_, _| {}));
    rt.spawn(spec(daemon.home())).unwrap();
    assert!(daemon.pid() > 1);
    old.join().unwrap();
}

#[test]
fn replacement_waits_for_old_pid_even_after_its_socket_disappears() {
    let daemon = RealDaemon::new();
    let listener = listener(daemon.home());
    let run = daemon.home().join("run");
    let old = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        assert!(matches!(
            receive(&mut socket),
            Request::Hello { request_id: 1, .. }
        ));
        // This real PID remains alive until the old listener's cleanup is over.
        let mut process = Command::new("/bin/cat")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        acknowledge_shutdown(&mut socket, process.id() as i32);
        drop(socket);
        thread::sleep(Duration::from_millis(120));
        listener.set_nonblocking(true).unwrap();
        let reconnected = listener.accept().is_ok();
        drop(listener);
        fs::remove_file(run.join("anyoned.sock")).unwrap();
        thread::sleep(Duration::from_millis(120));
        let started_early = run.join("anyoned.start.log").exists();
        drop(process.stdin.take());
        assert!(process.wait().unwrap().success());
        assert!(
            !reconnected && !started_early,
            "reconnected={reconnected}, early={started_early}"
        );
    });
    let rt = daemon.runtime(Box::new(|_, _| {}));
    rt.spawn(spec(daemon.home())).unwrap();
    old.join().unwrap();
    assert!(daemon.pid() > 1);
}

#[test]
fn incompatible_live_sessions_report_once_and_reject_future_spawns() {
    let home = temp();
    let run = home.path().join("run");
    fs::create_dir(&run).unwrap();
    let listener = UnixListener::bind(run.join("anyoned.sock")).unwrap();
    let old = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        assert!(matches!(
            receive(&mut socket),
            Request::Hello { request_id: 1, .. }
        ));
        socket
            .write_all(
                &Message::Hello {
                    request_id: 1,
                    protocol: protocol::VERSION + 1,
                    daemon_version: "old".into(),
                    pid: 1,
                    alive_sessions: 2,
                }
                .encode()
                .unwrap(),
            )
            .unwrap();
        assert_eq!(socket.read(&mut [0]).unwrap(), 0, "must not send shutdown");
    });
    let (tx, rx) = mpsc::channel();
    let rt = crate::io::Runtime::start(
        Box::new(move |id, event| {
            if matches!(event, Event::DaemonIncompatible) {
                tx.send(id).unwrap();
            }
        }),
        None,
        Some(home.path().into()),
    )
    .unwrap();
    for _ in 0..2 {
        assert_eq!(
            rt.spawn(spec(home.path())).err(),
            Some(Error::DaemonIncompatible)
        );
    }
    assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), 0);
    assert_eq!(rx.try_recv(), Err(mpsc::TryRecvError::Empty));
    assert!(!run.join("anyoned.start.log").exists());
    old.join().unwrap();
}

#[test]
fn idle_replacement_starts_the_requested_non_main_executable_directly() {
    let daemon = RealDaemon::new();
    let home = daemon.home();
    let Handshake::Ready(old, None, _) =
        connect(home, Some(daemon.executable()), true, || false).unwrap()
    else {
        panic!("expected the original daemon");
    };
    let old_pid = peer_pid(&old).unwrap();
    drop(old);

    let bundle = home.join("Tools.app/Contents");
    fs::create_dir_all(bundle.join("MacOS")).unwrap();
    fs::write(
        bundle.join("Info.plist"),
        r#"<?xml version="1.0"?><plist version="1.0"><dict>
        <key>CFBundleExecutable</key><string>Tools</string>
        </dict></plist>"#,
    )
    .unwrap();
    let binary = bundle.join("MacOS/anyoned");
    fs::copy(daemon.executable(), &binary).unwrap();
    let Handshake::Ready(new, None, _) = connect(home, Some(&binary), true, || false).unwrap()
    else {
        panic!("expected the requested executable's identity after replacement");
    };
    assert_ne!(peer_pid(&new).unwrap(), old_pid);
    assert!(observe::start_time(old_pid).unwrap().is_none());
}

#[test]
fn direct_launch_that_loses_the_lock_waits_for_the_winners_socket() {
    let daemon = RealDaemon::new();
    let home = daemon.home();
    let run = home.join("run");
    fs::create_dir(&run).unwrap();
    // Hold the winner's lock without publishing a socket. The launch must
    // fail at the connection deadline, with exactly one attempt to start.
    let lock = fs::File::create(run.join("anyoned.lock")).unwrap();
    lock.lock().unwrap();
    let start = Instant::now();
    let error = connect(home, Some(daemon.executable()), true, || false).unwrap_err();
    let log = fs::read_to_string(run.join("anyoned.start.log")).unwrap();
    assert_eq!(
        log.matches("anyoned lock is already held").count(),
        1,
        "{log}"
    );
    assert_eq!(
        error.kind(),
        io::ErrorKind::TimedOut,
        "{error}; elapsed={:?}; {log}",
        start.elapsed()
    );
}

#[test]
fn startup_process_that_exits_is_launched_only_once() {
    let home = temp();
    let binary = home.path().join("fail");
    fs::write(&binary, "#!/bin/sh\necho deliberate-failure >&2\nexit 19\n").unwrap();
    fs::set_permissions(&binary, fs::Permissions::from_mode(0o700)).unwrap();
    let error = connect(home.path(), Some(&binary), true, || false).unwrap_err();
    assert!(error.to_string().contains("exited during startup"));
    assert_eq!(
        fs::read_to_string(home.path().join("run/anyoned.start.log")).unwrap(),
        "deliberate-failure\n"
    );
}

#[test]
#[ignore = "release cold launch latency, including concurrent launches under CPU load"]
fn bench_daemon_cold_start() {
    use crate::io::test_support::{Binary, eventually, recv, send};
    use std::sync::{
        Barrier,
        atomic::{AtomicBool, Ordering::Relaxed},
    };

    let binary = Binary::new();
    let sample = |home: &Path| {
        let start = Instant::now();
        let result = connect(home, Some(&binary.path), true, || false);
        let duration = start.elapsed();
        let (connection, error) = match result {
            Ok(Handshake::Ready(socket, None, _)) => (Some(socket), None),
            Ok(state) => panic!("expected a fresh daemon, got {state:?}"),
            Err(error) => {
                let connection = match connect_existing(home, || false) {
                    Ok(Handshake::Ready(socket, _, _)) => Some(socket),
                    _ => None,
                };
                (connection, Some(error))
            }
        };
        // Shut down only the daemon in this launch's private home.
        if let Some(mut socket) = connection {
            socket.set_nonblocking(false).unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            send(&mut socket, Request::Shutdown { request_id: 3 }).unwrap();
            assert!(matches!(
                recv(&mut socket).unwrap(),
                Message::Ok { request_id: 3 }
            ));
            eventually(|| !home.join("run/anyoned.sock").exists());
        }
        (duration, error)
    };
    let workers = thread::available_parallelism().unwrap().get();
    for (parallel, waves, load) in [(1, 20, 0), (8, 5, workers)] {
        let done = AtomicBool::new(false);
        let mut samples = thread::scope(|scope| {
            let busy = (0..load)
                .map(|_| {
                    scope.spawn(|| {
                        while !done.load(Relaxed) {
                            std::hint::spin_loop();
                        }
                    })
                })
                .collect::<Vec<_>>();
            let samples = (0..waves)
                .flat_map(|_| {
                    let gate = Barrier::new(parallel);
                    thread::scope(|scope| {
                        let jobs = (0..parallel)
                            .map(|_| {
                                scope.spawn(|| {
                                    gate.wait();
                                    let home = temp();
                                    sample(home.path())
                                })
                            })
                            .collect::<Vec<_>>();
                        jobs.into_iter().map(|job| job.join()).collect::<Vec<_>>()
                    })
                })
                .collect::<Vec<_>>();
            done.store(true, Relaxed);
            for job in busy {
                job.join().unwrap();
            }
            samples
        })
        .into_iter()
        .map(|sample| sample.unwrap())
        .collect::<Vec<_>>();
        samples.sort_unstable_by_key(|&(elapsed, _)| elapsed);
        let ms = |p: usize| {
            samples[(samples.len() * p).div_ceil(100) - 1]
                .0
                .as_secs_f64()
                * 1000.0
        };
        let errors = samples
            .iter()
            .filter_map(|(_, error)| error.as_ref())
            .collect::<Vec<_>>();
        println!(
            "cold start: {} attempts, {parallel}/wave, {load} busy threads; P50={:.1}ms P95={:.1}ms max={:.1}ms; errors={errors:?}",
            samples.len(),
            ms(50),
            ms(95),
            ms(100)
        );
    }
}

#[test]
fn stop_cancels_both_a_partial_hello_and_waiting_for_an_old_pid() {
    for replace in [false, true] {
        let home = temp();
        let listener = listener(home.path());
        let rt = crate::io::Runtime::start(
            Box::new(|_, _| {}),
            Some("/usr/bin/true".into()),
            Some(home.path().into()),
        )
        .unwrap();
        thread::scope(|scope| {
            let pending = scope.spawn(|| rt.spawn(spec(home.path())));
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            assert!(matches!(
                receive(&mut socket),
                Request::Hello { request_id: 1, .. }
            ));
            if replace {
                acknowledge_shutdown(&mut socket, std::process::id() as i32);
                // The client has finished reading the shutdown reply. The
                // advertised PID (this test process) will not exit.
                assert_eq!(socket.read(&mut [0]).unwrap(), 0);
            } else {
                socket.write_all(&[0x15, 0]).unwrap();
            }
            let start = Instant::now();
            rt.shutdown().unwrap();
            assert_eq!(pending.join().unwrap().err(), Some(Error::Stopped));
            assert!(start.elapsed() < Duration::from_secs(1));
        });
        assert!(!home.path().join("run/anyoned.start.log").exists());
    }
}

#[test]
fn launch_log_rejects_a_symlink_home_with_a_trailing_slash() {
    let home = temp();
    let target = home.path().join("target");
    fs::create_dir(&target).unwrap();
    fs::set_permissions(&target, fs::Permissions::from_mode(0o755)).unwrap();
    let alias = home.path().join("alias");
    symlink(&target, &alias).unwrap();
    let with_slash = format!("{}/", alias.display());
    assert!(
        connect(
            Path::new(&with_slash),
            Some(Path::new("/usr/bin/true")),
            true,
            || false,
        )
        .is_err()
    );
    assert_eq!(
        fs::metadata(&target).unwrap().permissions().mode() & 0o777,
        0o755
    );
    assert!(!target.join("run").exists());
}

#[test]
fn launch_errors_are_appended_to_a_private_start_log() {
    let home = temp();
    let missing = home.path().join("missing-anyoned");
    let rt =
        crate::io::Runtime::start(Box::new(|_, _| {}), Some(missing), Some(home.path().into()))
            .unwrap();
    for _ in 0..2 {
        assert_eq!(rt.spawn(spec(home.path())).err(), Some(Error::System));
    }
    let path = home.path().join("run/anyoned.start.log");
    assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    let log = fs::read_to_string(path).unwrap();
    let diagnostics: Vec<_> = log.lines().collect();
    assert_eq!(diagnostics.len(), 2);
    assert!(
        diagnostics
            .iter()
            .all(|line| line.contains("posix_spawn") && line.contains("os error 2"))
    );
}

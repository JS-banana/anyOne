use super::*;
use crate::io::{
    Error, Event, Spawn,
    test_support::{RealDaemon, temp},
};
use anyoned::protocol::Size;
use std::{
    fs,
    os::unix::{fs::PermissionsExt, net::UnixListener},
    path::Path,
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
    for (version, alive, busy) in [
        (protocol::VERSION, 1, false),
        (protocol::VERSION + 1, 0, false),
        (protocol::VERSION + 1, 0, true),
        (protocol::VERSION + 1, 1, false),
    ] {
        let (client, mut peer) = UnixStream::pair().unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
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
            assert_eq!(client_version, env!("CARGO_PKG_VERSION"));
            let reply = Message::Hello {
                request_id,
                protocol: version,
                daemon_version: "different build".into(),
                pid: 1,
                alive_sessions: alive,
            }
            .encode()
            .unwrap();
            // Exercise split headers and payloads as well as complete frames.
            for chunk in reply.chunks(3) {
                peer.write_all(chunk).unwrap();
            }
            if version != protocol::VERSION && alive == 0 {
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
        let result = handshake(client, Instant::now() + Duration::from_secs(2)).unwrap();
        match (version == protocol::VERSION, alive, busy, result) {
            (true, _, _, Handshake::Ready(socket)) => assert_eq!(
                (&socket).read(&mut [0]).unwrap_err().kind(),
                io::ErrorKind::WouldBlock
            ),
            (false, 0, false, Handshake::Replace) => (),
            (false, _, _, Handshake::Incompatible) => (),
            other => panic!("unexpected handshake result: {other:?}"),
        }
        worker.join().unwrap();
    }
}

#[test]
fn idle_exit_during_hello_and_protocol_replacement_launch_the_real_daemon() {
    for idle_race in [true, false] {
        let daemon = RealDaemon::new();
        let run = daemon.home().join("run");
        fs::create_dir(&run).unwrap();
        let path = run.join("anyoned.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let old = thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            assert!(matches!(
                receive(&mut socket),
                Request::Hello { request_id: 1, .. }
            ));
            if !idle_race {
                socket
                    .write_all(
                        &Message::Hello {
                            request_id: 1,
                            protocol: protocol::VERSION + 1,
                            daemon_version: "old".into(),
                            pid: 1,
                            alive_sessions: 0,
                        }
                        .encode()
                        .unwrap(),
                    )
                    .unwrap();
                assert_eq!(receive(&mut socket), Request::Shutdown { request_id: 2 });
                socket
                    .write_all(&Message::Ok { request_id: 2 }.encode().unwrap())
                    .unwrap();
            }
            drop(listener);
            fs::remove_file(&path).unwrap();
            drop(socket);
        });
        let rt = daemon.runtime(Box::new(|_, _| {}));
        rt.spawn(spec(daemon.home())).unwrap();
        assert!(daemon.pid() > 1);
        old.join().unwrap();
    }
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

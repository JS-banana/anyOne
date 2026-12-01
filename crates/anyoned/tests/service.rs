#[path = "service/bench.rs"]
mod bench;
#[path = "service/lifecycle.rs"]
mod lifecycle;
#[path = "service/support.rs"]
mod support;

use anyoned::{protocol::*, ring::CAPACITY};
use std::fs;
use std::io::{Read, Write};
use std::net::Shutdown;
use std::time::{Duration, Instant};
use support::*;

#[test]
fn malformed_connections_are_isolated() {
    let daemon = Daemon::new();
    let mut healthy = daemon.client();
    let id = uuid(0);
    let mut oversize_input = Request::Input {
        request_id: 2,
        uuid: id,
        bytes: vec![0; MAX_DATA],
    }
    .encode()
    .unwrap();
    oversize_input.push(0);
    oversize_input[..4].copy_from_slice(&((MAX_DATA + 46) as u32).to_le_bytes());
    oversize_input[45..49].copy_from_slice(&((MAX_DATA + 1) as u32).to_le_bytes());
    for (handshake, half_close, wire) in [
        (true, false, ((MAX_FRAME + 1) as u32).to_le_bytes().to_vec()),
        (true, false, b"\x01\0\0\0\xff".to_vec()),
        (true, false, b"\x03\0\0\0\x09\x01\x02".to_vec()),
        (true, true, b"\x05\0\0\0\x09\x01".to_vec()),
        (true, false, oversize_input),
        (
            false,
            false,
            Request::List { request_id: 2 }.encode().unwrap(),
        ),
        (
            false,
            false,
            Request::Shutdown { request_id: 2 }.encode().unwrap(),
        ),
    ] {
        let mut bad = daemon.connect();
        if handshake {
            bad.hello(VERSION, "test");
        }
        bad.0.write_all(&wire).unwrap();
        if half_close {
            bad.0.shutdown(Shutdown::Write).unwrap();
        }
        match bad.0.read(&mut [0]) {
            Ok(0) => (),
            Err(error) if error.kind() == std::io::ErrorKind::ConnectionReset => (),
            other => panic!("expected malformed client disconnect, got {other:?}"),
        }
        assert!(healthy.list().is_empty());
    }
}

#[test]
fn handshake_compares_protocol_only_and_allows_upgrade_shutdown() {
    let daemon = Daemon::new();
    let mut owner = daemon.connect();
    let mut hello = Request::Hello {
        request_id: 1,
        protocol: VERSION,
        client_version: "totally different".into(),
    }
    .encode()
    .unwrap();
    hello[0] += 2;
    hello.extend_from_slice(&[0xfe, 0xab]);
    // Force a partial length prefix on the live socket.
    owner.0.write_all(&hello[..2]).unwrap();
    std::thread::sleep(Duration::from_millis(15));
    owner.0.write_all(&hello[2..]).unwrap();
    assert!(matches!(
        owner.recv(),
        Message::Hello {
            request_id: 1,
            protocol: VERSION,
            alive_sessions: 0,
            ..
        }
    ));
    let uuid = uuid(1);
    owner.spawn(daemon.home(), uuid, "printf ready; IFS= read -r line");
    assert_eq!(owner.output(uuid, 0, 5), b"ready");
    let mut upgrade = daemon.connect();
    assert_eq!(upgrade.hello(VERSION + 1, "0.1.0"), 1);
    upgrade.error(Request::List { request_id: 7 }, ErrorCode::ProtocolMismatch);
    upgrade.error(Request::Shutdown { request_id: 8 }, ErrorCode::Busy);
    owner.ok(Request::Close {
        request_id: 9,
        uuid,
    });
    assert_eq!(
        owner.recv(),
        Message::Exit {
            uuid,
            exit: Exit::Signal(libc::SIGHUP)
        }
    );
    assert_eq!(owner.recv(), Message::Detached { uuid });
    assert!(owner.list().is_empty());
    upgrade.ok(Request::Shutdown { request_id: 10 });
    daemon.finish().unwrap();
}

#[test]
fn input_flushing_resize_exclusive_attachment_and_exit_order() {
    let daemon = Daemon::new();
    let mut first = daemon.client();
    let uuid = uuid(2);
    // sh's read builtin can lose the last input byte when interrupted by a
    // WINCH trap (M2-a1 rework 3). Signal first, then read with head.
    let pid = first.spawn(
        daemon.home(),
        uuid,
        r#"
        /bin/stty -echo -opost
        resized=0
        trap '/bin/stty size; resized=1' WINCH
        printf ready
        while [ "$resized" = 0 ]; do /bin/sleep .01; done
        trap - WINCH
        line=$(/usr/bin/head -n 1) || exit 8
        printf 'seen:%s' "$line"
        exit 7
    "#,
    );
    assert_eq!(first.output(uuid, 0, 5), b"ready");
    first.error(
        Request::Spawn {
            request_id: 3,
            uuid,
            argv: vec![],
            cwd: String::new(),
            env: vec![],
            size: SIZE,
        },
        ErrorCode::AlreadyExists,
    );
    let mut second = daemon.client();
    second.send(Request::Attach {
        request_id: 4,
        uuid,
        from: 5,
    });
    assert_eq!(
        second.recv(),
        Message::Attached {
            request_id: 4,
            uuid,
            pid,
            size: SIZE,
            start: 5,
            end: 5,
            truncated: false,
            restore: vec![],
            exit: None
        }
    );
    assert_eq!(first.recv(), Message::Detached { uuid });
    first.error(
        Request::Input {
            request_id: 5,
            uuid,
            bytes: b"not attached\n".to_vec(),
        },
        ErrorCode::Busy,
    );
    let size = Size {
        cols: 100,
        rows: 41,
        cell_w: 9,
        cell_h: 17,
    };
    second.ok(Request::Resize {
        request_id: 6,
        uuid,
        size,
    });
    assert_eq!(second.output(uuid, 5, 7), b"41 100\n");
    second.send(Request::Input {
        request_id: 7,
        uuid,
        bytes: b"round".to_vec(),
    });
    assert_eq!(second.recv(), Message::InputFlushed { uuid, bytes: 5 });
    second.send(Request::Input {
        request_id: 8,
        uuid,
        bytes: b"trip\n".to_vec(),
    });
    assert_eq!(second.recv(), Message::InputFlushed { uuid, bytes: 5 });
    assert_eq!(second.output(uuid, 12, 14), b"seen:roundtrip");
    assert_eq!(
        second.recv(),
        Message::Exit {
            uuid,
            exit: Exit::Code(7)
        }
    );
    assert_eq!(
        first.list(),
        [Session {
            uuid,
            pid,
            size,
            head: 0,
            tail: 26,
            exit: Some(Exit::Code(7)),
            group_alive: false
        }]
    );
    second.error(
        Request::Input {
            request_id: 9,
            uuid,
            bytes: vec![],
        },
        ErrorCode::NotRunning,
    );
    second.ok(Request::Close {
        request_id: 10,
        uuid,
    });
    assert!(first.list().is_empty());
}

#[test]
fn blocked_pty_rejects_whole_input_frames_without_blocking_other_clients() {
    let daemon = Daemon::new();
    let mut blocked = daemon.client();
    let id = uuid(3);
    blocked.spawn(
        daemon.home(),
        id,
        "/bin/stty raw -echo; printf ready; exec /bin/sleep 15",
    );
    assert_eq!(blocked.output(id, 0, 5), b"ready");
    let inputs = 10..170;
    for request_id in inputs.clone() {
        blocked.send(Request::Input {
            request_id,
            uuid: id,
            bytes: vec![b'x'; MAX_DATA],
        });
    }
    let mut other = daemon.client();
    let distinct = uuid(4);
    other.spawn(daemon.home(), distinct, "printf fast");
    assert_eq!(other.output(distinct, 0, 4), b"fast");
    let barrier = inputs.end;
    blocked.send(Request::List {
        request_id: barrier,
    });
    let mut rejected = Vec::new();
    let mut flushed = 0;
    loop {
        match blocked.recv() {
            Message::InputFlushed { uuid, bytes } => {
                assert!(uuid == id && bytes > 0);
                flushed += bytes as usize;
            }
            Message::Error {
                request_id,
                code: ErrorCode::QueueFull,
                ..
            } => {
                assert!(inputs.contains(&request_id));
                assert!(
                    rejected
                        .last()
                        .is_none_or(|previous| *previous < request_id)
                );
                rejected.push(request_id);
            }
            Message::Sessions { request_id, .. } if request_id == barrier => break,
            other => panic!("unexpected {other:?}"),
        }
    }
    const LIMIT: usize = 8 * 1024 * 1024;
    assert_eq!(rejected.last(), Some(&(inputs.end - 1)));
    let accepted = (inputs.len() - rejected.len()) * MAX_DATA;
    assert!(
        (LIMIT..=LIMIT + flushed).contains(&accepted),
        "accepted {accepted} bytes, flushed {flushed} bytes, rejected {} whole frames",
        rejected.len()
    );
}

#[test]
fn reconnect_in_ring_splices_replay_and_live_output() {
    let daemon = Daemon::new();
    let mut first = daemon.client();
    let id = uuid(5);
    let pid = first.spawn(
        daemon.home(),
        id,
        r#"
        /bin/stty -echo
        printf before
        while [ ! -f go ]; do /bin/sleep .01; done
        printf middle
        IFS= read -r line
        printf '%s' "$line"
    "#,
    );
    assert_eq!(first.output(id, 0, 6), b"before");
    first.ok(Request::Restore {
        request_id: 3,
        uuid: id,
        at: 5,
        bytes: b"restore".to_vec(),
    });
    drop(first);
    fs::write(daemon.home().join("go"), []).unwrap();
    let mut next = daemon.client();
    eventually(|| next.list()[0].tail == 12);
    next.error(
        Request::Attach {
            request_id: 4,
            uuid: id,
            from: 13,
        },
        ErrorCode::InvalidArgument,
    );
    next.send(Request::Attach {
        request_id: 5,
        uuid: id,
        from: 3,
    });
    assert_eq!(
        next.recv(),
        Message::Attached {
            request_id: 5,
            uuid: id,
            pid,
            size: SIZE,
            start: 3,
            end: 12,
            truncated: false,
            restore: vec![],
            exit: None
        }
    );
    next.send(Request::Input {
        request_id: 6,
        uuid: id,
        bytes: b"live\n".to_vec(),
    });
    let mut joined = Vec::new();
    loop {
        match next.recv() {
            Message::Output {
                uuid,
                offset,
                bytes,
            } => {
                assert_eq!(uuid, id);
                assert_eq!(offset, 3 + joined.len() as u64);
                joined.extend(bytes);
            }
            Message::InputFlushed { uuid, bytes: 5 } => assert_eq!(uuid, id),
            Message::Exit {
                uuid,
                exit: Exit::Code(0),
            } => {
                assert_eq!(uuid, id);
                break;
            }
            other => panic!("unexpected {other:?}"),
        }
    }
    assert_eq!(joined, b"oremiddlelive");
}

const FLOOD_BYTES: usize = 12 * 1024 * 1024;
const FLOOD: &str = r#"
    /bin/stty -echo -opost
    printf boot
    while [ ! -f go ]; do /bin/sleep .01; done
    /bin/dd if=/dev/zero bs=65536 count=192 2>/dev/null || exit 2
    printf tail
    : >done
    exit 7
"#;

#[test]
fn fills_ring_without_any_client_and_replays_truncated_history() {
    let daemon = Daemon::new();
    let uuid = uuid(6);
    let mut owner = daemon.client();
    let pid = owner.spawn(daemon.home(), uuid, FLOOD);
    assert_eq!(owner.output(uuid, 0, 4), b"boot");
    owner.error(
        Request::Restore {
            request_id: 3,
            uuid,
            at: 4,
            bytes: vec![0; MAX_RESTORE + 1],
        },
        ErrorCode::TooLarge,
    );
    owner.error(
        Request::Restore {
            request_id: 4,
            uuid,
            at: 5,
            bytes: vec![],
        },
        ErrorCode::InvalidArgument,
    );
    owner.ok(Request::Restore {
        request_id: 5,
        uuid,
        at: 4,
        bytes: b"newest".to_vec(),
    });
    owner.ok(Request::Restore {
        request_id: 6,
        uuid,
        at: 3,
        bytes: b"expired".to_vec(),
    });
    owner.ok(Request::Detach {
        request_id: 7,
        uuid,
    });
    drop(owner);
    fs::write(daemon.home().join("go"), []).unwrap();
    eventually(|| daemon.home().join("done").is_file());
    let mut next = daemon.client();
    eventually(|| next.list()[0].exit == Some(Exit::Code(7)));
    let end = (FLOOD_BYTES + 8) as u64;
    let start = end - CAPACITY as u64;
    next.send(Request::Attach {
        request_id: 8,
        uuid,
        from: 0,
    });
    assert_eq!(
        next.recv(),
        Message::Attached {
            request_id: 8,
            uuid,
            pid,
            size: SIZE,
            start,
            end,
            truncated: true,
            restore: b"newest".to_vec(),
            exit: Some(Exit::Code(7))
        }
    );
    let replay = next.output(uuid, start, CAPACITY);
    assert_eq!(&replay[CAPACITY - 4..], b"tail");
    assert!(replay[..CAPACITY - 4].iter().all(|&byte| byte == 0));
    assert_eq!(
        next.recv(),
        Message::Exit {
            uuid,
            exit: Exit::Code(7)
        }
    );
}

#[test]
fn slow_client_gets_lagged_at_first_missing_offset() {
    let daemon = Daemon::new();
    let id = uuid(7);
    let mut slow = daemon.client();
    slow.spawn(daemon.home(), id, FLOOD);
    assert_eq!(slow.output(id, 0, 4), b"boot");
    fs::write(daemon.home().join("go"), []).unwrap();
    let mut fast = daemon.client();
    let distinct = uuid(8);
    fast.spawn(daemon.home(), distinct, "printf fast");
    assert_eq!(fast.output(distinct, 0, 4), b"fast");
    assert_eq!(
        fast.recv(),
        Message::Exit {
            uuid: distinct,
            exit: Exit::Code(0)
        }
    );
    eventually(|| daemon.home().join("done").is_file());
    eventually(|| fast.list().iter().any(|s| s.uuid == id && s.exit.is_some()));
    let mut next = 4;
    loop {
        match slow.recv() {
            Message::Output {
                uuid,
                offset,
                bytes,
            } => {
                assert_eq!((uuid, offset), (id, next));
                next += bytes.len() as u64;
            }
            Message::Lagged { uuid, at } => {
                assert_eq!((uuid, at), (id, next));
                break;
            }
            other => panic!("unexpected {other:?}"),
        }
    }
    slow.send(Request::Attach {
        request_id: 7,
        uuid: id,
        from: next,
    });
    assert!(matches!(
        slow.recv(),
        Message::Attached {
            request_id: 7,
            truncated: true,
            ..
        }
    ));
}

fn hup_writer(blocks: usize) -> String {
    // Don't launch the writer from inside a trap that interrupted a shell wait.
    format!(
        r#"
        /bin/stty -echo -opost
        hup=0
        trap 'hup=1' HUP
        printf ready
        while [ "$hup" = 0 ]; do /bin/sleep .05; done 2>/dev/null
        /bin/dd if=/dev/zero bs=65536 count={blocks} 2>/dev/null
        printf tail
        : >final-written
        exit 7
    "#
    )
}

#[test]
fn close_delivers_final_output_then_exit_then_detached() {
    let daemon = Daemon::for_close_delivery();
    let mut client = daemon.client();
    let uuid = uuid(28);
    client.spawn(daemon.home(), uuid, &hup_writer(3));
    assert_eq!(client.output(uuid, 0, 5), b"ready");
    client.ok(Request::Close {
        request_id: 3,
        uuid,
    });
    let final_bytes = client.output(uuid, 5, 3 * MAX_DATA + 4);
    assert!(final_bytes[..3 * MAX_DATA].iter().all(|b| *b == 0));
    assert_eq!(&final_bytes[3 * MAX_DATA..], b"tail");
    assert_eq!(
        client.recv(),
        Message::Exit {
            uuid,
            exit: Exit::Code(7)
        }
    );
    assert_eq!(client.recv(), Message::Detached { uuid });
    assert!(client.list().is_empty());
}

#[test]
fn close_lags_an_attachment_overwritten_by_final_output() {
    let daemon = Daemon::for_close_delivery();
    let mut slow = daemon.client();
    let uuid = uuid(29);
    slow.spawn(daemon.home(), uuid, &hup_writer(128));
    assert_eq!(slow.output(uuid, 0, 5), b"ready");
    slow.ok(Request::Close {
        request_id: 3,
        uuid,
    });
    eventually(|| daemon.home().join("final-written").exists());
    let mut observer = daemon.client();
    eventually(|| observer.list().is_empty());
    let mut next = 5;
    loop {
        match slow.recv() {
            Message::Output {
                uuid: actual,
                offset,
                bytes,
            } => {
                assert_eq!((actual, offset), (uuid, next));
                next += bytes.len() as u64;
            }
            Message::Lagged { uuid: actual, at } => {
                assert_eq!((actual, at), (uuid, next));
                break;
            }
            other => panic!("expected lagged, got {other:?}"),
        }
    }
}

#[test]
fn close_retires_a_blocked_attachment_after_bounded_linger() {
    let daemon = Daemon::for_close_delivery();
    let mut slow = daemon.client();
    let uuid = uuid(30);
    let bytes = 48 * MAX_DATA + 4; // Fits the ring, but not the unread socket.
    slow.spawn(daemon.home(), uuid, &hup_writer(48));
    assert_eq!(slow.output(uuid, 0, 5), b"ready");
    slow.ok(Request::Close {
        request_id: 3,
        uuid,
    });
    let mut observer = daemon.client();
    eventually(|| daemon.home().join("final-written").exists());
    let written = Instant::now();
    eventually(|| observer.list().is_empty());
    assert!(written.elapsed() < Duration::from_secs(3)); // 1 s linger plus scheduling margin.
    let mut received = 0;
    loop {
        match slow.recv() {
            Message::Output { bytes, .. } => received += bytes.len(),
            Message::Detached { uuid: actual } => {
                assert_eq!(actual, uuid);
                break;
            }
            other => panic!("expected detached after timeout, got {other:?}"),
        }
    }
    assert!(received < bytes);
}

#[test]
fn close_escalates_after_nohup_leader_exit() {
    let daemon = Daemon::new();
    let id = uuid(9);
    let mut client = daemon.client();
    let pgid = client.spawn(
        daemon.home(),
        id,
        r#"
        exec 3<&0
        /usr/bin/nohup /bin/sh -c 'trap "" TERM; : >armed; exec /bin/sleep 20' <&3 >/dev/null 2>&1 &
        while [ ! -f armed ]; do /bin/sleep .01; done
        printf done
        exit 4
    "#,
    );
    let start = Instant::now();
    assert_eq!(client.output(id, 0, 4), b"done");
    assert_eq!(
        client.recv(),
        Message::Exit {
            uuid: id,
            exit: Exit::Code(4)
        }
    );
    assert!(start.elapsed() < Duration::from_secs(5));
    assert!(client.list()[0].group_alive);
    client.error(Request::Shutdown { request_id: 29 }, ErrorCode::Busy);
    let started = Instant::now();
    client.ok(Request::Close {
        request_id: 30,
        uuid: id,
    });
    eventually(|| client.list().is_empty());
    assert!(started.elapsed() >= Duration::from_secs(4));
    assert_gone(pgid);
}

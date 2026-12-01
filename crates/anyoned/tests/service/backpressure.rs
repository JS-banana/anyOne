use super::*;

fn snapshot(observer: &mut Client, id: Uuid) -> Session {
    observer.list().into_iter().find(|s| s.uuid == id).unwrap()
}

fn wait_paused(daemon: &Daemon, observer: &mut Client, id: Uuid) -> u64 {
    // The owner is deliberately not reading. Give the writer time to fill
    // the socket and the read window. Poll via a separate connection so the
    // observation itself never gives the writer more room.
    let mut last = (0, Instant::now());
    let done = daemon.home().join("done");
    eventually(|| {
        let s = snapshot(observer, id);
        assert_eq!(s.head, 0, "unread bytes overwritten: {s:?}");
        assert!(
            !done.exists(),
            "the unattended socket did not block the writer"
        );
        if s.tail != last.0 {
            last = (s.tail, Instant::now());
        }
        s.tail >= (CAPACITY / 2).min(512 * 1024) as u64
            && last.1.elapsed() >= Duration::from_millis(100)
    });
    last.0
}

fn start_flood(daemon: &Daemon, script: &str, id: Uuid) -> (Client, i32) {
    let mut slow = daemon.client();
    let pid = slow.spawn(daemon.home(), id, script);
    assert_eq!(slow.output(id, 0, 4), b"boot");
    fs::write(daemon.home().join("go"), []).unwrap();
    (slow, pid)
}

#[test]
fn unread_socket_blocks_the_writer_then_delivers_every_byte_and_exit() {
    let daemon = Daemon::new();
    let id = uuid(7);
    let (mut slow, _) = start_flood(&daemon, FLOOD, id);
    let mut fast = daemon.client();
    wait_paused(&daemon, &mut fast, id);

    // Pausing one PTY must not stall another session.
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
    assert!(!daemon.home().join("done").exists());

    let bytes = slow.output(id, 4, FLOOD_BYTES + 4);
    assert!(bytes[..FLOOD_BYTES].iter().all(|&b| b == 0));
    assert_eq!(&bytes[FLOOD_BYTES..], b"tail");
    assert_eq!(
        slow.recv(),
        Message::Exit {
            uuid: id,
            exit: Exit::Code(7)
        }
    );
    assert!(daemon.home().join("done").is_file());
}

#[test]
fn detach_or_disconnect_unblocks_a_paused_writer() {
    for detach in [true, false] {
        let daemon = Daemon::new();
        let id = uuid(7);
        let (mut slow, _) = start_flood(&daemon, FLOOD, id);
        let mut observer = daemon.client();
        wait_paused(&daemon, &mut observer, id);
        let mut detached = if detach {
            // Send without consuming any pending output from this socket.
            slow.send(Request::Detach {
                request_id: 3,
                uuid: id,
            });
            Some(slow)
        } else {
            drop(slow);
            None
        };
        eventually(|| daemon.home().join("done").is_file());
        eventually(|| snapshot(&mut observer, id).exit == Some(Exit::Code(7)));
        let s = snapshot(&mut observer, id);
        assert_eq!(s.tail, (FLOOD_BYTES + 8) as u64);
        assert_eq!(s.tail - s.head, CAPACITY as u64);
        if let Some(slow) = &mut detached {
            slow.until(|m| matches!(m, Message::Ok { request_id: 3 }));
        }
    }
}

#[test]
fn closing_a_paused_writer_drains_output_and_escalates_in_order() {
    let daemon = Daemon::new();
    let id = uuid(7);
    let script = r#"
        /bin/stty -echo -opost
        hup=0
        trap 'printf H >>order; hup=1' HUP
        trap 'printf T >>order' TERM
        printf boot
        while [ ! -f go ]; do /bin/sleep .01; done
        /bin/dd if=/dev/zero bs=65536 count=192 2>/dev/null
        if [ "$hup" = 1 ]; then
            /bin/dd if=/dev/zero bs=65536 count=24 2>/dev/null || exit 2
            : >close-output
        fi
        while :; do /bin/sleep 1 & wait; done 2>/dev/null
    "#;
    let (mut slow, pgid) = start_flood(&daemon, script, id);
    let mut observer = daemon.client();
    wait_paused(&daemon, &mut observer, id);
    slow.send(Request::Close {
        request_id: 3,
        uuid: id,
    });
    // Don't read the paused attachment, even to receive the close reply.
    eventually(|| daemon.home().join("close-output").is_file());
    eventually(|| observer.list().is_empty());
    assert_eq!(fs::read(daemon.home().join("order")).unwrap(), b"HT");
    assert_gone(pgid);
}

#[test]
fn full_ring_replay_protects_history_while_the_pty_keeps_writing() {
    let daemon = Daemon::new();
    let id = uuid(7);
    let script = r#"
        /bin/stty -echo -opost
        printf boot
        while [ ! -f go ]; do /bin/sleep .01; done
        /bin/dd if=/dev/zero bs=65536 count=192 2>/dev/null || exit 2
        printf seam
        while [ ! -f live ]; do /bin/sleep .01; done
        : >live-start
        /bin/dd if=/dev/zero bs=65536 count=192 2>/dev/null || exit 3
        printf tail
        exit 7
    "#;
    let mut client = daemon.client();
    let pid = client.spawn(daemon.home(), id, script);
    assert_eq!(client.output(id, 0, 4), b"boot");
    client.ok(Request::Detach {
        request_id: 3,
        uuid: id,
    });
    fs::write(daemon.home().join("go"), []).unwrap();
    let end = (FLOOD_BYTES + 8) as u64;
    let start = end - CAPACITY as u64;
    let mut observer = daemon.client();
    eventually(|| snapshot(&mut observer, id).tail == end);
    client.send(Request::Attach {
        request_id: 4,
        uuid: id,
        from: start,
    });
    assert_eq!(
        client.recv(),
        Message::Attached {
            request_id: 4,
            uuid: id,
            pid,
            size: SIZE,
            start,
            end,
            truncated: false,
            restore: Vec::new(),
            exit: None,
        }
    );
    fs::write(daemon.home().join("live"), []).unwrap();
    eventually(|| daemon.home().join("live-start").is_file());
    let wait = Instant::now() + Duration::from_millis(100);
    eventually(|| {
        let s = snapshot(&mut observer, id);
        assert_eq!((s.head, s.tail), (start, end));
        Instant::now() >= wait
    });
    let history = client.output(id, start, CAPACITY);
    assert!(history[..CAPACITY - 4].iter().all(|&b| b == 0));
    assert_eq!(&history[CAPACITY - 4..], b"seam");
    let live = client.output(id, end, FLOOD_BYTES + 4);
    assert!(live[..FLOOD_BYTES].iter().all(|&b| b == 0));
    assert_eq!(&live[FLOOD_BYTES..], b"tail");
    assert_eq!(
        client.recv(),
        Message::Exit {
            uuid: id,
            exit: Exit::Code(7)
        }
    );
}

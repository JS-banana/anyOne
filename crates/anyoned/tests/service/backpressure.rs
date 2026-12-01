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

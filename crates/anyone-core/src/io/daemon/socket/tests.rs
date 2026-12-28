use super::*;
use crate::test_support::request as recv_request;

fn pair(queue: &Queue) -> (Socket, UnixStream) {
    let (client, peer) = UnixStream::pair().unwrap();
    client.set_nonblocking(true).unwrap();
    peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    (Socket::new(client, queue).unwrap(), peer)
}

fn uuid(last: u8) -> Uuid {
    let mut bytes = *b"12345678-1234-4321-8123-123456789ab0";
    bytes[35] = last;
    Uuid::new(bytes).unwrap()
}

#[test]
fn receives_a_frame_split_across_reads() {
    let message = Message::Output {
        uuid: uuid(b'1'),
        offset: 8,
        bytes: b"output".to_vec(),
    };
    let frame = message.encode().unwrap();
    for split in [2, 7] {
        // split the length prefix and the payload, respectively
        let queue = Queue::new().unwrap();
        let (mut socket, mut peer) = pair(&queue);
        peer.write_all(&frame[..split]).unwrap();
        assert!(socket.read(true).unwrap().is_empty());
        assert!(!socket.has_buffered()); // no bytes to parse until the next read
        peer.write_all(&frame[split..]).unwrap();
        assert_eq!(
            socket.read(true).unwrap().as_slice(),
            std::slice::from_ref(&message)
        );
    }
}

#[test]
fn receives_multiple_frames_in_one_read() {
    let queue = Queue::new().unwrap();
    let (mut socket, mut peer) = pair(&queue);
    let messages = [
        Message::Ok { request_id: 2 },
        Message::InputFlushed {
            uuid: uuid(b'1'),
            bytes: 5,
        },
    ];
    let frame = messages
        .iter()
        .flat_map(|m| m.encode().unwrap())
        .collect::<Vec<_>>();
    peer.write_all(&frame).unwrap();
    assert_eq!(socket.read(true).unwrap(), messages);
}

#[test]
fn rejects_an_oversized_frame_from_its_prefix() {
    let prefix = ((protocol::MAX_FRAME + 1) as u32).to_le_bytes();
    for split in [0, 2] {
        let queue = Queue::new().unwrap();
        let (mut socket, mut peer) = pair(&queue);
        if split != 0 {
            peer.write_all(&prefix[..split]).unwrap();
            assert!(socket.read(true).unwrap().is_empty());
        }
        peer.write_all(&prefix[split..]).unwrap();
        assert_eq!(
            socket.read(true).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert!(socket.receive.frame.len() <= prefix.len());
        assert_eq!(socket.receive.frame_end, 0); // no body was accepted
    }
}

#[test]
fn shutdown_finishes_a_partially_written_input_before_explicit_close() {
    let queue = Queue::new().unwrap();
    let (mut socket, mut peer) = pair(&queue);
    let uuid = uuid(b'1');
    socket.input(uuid, b"in-flight".to_vec(), InputSource::Keyboard);
    assert!(socket.stage().unwrap());
    socket.input(uuid, b"unsent".to_vec(), InputSource::Keyboard);
    // Force a partial write without relying on platform socket buffer sizes.
    socket.stream.write_all(&socket.sending[..11]).unwrap();
    socket.sent = 11;
    socket.close(uuid, 0);
    socket.finish_closes(&queue);
    drop(socket);
    assert_eq!(
        recv_request(&mut peer),
        Request::Input {
            request_id: FIRST_INPUT_REQUEST,
            uuid,
            bytes: b"in-flight".to_vec()
        }
    );
    assert_eq!(
        recv_request(&mut peer),
        Request::Close {
            request_id: 0,
            uuid
        }
    );
    assert_eq!(peer.read(&mut [0; 1]).unwrap(), 0);
}

#[test]
fn spawn_expiry_drops_only_unsent_frames_and_requires_disconnect_after_a_prefix() {
    let queue = Queue::new().unwrap();
    let (mut socket, mut peer) = pair(&queue);
    let frame = |request_id| {
        Request::Spawn {
            request_id,
            uuid: uuid(b'1'),
            argv: vec!["/bin/sh".into()],
            cwd: "/tmp".into(),
            env: vec![],
            size: crate::test_support::SIZE,
        }
        .encode()
        .unwrap()
    };
    let deadline = Instant::now() + Duration::from_secs(5);
    socket.spawn(13, frame(13), deadline);
    assert!(socket.stage().unwrap());
    socket.spawn(14, frame(14), deadline);
    socket.spawn(12, frame(12), Instant::now());
    let keep = Request::List { request_id: 15 };
    socket.control(keep.encode().unwrap());
    assert!(socket.cancel_spawn(13));
    assert!(socket.cancel_spawn(14));
    socket.send_round(&queue, true).unwrap();
    assert_eq!(recv_request(&mut peer), keep);

    socket.spawn(16, frame(16), Instant::now());
    assert!(socket.stage().unwrap());
    socket.stream.write_all(&socket.sending[..3]).unwrap();
    socket.sent = 3;
    assert_eq!(socket.flush().unwrap_err().kind(), io::ErrorKind::TimedOut);
    assert!(!socket.cancel_spawn(16));
    socket.close(uuid(b'2'), 17);
    socket.finish_closes(&queue);
    drop(socket);
    let mut bytes = Vec::new();
    peer.read_to_end(&mut bytes).unwrap();
    assert_eq!(bytes, frame(16)[..3]);
}

#[test]
fn discarding_input_drops_a_staged_frame_without_a_written_prefix() {
    let queue = Queue::new().unwrap();
    let (mut socket, mut peer) = pair(&queue);
    let old = uuid(b'1');
    let survivor = uuid(b'2');
    socket.input(old, b"unsent".to_vec(), InputSource::Keyboard);
    assert!(socket.stage().unwrap());
    socket.input(survivor, b"keep".to_vec(), InputSource::Keyboard);
    socket.discard_input(old);
    socket.send_round(&queue, true).unwrap();
    assert_eq!(
        recv_request(&mut peer),
        Request::Input {
            request_id: FIRST_INPUT_REQUEST + 1,
            uuid: survivor,
            bytes: b"keep".to_vec()
        }
    );
}

#[test]
fn only_written_user_bytes_mark_input() {
    let queue = Queue::new().unwrap();
    let (mut socket, mut peer) = pair(&queue);
    let uuid = uuid(b'1');
    socket.input(uuid, b"reply".to_vec(), InputSource::Passive);
    socket.input(uuid, b"click".to_vec(), InputSource::Pointer);
    socket.input(uuid, b"key".to_vec(), InputSource::Keyboard);
    socket.send_round(&queue, true).unwrap();
    assert!(matches!(recv_request(&mut peer), Request::Input { bytes, .. } if bytes == b"reply"));
    assert!(matches!(recv_request(&mut peer), Request::Input { bytes, .. } if bytes == b"click"));
    assert!(matches!(recv_request(&mut peer), Request::Input { bytes, .. } if bytes == b"key"));
    assert_eq!(socket.acknowledge_input(uuid, 5), (5, false));
    assert_eq!(socket.acknowledge_input(uuid, 5), (5, false));
    assert_eq!(socket.acknowledge_input(uuid, 1), (1, true));
    socket.discard_input(uuid);
    assert_eq!(socket.acknowledge_input(uuid, 2), (0, false));
}

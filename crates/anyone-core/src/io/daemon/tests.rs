use super::*;
use std::time::Duration;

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

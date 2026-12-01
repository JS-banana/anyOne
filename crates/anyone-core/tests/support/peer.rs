use anyoned::protocol::{self, Message, Request, Session};
use std::{
    io::{Read, Write},
    os::unix::net::UnixStream,
    path::Path,
};

pub struct Peer(pub UnixStream);

impl Peer {
    pub fn connect(home: &Path) -> Self {
        let socket = UnixStream::connect(home.join("run/anyoned.sock")).unwrap();
        socket.set_read_timeout(Some(super::TIMEOUT)).unwrap();
        socket.set_write_timeout(Some(super::TIMEOUT)).unwrap();
        let mut peer = Self(socket);
        peer.send(Request::Hello {
            request_id: 1,
            protocol: protocol::VERSION,
            client_version: "core integration test".into(),
        });
        assert!(matches!(
            peer.recv(),
            Message::Hello {
                request_id: 1,
                protocol: protocol::VERSION,
                ..
            }
        ));
        peer
    }

    pub fn send(&mut self, request: Request) {
        self.0.write_all(&request.encode().unwrap()).unwrap();
    }

    pub fn recv(&mut self) -> Message {
        let mut prefix = [0; 4];
        self.0.read_exact(&mut prefix).unwrap();
        let mut frame = vec![0; 4 + protocol::frame_len(prefix).unwrap()];
        frame[..4].copy_from_slice(&prefix);
        self.0.read_exact(&mut frame[4..]).unwrap();
        Message::decode(&frame).unwrap()
    }

    pub fn list(&mut self) -> Vec<Session> {
        self.send(Request::List { request_id: 2 });
        match self.recv() {
            Message::Sessions {
                request_id: 2,
                sessions,
            } => sessions,
            other => panic!("expected sessions, got {other:?}"),
        }
    }
}

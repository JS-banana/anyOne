#[path = "../../../anyoned/tests/support/wire.rs"]
mod wire;
use anyoned::protocol::{self, Message, Request, Session};
use std::{os::unix::net::UnixStream, path::Path};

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
        wire::send(&mut self.0, request).unwrap();
    }

    pub fn recv(&mut self) -> Message {
        wire::recv(&mut self.0).unwrap()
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

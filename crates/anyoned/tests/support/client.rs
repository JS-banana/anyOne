use super::protocol::{self, Message, Request, Size, Uuid};
use std::{
    os::unix::net::UnixStream,
    time::{Duration, Instant},
};
use tempfile::TempDir;
#[path = "wire.rs"]
mod wire;

pub const SIZE: Size = Size {
    cols: 80,
    rows: 24,
    cell_w: 8,
    cell_h: 16,
};
pub const TIMEOUT: Duration = Duration::from_secs(10);

pub fn uuid(n: u32) -> Uuid {
    Uuid::new(
        format!("f00dbabe-0000-4000-8000-{n:012x}")
            .into_bytes()
            .try_into()
            .unwrap(),
    )
    .unwrap()
}

pub fn temp() -> TempDir {
    tempfile::Builder::new()
        .prefix("ad.")
        .tempdir_in("/tmp")
        .unwrap()
}

pub fn send(socket: &mut UnixStream, request: Request) {
    wire::send(socket, request).unwrap();
}

pub fn recv(socket: &mut UnixStream) -> Message {
    wire::recv(socket).unwrap()
}

pub fn until(socket: &mut UnixStream, mut predicate: impl FnMut(&Message) -> bool) -> Message {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        let message = recv(socket);
        if predicate(&message) {
            return message;
        }
        assert!(
            Instant::now() < deadline,
            "expected event did not arrive; last: {message:?}"
        );
    }
}

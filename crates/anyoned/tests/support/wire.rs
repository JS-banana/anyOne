//! Shared by anyoned and anyone-core tests, without either binary launcher.
use super::protocol::{self, Message, Request};
use std::{
    io::{self, Read, Write},
    os::unix::net::UnixStream,
};

pub fn send(socket: &mut UnixStream, request: Request) -> io::Result<()> {
    socket.write_all(&request.encode()?)
}

pub fn recv(socket: &mut UnixStream) -> io::Result<Message> {
    Message::decode(&read_frame(socket)?)
}

pub fn read_frame(socket: &mut UnixStream) -> io::Result<Vec<u8>> {
    let mut prefix = [0; 4];
    socket.read_exact(&mut prefix)?;
    read_payload(socket, prefix)
}

pub fn read_payload(socket: &mut UnixStream, prefix: [u8; 4]) -> io::Result<Vec<u8>> {
    let mut frame = vec![0; 4 + protocol::frame_len(prefix)?];
    frame[..4].copy_from_slice(&prefix);
    socket.read_exact(&mut frame[4..])?;
    Ok(frame)
}

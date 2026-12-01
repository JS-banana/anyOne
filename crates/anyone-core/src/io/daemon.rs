//! Client side of the anyoned v1 socket protocol.
mod launch;
mod socket;
pub(super) use socket::Socket;

use anyoned::protocol::{self, ErrorCode, Message, Request};
use std::{
    io::{self, Read, Write},
    os::{fd::AsRawFd, unix::net::UnixStream},
    path::Path,
    time::{Duration, Instant},
};

#[derive(Debug)]
pub(super) enum Handshake {
    Ready(UnixStream),
    Replace,
    Incompatible,
}

pub(super) fn connect(home: &Path, executable: Option<&Path>) -> io::Result<Handshake> {
    let path = home.join("run/anyoned.sock");
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut child: Option<launch::Child> = None;
    let mut replaced = false;
    loop {
        remaining(deadline)?;
        match UnixStream::connect(&path).and_then(|socket| handshake(socket, deadline)) {
            Ok(Handshake::Replace) if !replaced => {
                // Shutdown was acknowledged. Let the old endpoint disappear;
                // the lock still serializes startups if it hasn't deregistered yet.
                replaced = true;
            }
            Ok(Handshake::Replace) => return Err(invalid_handshake()),
            Ok(state) => return Ok(state),
            Err(error) if retry_start(&error) => {
                let Some(binary) = executable else {
                    return Err(error);
                };
                if !child.as_mut().is_some_and(launch::Child::running) {
                    child = Some(launch::launch(binary, home)?);
                }
            }
            Err(error) => return Err(error),
        }
        std::thread::sleep(remaining(deadline)?.min(Duration::from_millis(20)));
    }
}

fn retry_start(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound
            | io::ErrorKind::ConnectionRefused
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::UnexpectedEof
            | io::ErrorKind::BrokenPipe
    )
}

/// The hello and shutdown layouts are frozen even when the versions differ.
/// No session requests go on the socket until this completes.
pub(super) fn handshake(mut stream: UnixStream, deadline: Instant) -> io::Result<Handshake> {
    prepare(&stream)?;
    let reply = round_trip(
        &mut stream,
        Request::Hello {
            request_id: 1,
            protocol: protocol::VERSION,
            client_version: env!("CARGO_PKG_VERSION").into(),
        },
        deadline,
    )?;
    match reply {
        Message::Hello {
            request_id: 1,
            protocol: protocol::VERSION,
            ..
        } => {
            stream.set_read_timeout(None)?;
            stream.set_write_timeout(None)?;
            stream.set_nonblocking(true)?;
            Ok(Handshake::Ready(stream))
        }
        Message::Hello {
            request_id: 1,
            alive_sessions: 0,
            ..
        } => match round_trip(&mut stream, Request::Shutdown { request_id: 2 }, deadline)? {
            Message::Ok { request_id: 2 } => Ok(Handshake::Replace),
            // A compatible old client may have started a session since hello.
            Message::Error {
                request_id: 2,
                code: ErrorCode::Busy,
                ..
            } => Ok(Handshake::Incompatible),
            _ => Err(invalid_handshake()),
        },
        Message::Hello { request_id: 1, .. } => Ok(Handshake::Incompatible),
        _ => Err(invalid_handshake()),
    }
}

fn invalid_handshake() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "unexpected anyoned handshake reply",
    )
}

fn prepare(stream: &UnixStream) -> io::Result<()> {
    let (mut uid, mut gid) = (0, 0);
    let fd = stream.as_raw_fd();
    let enabled: libc::c_int = 1;
    // SAFETY: stream owns this connected fd; outputs are writable, and the
    // socket option reads exactly one initialized c_int.
    unsafe {
        if libc::getpeereid(fd, &mut uid, &mut gid) < 0 {
            return Err(io::Error::last_os_error());
        }
        if uid != libc::geteuid() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        if libc::setsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_NOSIGPIPE,
            std::ptr::from_ref(&enabled).cast(),
            size_of_val(&enabled) as libc::socklen_t,
        ) < 0
        {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

fn remaining(deadline: Instant) -> io::Result<Duration> {
    let time = deadline.saturating_duration_since(Instant::now());
    if time.is_zero() {
        Err(io::ErrorKind::TimedOut.into())
    } else {
        Ok(time)
    }
}

fn round_trip(stream: &mut UnixStream, request: Request, deadline: Instant) -> io::Result<Message> {
    let frame = request.encode()?;
    // Hello and shutdown are small. Still preserve the deadline across partial writes.
    let mut bytes = frame.as_slice();
    while !bytes.is_empty() {
        stream.set_write_timeout(Some(remaining(deadline)?))?;
        match stream.write(bytes) {
            Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
            Ok(n) => bytes = &bytes[n..],
            Err(e) if e.kind() == io::ErrorKind::Interrupted => (),
            Err(e) => return Err(e),
        }
    }
    let mut prefix = [0; 4];
    read_exact(stream, &mut prefix, deadline)?;
    let mut frame = vec![0; 4 + protocol::frame_len(prefix)?];
    frame[..4].copy_from_slice(&prefix);
    read_exact(stream, &mut frame[4..], deadline)?;
    Message::decode(&frame)
}

fn read_exact(stream: &mut UnixStream, mut out: &mut [u8], deadline: Instant) -> io::Result<()> {
    while !out.is_empty() {
        stream.set_read_timeout(Some(remaining(deadline)?))?;
        match stream.read(out) {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(n) => out = &mut out[n..],
            Err(e) if e.kind() == io::ErrorKind::Interrupted => (),
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;

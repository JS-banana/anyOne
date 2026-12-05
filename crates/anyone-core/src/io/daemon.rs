//! Client side of the anyoned v1 socket protocol.
mod launch;
mod socket;
pub(super) use socket::{FIRST_INPUT_REQUEST, Socket};

use crate::observe;
use anyoned::protocol::{self, ErrorCode, Message, Request};
use std::{
    io::{self, Read, Write},
    os::{fd::AsRawFd, unix::net::UnixStream},
    path::Path,
    time::{Duration, Instant},
};

const RETRY_SLICE: Duration = Duration::from_millis(20);

#[derive(Debug)]
pub(super) enum Handshake {
    Ready(UnixStream, DaemonVersion),
    Absent,
    Replace(libc::pid_t),
    Incompatible,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct DaemonProcess {
    pub pid: libc::pid_t,
    pub started_at: i64,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum DaemonVersion {
    #[default]
    Current,
    Outdated(Option<DaemonProcess>),
}

pub(super) fn connect_existing(home: &Path, stopping: impl Fn() -> bool) -> io::Result<Handshake> {
    let attempt = Attempt {
        deadline: Instant::now() + Duration::from_secs(2),
        stopping: &stopping,
    };
    attempt.check_stopping()?;
    match UnixStream::connect(home.join("run/anyoned.sock")) {
        Ok(socket) => handshake(socket, &attempt, None, false),
        Err(error) if absent(&error) => Ok(Handshake::Absent),
        Err(error) => Err(error),
    }
}

pub(super) fn connect(
    home: &Path,
    executable: Option<&Path>,
    launch_if_absent: bool,
    stopping: impl Fn() -> bool,
) -> io::Result<Handshake> {
    let path = home.join("run/anyoned.sock");
    let attempt = Attempt {
        deadline: Instant::now() + Duration::from_secs(2),
        stopping: &stopping,
    };
    let mut child: Option<launch::Child> = None;
    let expected = executable.map(|binary| anyoned::executable_version(Some(binary)));
    loop {
        attempt.slice()?;
        let state = match UnixStream::connect(&path) {
            Ok(socket) => handshake(
                socket,
                &attempt,
                expected.as_deref(),
                launch_if_absent && executable.is_some(),
            ),
            Err(error) if !launch_if_absent && child.is_none() && absent(&error) => {
                Ok(Handshake::Absent)
            }
            Err(error) => Err(error),
        };
        let binary = match state {
            Ok(Handshake::Replace(pid)) if child.is_none() => {
                let binary = executable.ok_or_else(invalid_handshake)?;
                wait_for_exit(pid, &attempt)?;
                Some(binary)
            }
            Ok(Handshake::Replace(_)) => return Err(invalid_handshake()),
            Ok(state) => {
                attempt.check_stopping()?;
                return Ok(state);
            }
            Err(error) if (launch_if_absent || child.is_some()) && retry_start(&error) => {
                // Our child may have lost anyoned.lock to a concurrent launch.
                // Try the endpoint before treating that child's exit as failure.
                if child.as_mut().is_some_and(|child| !child.running()) {
                    return Err(io::Error::other(
                        "anyoned exited during startup; see anyoned.start.log",
                    ));
                }
                let Some(binary) = executable else {
                    return Err(error);
                };
                child.is_none().then_some(binary)
            }
            Err(error) => return Err(error),
        };
        if let Some(binary) = binary {
            attempt.slice()?;
            child = Some(launch::launch(binary, home)?);
        }
        std::thread::sleep(attempt.slice()?);
    }
}

fn wait_for_exit(pid: libc::pid_t, attempt: &Attempt<'_>) -> io::Result<()> {
    loop {
        let delay = attempt.slice()?;
        // SAFETY: hello supplied a validated positive PID. Signal zero only
        // probes its existence; it cannot stop the daemon or its sessions.
        if unsafe { libc::kill(pid, 0) } < 0 {
            let error = io::Error::last_os_error();
            match error.raw_os_error() {
                // Handshake verified the peer UID. A PID we can no longer
                // probe can no longer be that daemon.
                Some(libc::ESRCH | libc::EPERM) => return Ok(()),
                Some(libc::EINTR) => (),
                _ => return Err(error),
            }
        }
        std::thread::sleep(delay);
    }
}

fn absent(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
    )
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
fn handshake(
    mut stream: UnixStream,
    attempt: &Attempt<'_>,
    expected: Option<&str>,
    replace_incompatible: bool,
) -> io::Result<Handshake> {
    prepare(&stream)?;
    // Install once while the connection is live. In particular, keep reading
    // a buffered shutdown reply even if the peer has already closed its end.
    stream.set_read_timeout(Some(RETRY_SLICE))?;
    stream.set_write_timeout(Some(RETRY_SLICE))?;
    let reply = round_trip(
        &mut stream,
        Request::Hello {
            request_id: 1,
            protocol: protocol::VERSION,
            client_version: env!("CARGO_PKG_VERSION").into(),
        },
        attempt,
    )?;
    let Message::Hello {
        request_id: 1,
        protocol,
        daemon_version,
        pid,
        alive_sessions,
    } = reply
    else {
        return Err(invalid_handshake());
    };
    let compatible = protocol == protocol::VERSION;
    let outdated = compatible && expected.is_some_and(|expected| expected != daemon_version);
    if alive_sessions == 0 && (outdated || (!compatible && replace_incompatible)) {
        if pid <= 1 || (outdated && peer_pid(&stream)? != pid) {
            return Err(invalid_handshake());
        }
        match round_trip(&mut stream, Request::Shutdown { request_id: 2 }, attempt)? {
            Message::Ok { request_id: 2 } => return Ok(Handshake::Replace(pid)),
            // Another compatible client may have started a session since hello.
            Message::Error {
                request_id: 2,
                code: ErrorCode::Busy,
                ..
            } => (),
            _ => return Err(invalid_handshake()),
        }
    }
    if !compatible {
        return Ok(Handshake::Incompatible);
    }

    let version = if outdated {
        DaemonVersion::Outdated(peer_process(&stream, pid))
    } else {
        DaemonVersion::Current
    };
    stream.set_read_timeout(None)?;
    stream.set_write_timeout(None)?;
    stream.set_nonblocking(true)?;
    Ok(Handshake::Ready(stream, version))
}

fn peer_process(stream: &UnixStream, pid: libc::pid_t) -> Option<DaemonProcess> {
    if peer_pid(stream).ok()? != pid {
        return None;
    }
    let started_at = observe::start_time(pid).ok()??;
    // No events can arrive before the first session request. Make sure the
    // peer was still connected while we read its start time, ruling out a PID
    // reused between hello and the process lookup.
    let mut byte = 0u8;
    // SAFETY: the connected fd is live and the one-byte output is writable.
    let n = unsafe {
        libc::recv(
            stream.as_raw_fd(),
            std::ptr::from_mut(&mut byte).cast(),
            1,
            libc::MSG_PEEK | libc::MSG_DONTWAIT,
        )
    };
    (n < 0 && io::Error::last_os_error().kind() == io::ErrorKind::WouldBlock)
        .then_some(DaemonProcess { pid, started_at })
}

fn peer_pid(stream: &UnixStream) -> io::Result<libc::pid_t> {
    let mut pid: libc::pid_t = 0;
    let mut len = size_of_val(&pid) as libc::socklen_t;
    // SAFETY: getsockopt writes a pid_t to the provided buffer and updates len.
    if unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_LOCAL,
            libc::LOCAL_PEERPID,
            std::ptr::from_mut(&mut pid).cast(),
            &mut len,
        )
    } < 0
    {
        return Err(io::Error::last_os_error());
    }
    if len as usize != size_of_val(&pid) || pid <= 1 {
        return Err(invalid_handshake());
    }
    Ok(pid)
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

struct Attempt<'a> {
    deadline: Instant,
    stopping: &'a dyn Fn() -> bool,
}

impl Attempt<'_> {
    fn check_stopping(&self) -> io::Result<()> {
        if (self.stopping)() {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "runtime stopping",
            ));
        }
        Ok(())
    }

    fn slice(&self) -> io::Result<Duration> {
        self.check_stopping()?;
        let time = self.deadline.saturating_duration_since(Instant::now());
        if time.is_zero() {
            Err(io::ErrorKind::TimedOut.into())
        } else {
            Ok(time.min(RETRY_SLICE))
        }
    }
}

fn retry_io(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
    )
}

fn round_trip(
    stream: &mut UnixStream,
    request: Request,
    attempt: &Attempt<'_>,
) -> io::Result<Message> {
    let frame = request.encode()?;
    // Hello and shutdown are small. Still preserve the deadline across partial writes.
    let mut bytes = frame.as_slice();
    while !bytes.is_empty() {
        attempt.slice()?;
        match stream.write(bytes) {
            Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
            Ok(n) => bytes = &bytes[n..],
            Err(e) if retry_io(&e) => (),
            Err(e) => return Err(e),
        }
    }
    let mut prefix = [0; 4];
    read_exact(stream, &mut prefix, attempt)?;
    let mut frame = vec![0; 4 + protocol::frame_len(prefix)?];
    frame[..4].copy_from_slice(&prefix);
    read_exact(stream, &mut frame[4..], attempt)?;
    Message::decode(&frame)
}

fn read_exact(
    stream: &mut UnixStream,
    mut out: &mut [u8],
    attempt: &Attempt<'_>,
) -> io::Result<()> {
    while !out.is_empty() {
        attempt.slice()?;
        match stream.read(out) {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(n) => out = &mut out[n..],
            Err(e) if retry_io(&e) => (),
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;

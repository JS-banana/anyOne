//! Client side of the anyoned v1 socket protocol.
mod launch;
mod socket;
pub(super) use launch::replacement_version;
pub(super) use socket::{FIRST_INPUT_REQUEST, Socket};

use crate::observe;
use anyoned::{
    protocol::{self, ErrorCode, Message, Request},
    server::InstanceLockHeld,
};
use std::{
    io::{self, Read, Write},
    os::{fd::AsRawFd, unix::net::UnixStream},
    path::Path,
    time::{Duration, Instant},
};

const RETRY_SLICE: Duration = Duration::from_millis(20);
const APP_START_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug)]
pub(super) enum Handshake {
    Ready(UnixStream, Option<OutdatedPeer>, bool),
    Absent,
    Replace(libc::pid_t),
    ReplacementPending(io::Error),
    Incompatible,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct DaemonProcess {
    pub pid: libc::pid_t,
    pub started_at: i64,
    token: AuditToken,
}

// Darwin's audit_token_t is eight uint32_t values. The sixth holds the PID;
// libproc also checks the PID version in the token when delivering a signal.
#[repr(C)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct AuditToken([u32; 8]);

unsafe extern "C" {
    fn proc_signal_with_audittoken(token: *mut AuditToken, signal: libc::c_int) -> libc::c_int;
}

impl DaemonProcess {
    pub(crate) fn signal(self, signal: libc::c_int) -> io::Result<()> {
        self.token.signal(signal)
    }
}

impl AuditToken {
    fn signal(mut self, signal: libc::c_int) -> io::Result<()> {
        // SAFETY: libproc borrows a complete audit_token_t for this call.
        match unsafe { proc_signal_with_audittoken(&mut self, signal) } {
            0 => Ok(()),
            errno => Err(io::Error::from_raw_os_error(errno)),
        }
    }
}

#[derive(Debug)]
pub(super) struct OutdatedPeer {
    pub pid: libc::pid_t,
    pub process: Option<DaemonProcess>,
    pub version: String,
}

pub(super) fn connect_existing(home: &Path, stopping: impl Fn() -> bool) -> io::Result<Handshake> {
    let attempt = Attempt {
        deadline: Instant::now() + Duration::from_secs(2),
        stopping: &stopping,
    };
    attempt.check_stopping()?;
    match UnixStream::connect(home.join("run/anyoned.sock")) {
        Ok(socket) => handshake(socket, &attempt, None, false),
        Err(error) if absent(&error) => confirm_absence(home),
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
    let mut attempt = Attempt {
        deadline: Instant::now() + Duration::from_secs(2),
        stopping: &stopping,
    };
    // Resolve how this executable will be started before hello can shut down
    // an idle peer. A bundle may contain executables other than its main one.
    let target = executable.map(launch::Target::new);
    let mut replaced = false;
    let mut started = None;
    let mut stage = launch::StartupStage::Socket;
    let result = (|| {
        loop {
            attempt.slice()?;
            let state = match UnixStream::connect(&path) {
                Ok(socket) => {
                    stage = launch::StartupStage::Handshake;
                    handshake(
                        socket,
                        &attempt,
                        executable,
                        launch_if_absent && executable.is_some(),
                    )
                }
                Err(error) if !launch_if_absent && started.is_none() && absent(&error) => {
                    confirm_absence(home)
                }
                Err(error) => Err(error),
            };
            let to_launch = match state {
                Ok(Handshake::Replace(pid)) if started.is_none() => {
                    let target = target.ok_or_else(invalid_handshake)?;
                    wait_for_exit(pid, &attempt)?;
                    replaced = true;
                    Some(target)
                }
                Ok(Handshake::Replace(_)) => return Err(invalid_handshake()),
                Ok(state) => {
                    attempt.check_stopping()?;
                    return Ok(state);
                }
                Err(error) if (launch_if_absent || started.is_some()) && retry_start(&error) => {
                    if let Some(launch::Started::Direct(child)) = started.as_mut()
                        && let Some(status) = child.try_wait()?
                    {
                        if status.code() != Some(i32::from(InstanceLockHeld::EXIT_CODE)) {
                            return Err(io::Error::other(
                                "anyoned exited during startup; see anyoned.start.log",
                            ));
                        }
                        // The lock holder may still be preparing its socket.
                        // Wait within the original deadline without launching again.
                        started = Some(launch::Started::LockContended);
                    }
                    started.is_none().then_some(target.ok_or(error)?)
                }
                Err(error) => return Err(error),
            };
            if let Some(target) = to_launch {
                attempt.slice()?;
                if matches!(target, launch::Target::App(_)) {
                    attempt.deadline = Instant::now() + APP_START_TIMEOUT;
                    stage = launch::StartupStage::Socket;
                }
                started = Some(target.launch(home, &attempt)?);
            }
            std::thread::sleep(attempt.slice()?);
        }
    })()
    .map_err(|error| match &started {
        Some(launch::Started::App(log)) => launch::report_start_error(log, home, stage, error),
        _ => error,
    });
    // Only offer a launch-only retry once shutdown was acknowledged and the
    // old process is gone. Original startup errors keep their usual path.
    if replaced && !stopping() && !matches!(result, Ok(Handshake::Ready(..))) {
        Ok(Handshake::ReplacementPending(
            result.err().unwrap_or_else(invalid_handshake),
        ))
    } else {
        result
    }
}

pub(super) fn connect_error(error: io::Error) -> super::Error {
    match error.downcast::<launch::StartupFailure>() {
        Ok(failure) => super::Error::DaemonStartup(failure.0),
        Err(error) => {
            crate::diag::report_io(crate::diag::Stage::DaemonConnect, &error);
            super::Error::System
        }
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

// The listener can disappear while Endpoint still owns its exclusive flock
// and all its sessions. Only a missing or unlocked guard permits a synthetic
// empty List. A busy or unreadable guard follows the existing List backoff.
fn confirm_absence(home: &Path) -> io::Result<Handshake> {
    use std::os::unix::fs::OpenOptionsExt;
    let file = match std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(home.join("run/anyoned.lock"))
    {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Handshake::Absent),
        Err(error) => return Err(error),
    };
    if !file.metadata()?.is_file() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    file.try_lock_shared()?;
    file.unlock()?;
    Ok(Handshake::Absent)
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
    executable: Option<&Path>,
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
            client_version: format!("{}{}", env!("ANYONE_VERSION"), protocol::RELEASE_SUFFIX),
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
    let suffix = daemon_version.strip_suffix(protocol::RELEASE_SUFFIX);
    let release_exited = suffix.is_some();
    let daemon_version = suffix.map(str::to_owned).unwrap_or(daemon_version);
    let compatible = protocol == protocol::VERSION;
    let expected = executable.map(replacement_version);
    let outdated = compatible
        && expected.as_ref().is_some_and(|expected| {
            !expected
                .as_ref()
                .is_ok_and(|version| *version == daemon_version)
        });
    let can_replace = expected.is_some_and(|version| version.is_ok());
    if alive_sessions == 0 && can_replace && (outdated || (!compatible && replace_incompatible)) {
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

    let peer = outdated.then(|| OutdatedPeer {
        pid,
        process: peer_process(&stream, pid),
        version: daemon_version,
    });
    stream.set_read_timeout(None)?;
    stream.set_write_timeout(None)?;
    stream.set_nonblocking(true)?;
    Ok(Handshake::Ready(stream, peer, release_exited))
}

pub(super) fn peer_process(stream: &UnixStream, pid: libc::pid_t) -> Option<DaemonProcess> {
    let token: AuditToken = peer_option(stream, libc::LOCAL_PEERTOKEN, AuditToken([0; 8])).ok()?;
    if peer_pid(stream).ok()? != pid || i32::try_from(token.0[5]).ok()? != pid {
        return None;
    }
    let started_at = observe::start_time(pid).ok()??;
    Some(DaemonProcess {
        pid,
        started_at,
        token,
    })
}

fn peer_pid(stream: &UnixStream) -> io::Result<libc::pid_t> {
    let pid = peer_option(stream, libc::LOCAL_PEERPID, 0 as libc::pid_t)?;
    if pid <= 1 {
        return Err(invalid_handshake());
    }
    Ok(pid)
}

fn peer_option<T>(stream: &UnixStream, option: libc::c_int, mut value: T) -> io::Result<T> {
    let mut len = size_of_val(&value) as libc::socklen_t;
    // SAFETY: callers supply the C integer or audit token matching the socket
    // option. The initialized buffer and len are writable for this call.
    if unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_LOCAL,
            option,
            std::ptr::from_mut(&mut value).cast(),
            &mut len,
        )
    } < 0
    {
        return Err(io::Error::last_os_error());
    }
    if len as usize != size_of_val(&value) {
        return Err(invalid_handshake());
    }
    Ok(value)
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
mod launch_services_tests;
#[cfg(test)]
mod tests;

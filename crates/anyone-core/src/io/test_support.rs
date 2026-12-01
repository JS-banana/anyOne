//! Isolated homes, embedded servers for tests, and the real binary for lifecycle/benchmarks.
use super::{Callback, Runtime};
use anyoned::{
    protocol::{self, Message, Request},
    server::{Config, Server, Stop},
};
use std::{
    io::{Read, Write},
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};
use tempfile::TempDir;

pub(super) struct Embedded {
    pub home: TempDir,
    stop: Arc<Stop>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Embedded {
    pub fn new() -> Self {
        let home = temp();
        let server = Server::open(Config::new(home.path())).unwrap();
        let stop = Arc::new(Stop::default());
        let signal = Arc::clone(&stop);
        let thread = thread::spawn(move || server.serve(Some(&signal)).unwrap());
        Self {
            home,
            stop,
            thread: Some(thread),
        }
    }

    pub fn runtime(&self, callback: Box<Callback>) -> Runtime {
        Runtime::start(callback, None, Some(self.home.path().into())).unwrap()
    }
}

impl Drop for Embedded {
    fn drop(&mut self) {
        self.stop.request().unwrap();
        self.thread.take().unwrap().join().unwrap();
    }
}

pub(super) fn temp() -> TempDir {
    tempfile::Builder::new()
        .prefix("at.")
        .tempdir_in("/tmp")
        .unwrap()
}

pub(crate) struct Binary {
    pub path: PathBuf,
    _build: Option<TempDir>,
}

impl Binary {
    pub fn new() -> Self {
        // Cargo provides the variable to the binary's package, but not to
        // dependency consumers. Workspace tests also build the sibling bin.
        let profile = Path::new(env!("OUT_DIR")).ancestors().nth(3).unwrap();
        if let Some(path) = std::env::var_os("CARGO_BIN_EXE_anyoned")
            .map(PathBuf::from)
            .or_else(|| {
                let path = profile.join("anyoned");
                path.is_file().then_some(path)
            })
        {
            return Self { path, _build: None };
        }
        // A standalone `cargo test -p anyone-core` may not have built it.
        // An independent build dir avoids contention with the outer Cargo.
        let build = temp();
        let mut command = Command::new(env!("CARGO"));
        command
            .args(["build", "--locked", "-q", "-p", "anyoned", "--target-dir"])
            .arg(build.path())
            .current_dir(env!("CARGO_MANIFEST_DIR"));
        let profile_name = if cfg!(debug_assertions) {
            "debug"
        } else {
            command.arg("--release");
            "release"
        };
        assert!(command.status().unwrap().success());
        let path = build.path().join(profile_name).join("anyoned");
        assert!(path.is_file());
        Self {
            path,
            _build: Some(build),
        }
    }
}

pub(crate) struct RealDaemon {
    home: TempDir,
    binary: Binary,
}

impl RealDaemon {
    pub fn new() -> Self {
        Self {
            home: temp(),
            binary: Binary::new(),
        }
    }

    pub fn home(&self) -> &Path {
        self.home.path()
    }

    pub fn runtime(&self, callback: Box<Callback>) -> Runtime {
        Runtime::start(
            callback,
            Some(self.binary.path.clone()),
            Some(self.home().into()),
        )
        .unwrap()
    }

    pub fn pid(&self) -> i32 {
        self.peer().unwrap().1
    }

    fn peer(&self) -> Option<(UnixStream, i32)> {
        let mut socket = UnixStream::connect(self.home().join("run/anyoned.sock")).ok()?;
        let timeout = Some(Duration::from_millis(250));
        socket.set_read_timeout(timeout).ok()?;
        socket.set_write_timeout(timeout).ok()?;
        send(
            &mut socket,
            Request::Hello {
                request_id: 1,
                protocol: protocol::VERSION,
                client_version: "core lifecycle test".into(),
            },
        )
        .ok()?;
        let Message::Hello {
            request_id: 1,
            pid,
            protocol: protocol::VERSION,
            ..
        } = recv(&mut socket).ok()?
        else {
            return None;
        };
        (pid > 1 && pid != std::process::id() as i32).then_some((socket, pid))
    }
}

impl Drop for RealDaemon {
    fn drop(&mut self) {
        if let Some((_, pid)) = self.peer() {
            // SAFETY: this is the real daemon started in our exclusive temp home.
            unsafe { libc::kill(pid, libc::SIGTERM) };
            let socket = self.home().join("run/anyoned.sock");
            eventually(|| !socket.exists());
        }
    }
}

#[track_caller]
pub(super) fn eventually(mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(6);
    while !done() {
        assert!(Instant::now() < deadline, "condition did not become true");
        thread::sleep(Duration::from_millis(2));
    }
}

fn send(socket: &mut UnixStream, request: Request) -> std::io::Result<()> {
    socket.write_all(&request.encode()?)
}

pub(super) fn recv(socket: &mut UnixStream) -> std::io::Result<Message> {
    let mut prefix = [0; 4];
    socket.read_exact(&mut prefix)?;
    let mut frame = vec![0; 4 + protocol::frame_len(prefix)?];
    frame[..4].copy_from_slice(&prefix);
    socket.read_exact(&mut frame[4..])?;
    Message::decode(&frame)
}

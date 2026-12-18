//! Fixtures that need the IO driver's private callback and peer credentials.
use super::{Callback, Runtime};
use crate::test_support::{eventually, hello, recv, send, temp};
use anyoned::{
    protocol::{self, Message},
    ring::CAPACITY,
    server::{Config, Server, Stop},
};
use std::{
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
    thread,
    time::Duration,
};
use tempfile::TempDir;

pub(crate) struct Embedded {
    pub home: TempDir,
    stop: Arc<Stop>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Embedded {
    pub fn new() -> Self {
        Self::with_ring_capacity(CAPACITY)
    }

    pub fn with_ring_capacity(ring_capacity: usize) -> Self {
        let home = temp();
        let mut config = Config::new(home.path());
        config.ring_capacity = ring_capacity;
        let server = Server::open(config).unwrap();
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

    pub fn executable(&self) -> &Path {
        &self.binary.path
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

    pub fn process(&self) -> super::DaemonProcess {
        let (socket, pid) = self.peer().unwrap();
        super::daemon::peer_process(&socket, pid).unwrap()
    }

    pub(super) fn peer(&self) -> Option<(UnixStream, i32)> {
        let mut socket = UnixStream::connect(self.home().join("run/anyoned.sock")).ok()?;
        let timeout = Some(Duration::from_millis(250));
        socket.set_read_timeout(timeout).ok()?;
        socket.set_write_timeout(timeout).ok()?;
        send(&mut socket, hello("core lifecycle test")).ok()?;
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
        if let Some((socket, pid)) = self.peer()
            && let Some(process) = super::daemon::peer_process(&socket, pid)
        {
            process.signal(libc::SIGTERM).unwrap();
            let socket = self.home().join("run/anyoned.sock");
            eventually(|| !socket.exists());
        }
    }
}

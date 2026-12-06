//! Isolated homes, embedded servers for tests, and the real binary for lifecycle/benchmarks.
use super::{Callback, Runtime};
use anyoned::{
    protocol::{self, Message, Request},
    ring::CAPACITY,
    server::{Config, Server, Stop},
};
use std::{
    io::{Read, Write},
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

pub(crate) fn session_marker_child(uuid: &str) -> Child {
    // Apple's platform binaries hide their environments from KERN_PROCARGS2.
    // Use the same unrestricted test executable as the fake old process.
    Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            "observe::tests::session_marker_child_fixture",
        ])
        .env_clear()
        .env("ANYONE_SESSION_ID", uuid)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap()
}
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

pub(crate) fn temp() -> TempDir {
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
        if let Some((socket, pid)) = self.peer()
            && let Some(process) = super::daemon::peer_process(&socket, pid)
        {
            process.signal(libc::SIGTERM).unwrap();
            let socket = self.home().join("run/anyoned.sock");
            eventually(|| !socket.exists());
        }
    }
}

#[track_caller]
pub(crate) fn eventually(mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(6);
    while !done() {
        assert!(Instant::now() < deadline, "condition did not become true");
        thread::sleep(Duration::from_millis(2));
    }
}

pub(crate) fn send(socket: &mut UnixStream, request: Request) -> std::io::Result<()> {
    socket.write_all(&request.encode()?)
}

pub(crate) fn recv(socket: &mut UnixStream) -> std::io::Result<Message> {
    let mut prefix = [0; 4];
    socket.read_exact(&mut prefix)?;
    let mut frame = vec![0; 4 + protocol::frame_len(prefix)?];
    frame[..4].copy_from_slice(&prefix);
    socket.read_exact(&mut frame[4..])?;
    Message::decode(&frame)
}

#[test]
fn concurrent_cold_spawns_share_the_daemon_that_wins_the_lock() {
    use super::Spawn;
    use anyoned::protocol::{Size, Uuid};
    use std::{fs, os::unix::net::UnixListener};

    let daemon = RealDaemon::new();
    let home = daemon.home();
    let [first, second] = [(); 2].map(|()| daemon.runtime(Box::new(|_, _| {})));
    let log = home.join("run/anyoned.start.log");
    // Both clients start the real binary after losing the fake endpoint
    // during hello. The loser of the lock race must use the winner's socket.
    fs::create_dir(home.join("run")).unwrap();
    let path = home.join("run/anyoned.sock");
    let listener = UnixListener::bind(&path).unwrap();
    let spawn = |runtime: &Runtime| {
        runtime
            .spawn(Spawn {
                argv: vec!["/usr/bin/true".into()],
                cwd: home.into(),
                size: Size {
                    cols: 80,
                    rows: 24,
                    cell_w: 8,
                    cell_h: 16,
                },
            })
            .unwrap_or_else(|error| {
                panic!(
                    "{error:?}; binary={:?}; start.log={:?}",
                    daemon.executable(),
                    fs::read_to_string(&log)
                )
            })
            .uuid
    };
    let uuids = thread::scope(|scope| {
        let a = scope.spawn(|| spawn(&first));
        let b = scope.spawn(|| spawn(&second));
        let sockets = [(); 2].map(|()| {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut header = [0; 4];
            socket.read_exact(&mut header).unwrap();
            let mut payload = vec![0; protocol::frame_len(header).unwrap()];
            socket.read_exact(&mut payload).unwrap();
            socket
        });
        fs::remove_file(path).unwrap();
        drop(listener);
        drop(sockets);
        [a.join().unwrap(), b.join().unwrap()].map(|uuid| Uuid::new(uuid).unwrap())
    });
    eventually(|| {
        fs::read_to_string(&log).is_ok_and(|log| log.contains("anyoned lock is already held"))
    });
    let (mut socket, _) = daemon.peer().unwrap();
    send(&mut socket, Request::List { request_id: 2 }).unwrap();
    let Message::Sessions {
        request_id: 2,
        sessions,
    } = recv(&mut socket).unwrap()
    else {
        panic!("expected both sessions from the same daemon");
    };
    assert_eq!(sessions.len(), uuids.len());
    assert!(
        uuids
            .iter()
            .all(|uuid| sessions.iter().any(|session| session.uuid == *uuid))
    );
}

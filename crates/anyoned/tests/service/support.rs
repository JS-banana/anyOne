use anyoned::{
    protocol::*,
    server::{Config, Server, Stop},
};
use std::io::{self, Read, Write};
use std::os::unix::{net::UnixStream, process::CommandExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};
use tempfile::TempDir;

pub const SIZE: Size = Size {
    cols: 80,
    rows: 24,
    cell_w: 8,
    cell_h: 16,
};
const TIMEOUT: Duration = Duration::from_secs(10);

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

pub fn socket(home: &Path) -> PathBuf {
    Config::new(home).socket_path().unwrap()
}

#[track_caller]
pub fn eventually(mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < TIMEOUT, "condition did not become true");
        thread::sleep(Duration::from_millis(5));
    }
}

#[track_caller]
pub fn assert_gone(pgid: libc::pid_t) {
    assert!(pgid > 1);
    // SAFETY: signal 0 checks only the process group of our test child.
    assert_eq!(unsafe { libc::kill(-pgid, 0) }, -1);
    assert_eq!(io::Error::last_os_error().raw_os_error(), Some(libc::ESRCH));
}

pub struct Daemon {
    home: TempDir,
    stop: Arc<Stop>,
    result: mpsc::Receiver<io::Result<()>>,
    worker: Option<thread::JoinHandle<()>>,
}

impl Daemon {
    pub fn new() -> Self {
        Self::start(temp(), Duration::from_secs(600))
    }

    pub fn for_close_delivery() -> Self {
        let home = temp();
        let mut config = Config::new(home.path());
        // These tests measure delivery, not whether the HUP handler can
        // produce all its output before the production escalation deadline.
        config.close_grace = Duration::from_secs(10);
        let server = Server::open(config).unwrap();
        Self::launch(home, server)
    }

    pub fn start(home: TempDir, idle_timeout: Duration) -> Self {
        let server = Self::open(&home, idle_timeout);
        Self::launch(home, server)
    }

    pub fn start_connected(home: TempDir, idle_timeout: Duration) -> (Self, Client) {
        let server = Self::open(&home, idle_timeout);
        let mut client = Client::connect(home.path());
        let daemon = Self::launch(home, server);
        client.hello(VERSION, "service test");
        (daemon, client)
    }

    fn open(home: &TempDir, idle_timeout: Duration) -> Server {
        let mut config = Config::new(home.path());
        config.idle_timeout = idle_timeout;
        Server::open(config).unwrap()
    }

    fn launch(home: TempDir, server: Server) -> Self {
        let stop = Arc::new(Stop::default());
        let stop_handle = stop.clone();
        let (tx, result) = mpsc::sync_channel(1);
        let worker = thread::spawn(move || {
            let _ = tx.send(server.serve(Some(&stop_handle)));
        });
        Self {
            home,
            stop,
            result,
            worker: Some(worker),
        }
    }

    pub fn home(&self) -> &Path {
        self.home.path()
    }

    pub fn connect(&self) -> Client {
        Client::connect(self.home())
    }

    pub fn client(&self) -> Client {
        let mut client = self.connect();
        client.hello(VERSION, "service test");
        client
    }

    pub fn stop(&self) {
        self.stop.request().unwrap();
    }

    pub fn assert_running_for(&self, duration: Duration) {
        assert!(matches!(
            self.result.recv_timeout(duration),
            Err(mpsc::RecvTimeoutError::Timeout)
        ));
    }

    pub fn wait(&mut self) -> io::Result<()> {
        let result = self
            .result
            .recv_timeout(TIMEOUT)
            .expect("daemon did not return");
        self.worker.take().unwrap().join().unwrap();
        result
    }

    pub fn finish(mut self) -> io::Result<()> {
        self.wait()
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        if let Some(worker) = self.worker.take() {
            let _ = self.stop.request();
            if self.result.recv_timeout(TIMEOUT).is_ok() {
                let _ = worker.join();
            }
        }
    }
}

pub struct Client(pub UnixStream);

impl Client {
    pub fn connect(home: &Path) -> Self {
        let path = socket(home);
        let mut connection = None;
        eventually(|| match UnixStream::connect(&path) {
            Ok(stream) => {
                connection = Some(stream);
                true
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
                ) =>
            {
                false
            }
            Err(error) => panic!("connect {path:?}: {error}"),
        });
        let stream = connection.unwrap();
        stream.set_read_timeout(Some(TIMEOUT)).unwrap();
        stream.set_write_timeout(Some(TIMEOUT)).unwrap();
        Self(stream)
    }

    pub fn send(&mut self, request: Request) {
        self.0.write_all(&request.encode().unwrap()).unwrap();
    }

    pub fn recv(&mut self) -> Message {
        let mut prefix = [0; 4];
        self.0.read_exact(&mut prefix).unwrap();
        let mut frame = vec![0; 4 + frame_len(prefix).unwrap()];
        frame[..4].copy_from_slice(&prefix);
        self.0.read_exact(&mut frame[4..]).unwrap();
        Message::decode(&frame).unwrap()
    }

    pub fn until(&mut self, mut predicate: impl FnMut(&Message) -> bool) -> Message {
        let start = Instant::now();
        loop {
            let message = self.recv();
            if predicate(&message) {
                return message;
            }
            assert!(
                start.elapsed() < TIMEOUT,
                "expected event did not arrive; last: {message:?}"
            );
        }
    }

    pub fn hello(&mut self, protocol: u32, version: &str) -> u32 {
        self.send(Request::Hello {
            request_id: 1,
            protocol,
            client_version: version.into(),
        });
        match self.recv() {
            Message::Hello {
                request_id: 1,
                protocol: VERSION,
                pid,
                alive_sessions,
                daemon_version,
            } if pid > 0 && !daemon_version.is_empty() => alive_sessions,
            other => panic!("expected hello, got {other:?}"),
        }
    }

    pub fn spawn(&mut self, home: &Path, uuid: Uuid, script: &str) -> i32 {
        self.spawn_argv(home, uuid, &["/bin/sh", "-c", script])
    }

    pub fn spawn_argv(&mut self, home: &Path, uuid: Uuid, argv: &[&str]) -> i32 {
        self.send(Request::Spawn {
            request_id: 2,
            uuid,
            argv: argv.iter().map(|&arg| arg.into()).collect(),
            cwd: home.to_str().unwrap().into(),
            env: vec![("PATH".into(), "/usr/bin:/bin".into())],
            size: SIZE,
        });
        match self.recv() {
            Message::Spawned {
                request_id: 2,
                uuid: actual,
                pid,
            } if actual == uuid && pid > 1 => pid,
            other => panic!("expected spawned, got {other:?}"),
        }
    }

    pub fn output(&mut self, expected: Uuid, at: u64, len: usize) -> Vec<u8> {
        let mut output = Vec::new();
        while output.len() < len {
            match self.recv() {
                Message::Output {
                    uuid,
                    offset,
                    bytes,
                } => {
                    assert_eq!((uuid, offset), (expected, at + output.len() as u64));
                    assert!(!bytes.is_empty());
                    output.extend(bytes);
                }
                other => panic!("expected output, got {other:?}"),
            }
        }
        assert_eq!(output.len(), len);
        output
    }

    pub fn list(&mut self) -> Vec<Session> {
        self.send(Request::List { request_id: 100 });
        match self.until(|frame| {
            matches!(
                frame,
                Message::Sessions {
                    request_id: 100,
                    ..
                }
            )
        }) {
            Message::Sessions { sessions, .. } => sessions,
            _ => unreachable!(),
        }
    }

    pub fn ok(&mut self, request: Request) {
        let id = request.request_id();
        self.send(request);
        assert_eq!(
            self.until(|frame| matches!(frame, Message::Ok { .. } | Message::Error { .. })),
            Message::Ok { request_id: id }
        );
    }

    pub fn error(&mut self, request: Request, expected: ErrorCode) {
        let id = request.request_id();
        self.send(request);
        match self.until(|frame| matches!(frame, Message::Ok { .. } | Message::Error { .. })) {
            Message::Error {
                request_id,
                code,
                message,
            } => {
                assert_eq!((request_id, code), (id, expected));
                assert!(!message.is_empty());
            }
            other => panic!("expected {expected:?}, got {other:?}"),
        }
    }
}

pub fn binary_command(home: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_anyoned"));
    cmd.env_clear().env("ANYONE_HOME", home);
    cmd
}

pub struct Binary(Child);

impl Binary {
    pub fn launch(home: &Path, umask: Option<libc::mode_t>) -> Self {
        let mut cmd = binary_command(home);
        if let Some(mask) = umask {
            // SAFETY: only async-signal-safe umask runs in the pre-exec child;
            // never change the test process's umask or environment.
            unsafe {
                cmd.pre_exec(move || {
                    libc::umask(mask);
                    Ok(())
                });
            }
        }
        Self::spawn(cmd)
    }

    pub fn spawn(mut cmd: Command) -> Self {
        Self(cmd.spawn().unwrap())
    }

    pub fn pid(&self) -> i32 {
        self.0.id() as i32
    }

    pub fn term(&mut self) -> ExitStatus {
        // SAFETY: targets our actual daemon subprocess, not a process group.
        assert_eq!(unsafe { libc::kill(self.pid(), libc::SIGTERM) }, 0);
        let mut result = None;
        eventually(|| {
            result = self.0.try_wait().unwrap();
            result.is_some()
        });
        result.unwrap()
    }
}

impl Drop for Binary {
    fn drop(&mut self) {
        if self.0.try_wait().ok().flatten().is_some() {
            return;
        }
        // SAFETY: clean up only this test's daemon, letting it close PTYs first.
        unsafe {
            libc::kill(self.pid(), libc::SIGTERM);
        }
        let start = Instant::now();
        while start.elapsed() < TIMEOUT {
            if self.0.try_wait().ok().flatten().is_some() {
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

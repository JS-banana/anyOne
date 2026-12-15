use super::*;
use crate::{
    protocol::{Exit, Size},
    pty::child_waitable,
    ring::CAPACITY,
};
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::process::{Child, Command, Stdio};
use std::thread;

struct StopOnDrop<'a>(&'a Stop);

impl Drop for StopOnDrop<'_> {
    fn drop(&mut self) {
        let _ = self.0.request();
    }
}

fn thread_cpu() -> Duration {
    let mut time = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: the kernel writes the current thread's CPU time into a live timespec.
    let rc = unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut time) };
    assert_eq!(rc, 0);
    Duration::new(time.tv_sec as u64, time.tv_nsec as u32)
}

fn uuid(n: u8) -> Uuid {
    let mut bytes = *b"a1000000-0000-4000-8000-000000000000";
    bytes[35] = b'0' + n;
    Uuid::new(bytes).unwrap()
}

fn client_pair(server: &mut Server) -> (usize, Client, UnixStream) {
    let (socket, peer) = UnixStream::pair().unwrap();
    socket.set_nonblocking(true).unwrap();
    peer.set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    peer.set_write_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let id = server.allocate_id().unwrap();
    server
        .queue
        .watch(
            socket.as_raw_fd() as usize,
            id,
            libc::EVFILT_READ,
            libc::EV_ADD,
            0,
        )
        .unwrap();
    let mut client = Client::new(socket);
    client.handshake = Handshake::Compatible;
    (id, client, peer)
}

fn add_session(server: &mut Server, home: &Path, uuid: Uuid, script: &str) -> (usize, UnixStream) {
    add_session_argv(server, home, uuid, &["/bin/sh", "-c", script])
}

fn add_session_argv(
    server: &mut Server,
    home: &Path,
    uuid: Uuid,
    argv: &[&str],
) -> (usize, UnixStream) {
    let (id, mut client, peer) = client_pair(server);
    server.request(id, &mut client, spawn_request(home, uuid, argv));
    assert!(server.sessions.contains_key(&uuid));
    server.clients.insert(id, client);
    (id, peer)
}

fn spawn_request(home: &Path, uuid: Uuid, argv: &[&str]) -> Request {
    Request::Spawn {
        request_id: 1,
        uuid,
        argv: argv.iter().map(|&arg| arg.into()).collect(),
        cwd: home.to_str().unwrap().into(),
        env: vec![],
        size: Size {
            cols: 80,
            rows: 24,
            cell_w: 8,
            cell_h: 16,
        },
    }
}

fn fill_socket(socket: &mut UnixStream) -> u64 {
    let mut filled = 0;
    let zeros = [0; 4096];
    for data in [&zeros[..], &zeros[..1]] {
        loop {
            match socket.write(data) {
                Ok(n) => {
                    assert!(n > 0);
                    filled += n as u64;
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                Err(error) => panic!("fill socket: {error}"),
            }
        }
    }
    filled
}

fn wait_for_pty_read_pause(server: &mut Server, uuid: Uuid) {
    let paused = server.sessions[&uuid].pause_read_at();
    let mut buf = [0; MAX_DATA];
    let deadline = Instant::now() + Duration::from_secs(10);
    while server.sessions[&uuid].ring.tail() < paused {
        server.session(uuid).unwrap().read_ready = true;
        server.service_sessions(&mut buf, Instant::now());
        assert!(
            Instant::now() < deadline,
            "PTY did not fill the read window"
        );
        thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(server.sessions[&uuid].ring.tail(), paused);
    assert!(server.sessions[&uuid].read_can_resume(|| None));
}

fn send(socket: &mut UnixStream, request: Request) {
    socket.write_all(&request.encode().unwrap()).unwrap();
}

fn recv(socket: &mut UnixStream) -> Message {
    let mut prefix = [0; 4];
    socket.read_exact(&mut prefix).unwrap();
    let mut frame = prefix.to_vec();
    frame.resize(4 + protocol::frame_len(prefix).unwrap(), 0);
    socket.read_exact(&mut frame[4..]).unwrap();
    Message::decode(&frame).unwrap()
}

fn until(socket: &mut UnixStream, predicate: impl Fn(&Message) -> bool) -> Message {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let message = recv(socket);
        if predicate(&message) {
            return message;
        }
        assert!(Instant::now() < deadline, "last frame: {message:?}");
    }
}

#[test]
fn spawn_timeout_keeps_serving_and_reaps_child() {
    struct WaitOnDrop(Child);
    impl Drop for WaitOnDrop {
        fn drop(&mut self) {
            // The input pipe closes on unwind, letting cat exit. This wait
            // cleans up on failure if the server did not take ownership.
            let _ = self.0.wait();
        }
    }

    let home = tempfile::tempdir_in("/tmp").unwrap();
    let mut server = Server::open(Config::new(home.path())).unwrap();
    let (client_id, client, mut peer) = client_pair(&mut server);
    server.clients.insert(client_id, client);
    let reply_limit = Duration::from_secs(3);
    peer.set_read_timeout(Some(reply_limit)).unwrap();

    // Keep a real child alive past the simulated timeout to exercise the
    // handoff that happens when SIGKILL has not made the process waitable yet.
    let mut blocked = WaitOnDrop(
        Command::new("/bin/cat")
            .stdin(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let pid = blocked.0.id() as libc::pid_t;
    let input = blocked.0.stdin.take().unwrap();
    server.spawn_fault = Some(SpawnError::PendingReap {
        error: io::Error::from_raw_os_error(libc::ETIMEDOUT),
        pid,
    });

    let stop = Stop::default();
    thread::scope(|scope| {
        let worker = scope.spawn(|| server.serve(Some(&stop)).unwrap());
        let _stop_on_failure = StopOnDrop(&stop);
        let start = Instant::now();
        send(
            &mut peer,
            spawn_request(home.path(), uuid(9), &["/usr/bin/true"]),
        );
        assert!(matches!(
            recv(&mut peer),
            Message::Error {
                request_id: 1,
                code: ErrorCode::System,
                ..
            }
        ));
        assert!(start.elapsed() < reply_limit);
        send(&mut peer, Request::List { request_id: 2 });
        assert_eq!(
            recv(&mut peer),
            Message::Sessions {
                request_id: 2,
                sessions: vec![]
            }
        );
        assert!(!child_waitable(pid).unwrap());

        drop(input);
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match child_waitable(pid) {
                Err(error) if error.raw_os_error() == Some(libc::ECHILD) => break,
                result => assert!(Instant::now() < deadline, "child not reaped: {result:?}"),
            }
            thread::sleep(Duration::from_millis(5));
        }
        stop.request().unwrap();
        worker.join().unwrap();
    });
}

#[test]
fn read_then_transport_error_still_lags_only_the_affected_client() {
    let home = tempfile::tempdir_in("/tmp").unwrap();
    let mut server = Server::open(Config::new(home.path())).unwrap();
    let (slow_id, mut slow) = add_session(
        &mut server,
        home.path(),
        uuid(1),
        "trap '' HUP; printf x; : >armed; exec /bin/sleep 30",
    );
    let (_, mut healthy) = add_session(
        &mut server,
        home.path(),
        uuid(2),
        "/bin/stty -echo; printf ready; IFS= read -r line; printf '%s' \"$line\"",
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    while !home.path().join("armed").exists() {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(5));
    }
    let s = server.sessions.get_mut(&uuid(1)).unwrap();
    s.ring.push(&vec![0; CAPACITY]).unwrap();
    // Only a forced drain (here, close) can now overwrite a full attachment.
    s.start_close(Instant::now());
    s.fail_after_read = true;
    // Keep this attachment's cursor at the head until a real PTY read
    // advances it: fill the kernel socket buffer before starting the loop.
    let remaining = fill_socket(&mut server.clients.get_mut(&slow_id).unwrap().socket);
    let stop = Stop::default();
    thread::scope(|scope| {
        let worker = scope.spawn(|| server.serve(Some(&stop)).unwrap());
        let _stop_on_failure = StopOnDrop(&stop);
        until(
            &mut healthy,
            |m| matches!(m, Message::Output { bytes, .. } if bytes.ends_with(b"ready")),
        );
        // Don't release the slow socket until the failed session is detached
        // and removed. A fresh list is a barrier through the real server loop.
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            send(&mut healthy, Request::List { request_id: 2 });
            let response = recv(&mut healthy);
            if matches!(&response, Message::Sessions { sessions, .. }
                if sessions.len() == 1 && sessions[0].uuid == uuid(2) && sessions[0].group_alive)
            {
                break;
            }
            assert!(Instant::now() < deadline, "{response:?}");
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(
            io::copy(
                &mut Read::by_ref(&mut slow).take(remaining),
                &mut io::sink()
            )
            .unwrap(),
            remaining
        );
        assert!(matches!(recv(&mut slow), Message::Spawned { .. }));
        assert_eq!(
            recv(&mut slow),
            Message::Lagged {
                uuid: uuid(1),
                at: 0
            }
        );
        send(
            &mut healthy,
            Request::Input {
                request_id: 3,
                uuid: uuid(2),
                bytes: b"survives\n".to_vec(),
            },
        );
        until(
            &mut healthy,
            |m| matches!(m, Message::Output { bytes, .. } if bytes.ends_with(b"survives")),
        );
        assert_eq!(
            recv(&mut healthy),
            Message::Exit {
                uuid: uuid(2),
                exit: Exit::Code(0)
            }
        );
        stop.request().unwrap();
        worker.join().unwrap();
    });
}

#[test]
fn backpressure_root_exit_while_paused_delivers_the_tail_before_exit() {
    let home = tempfile::tempdir_in("/tmp").unwrap();
    let mut config = Config::new(home.path());
    config.ring_capacity = MAX_DATA;
    let socket_path = config.socket_path().unwrap();
    let mut server = Server::open(config).unwrap();
    let uuid = uuid(1);
    let paused = (MAX_DATA / 2) as u64;
    let end = paused + 4;
    let script = format!(
        r#"
        /bin/stty -opost
        (
            trap '' HUP
            : >holder
            while [ ! -f release ]; do /bin/sleep .02; done
        ) &
        while [ ! -f holder ]; do /bin/sleep .02; done
        /bin/dd if=/dev/zero bs={paused} count=1 2>/dev/null || exit 2
        while [ ! -f finish ]; do /bin/sleep .02; done
        printf tail
        exit 7
    "#
    );
    // Darwin can wait for pending controlling-terminal output before it
    // delivers NOTE_EXIT for a session leader. Give this fixture its own
    // process group without making it a session leader, so the real
    // NOTE_EXIT arrives with the footer still pending in the PTY.
    let size = Size {
        cols: 80,
        rows: 24,
        cell_w: 8,
        cell_h: 16,
    };
    let argv = vec!["/bin/sh".into(), "-c".into(), script.into()];
    let command = SpawnCommand::prepare(&argv, home.path())
        .unwrap()
        .without_session_leadership();
    let pty = Pty::spawn(command, pty_size(size), &[]).unwrap();
    let id = server.allocate_id().unwrap();
    let mut session = Session::new(
        id,
        pty,
        size,
        &server.queue,
        server.close_grace,
        server.ring_capacity,
        &mut server.reap_only,
    )
    .unwrap();
    assert_eq!(session.pause_read_at(), paused);
    let (owner, mut client, mut peer) = client_pair(&mut server);
    let filled = fill_socket(&mut client.socket);
    client.attach(uuid, 0);
    session.owner = Some(owner);
    server.clients.insert(owner, client);
    server.session_ids.insert(id, uuid);
    server.sessions.insert(uuid, session);
    // Fill and pause the read window before permitting the child to write
    // its four-byte footer and exit. The owner still isn't reading.
    wait_for_pty_read_pause(&mut server, uuid);
    let mut observer = UnixStream::connect(socket_path).unwrap();
    observer
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let stop = Stop::default();
    thread::scope(|scope| {
        let worker = scope.spawn(|| server.serve(Some(&stop)).unwrap());
        let _stop_on_failure = StopOnDrop(&stop);
        send(
            &mut observer,
            Request::Hello {
                request_id: 1,
                protocol: protocol::VERSION,
                client_version: "test".into(),
            },
        );
        assert!(matches!(recv(&mut observer), Message::Hello { .. }));
        std::fs::write(home.path().join("finish"), []).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            send(&mut observer, Request::List { request_id: 2 });
            let reply = recv(&mut observer);
            if let Message::Sessions { sessions, .. } = &reply
                && sessions.len() == 1
                && sessions[0].exit == Some(Exit::Code(7))
            {
                assert!(sessions[0].group_alive, "holder must keep the slave open");
                assert_eq!((sessions[0].head, sessions[0].tail), (0, end));
                break;
            }
            assert!(
                Instant::now() < deadline,
                "root exit not recorded while paused: {reply:?}"
            );
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(
            io::copy(&mut Read::by_ref(&mut peer).take(filled), &mut io::sink()).unwrap(),
            filled
        );
        let mut output = Vec::new();
        loop {
            match recv(&mut peer) {
                Message::Output {
                    uuid: actual,
                    offset,
                    bytes,
                } => {
                    assert_eq!((actual, offset), (uuid, output.len() as u64));
                    output.extend(bytes);
                }
                Message::Exit {
                    uuid: actual,
                    exit: Exit::Code(7),
                } => {
                    assert_eq!(actual, uuid);
                    break;
                }
                other => panic!("unexpected {other:?}"),
            }
        }
        assert_eq!(output.len(), end as usize);
        assert!(output[..output.len() - 4].iter().all(|&b| b == 0));
        assert!(output.ends_with(b"tail"));
        std::fs::write(home.path().join("release"), []).unwrap();
        stop.request().unwrap();
        worker.join().unwrap();
    });
}

#[test]
fn controlling_terminal_exit_finishes_when_owner_reads_again() {
    controlling_terminal_exit_while_paused(false);
}

#[test]
fn controlling_terminal_exit_finishes_when_owner_disconnects() {
    controlling_terminal_exit_while_paused(true);
}

fn controlling_terminal_exit_while_paused(disconnect: bool) {
    let home = tempfile::tempdir_in("/tmp").unwrap();
    let mut config = Config::new(home.path());
    config.ring_capacity = MAX_DATA;
    let mut server = Server::open(config).unwrap();
    let uuid = uuid(1);
    let paused = MAX_DATA / 2;
    let script = format!(
        r#"
        : </dev/tty || exit 2
        /bin/dd if=/dev/zero bs={paused} count=1 2>/dev/null || exit 3
        while [[ ! -f finish ]]; do /bin/sleep .02; done
        printf tail
        exit 7
    "#,
    );
    let (owner, mut peer) = add_session_argv(
        &mut server,
        home.path(),
        uuid,
        &["/bin/zsh", "-f", "-c", &script],
    );
    let filled = fill_socket(&mut server.clients.get_mut(&owner).unwrap().socket);
    wait_for_pty_read_pause(&mut server, uuid);
    let pid = server.sessions[&uuid].pty.pid();
    let (observer_id, observer, mut observer_peer) = client_pair(&mut server);
    server.clients.insert(observer_id, observer);
    let mut snapshot = || {
        send(&mut observer_peer, Request::List { request_id: 2 });
        match recv(&mut observer_peer) {
            Message::Sessions {
                request_id: 2,
                mut sessions,
            } if sessions.len() == 1 => {
                let session = sessions.pop().unwrap();
                assert_eq!(session.uuid, uuid);
                session
            }
            other => panic!("unexpected session list: {other:?}"),
        }
    };

    let stop = Stop::default();
    thread::scope(|scope| {
        let worker = scope.spawn(|| server.serve(Some(&stop)).unwrap());
        let _stop_on_failure = StopOnDrop(&stop);
        std::fs::write(home.path().join("finish"), []).unwrap();
        // Darwin ps marks a process trying to exit with E. Wait for this
        // before releasing backpressure so the tail is still in the PTY.
        let deadline = Instant::now() + Duration::from_secs(10);
        let pid_arg = pid.to_string();
        loop {
            let status = Command::new("/bin/ps")
                .args(["-o", "stat=", "-p", &pid_arg])
                .output()
                .unwrap();
            if status.status.success() && status.stdout.contains(&b'E') {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "leader did not start exiting while paused"
            );
            thread::sleep(Duration::from_millis(10));
        }
        assert!(!child_waitable(pid).unwrap());
        let before = snapshot();
        assert_eq!((before.tail, before.exit), (paused as u64, None));

        if disconnect {
            drop(peer);
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                let after = snapshot();
                if after.exit == Some(Exit::Code(7)) {
                    assert_eq!(after.tail, (paused + 4) as u64);
                    break;
                }
                assert!(
                    Instant::now() < deadline,
                    "exit not recorded after disconnect: {after:?}"
                );
                thread::sleep(Duration::from_millis(5));
            }
        } else {
            assert_eq!(
                io::copy(&mut Read::by_ref(&mut peer).take(filled), &mut io::sink()).unwrap(),
                filled
            );
            assert_eq!(
                recv(&mut peer),
                Message::Spawned {
                    request_id: 1,
                    uuid,
                    pid
                }
            );
            let mut output = Vec::new();
            loop {
                match recv(&mut peer) {
                    Message::Output {
                        uuid: actual,
                        offset,
                        bytes,
                    } => {
                        assert_eq!((actual, offset), (uuid, output.len() as u64));
                        output.extend(bytes);
                    }
                    Message::Exit {
                        uuid: actual,
                        exit: Exit::Code(7),
                    } => {
                        assert_eq!(actual, uuid);
                        break;
                    }
                    other => panic!("unexpected after resuming reads: {other:?}"),
                }
            }
            assert_eq!(output.len(), paused + 4);
            assert!(output[..paused].iter().all(|&byte| byte == 0));
            assert_eq!(&output[paused..], b"tail");
        }
        stop.request().unwrap();
        worker.join().unwrap();
    });
}

#[test]
fn accept_reset_and_fd_exhaustion_preserve_sessions_without_spinning() {
    let home = tempfile::tempdir_in("/tmp").unwrap();
    let config = Config::new(home.path());
    let path = config.socket_path().unwrap();
    let log = path.with_file_name("anyoned.log");
    let mut server = Server::open(config).unwrap();
    server
        .accept_faults
        .extend([libc::ECONNRESET, libc::EMFILE, libc::EMFILE, libc::EMFILE]);
    let uuid = uuid(4);
    let (_, mut healthy) = add_session(
        &mut server,
        home.path(),
        uuid,
        "/bin/stty -echo; printf ready; IFS= read -r line; printf '%s' \"$line\"; exec /bin/sleep 30",
    );
    let mut pending = UnixStream::connect(&path).unwrap();
    pending
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    send(
        &mut pending,
        Request::Hello {
            request_id: 2,
            protocol: protocol::VERSION,
            client_version: String::new(),
        },
    );
    let stop = Stop::default();
    thread::scope(|scope| {
        let start = Instant::now();
        let worker = scope.spawn(|| {
            let cpu = thread_cpu();
            server.serve(Some(&stop)).unwrap();
            thread_cpu() - cpu
        });
        let _stop_on_failure = StopOnDrop(&stop);
        until(
            &mut healthy,
            |m| matches!(m, Message::Output { bytes, .. } if bytes.ends_with(b"ready")),
        );
        while !std::fs::read_to_string(&log)
            .unwrap()
            .contains("accept resources exhausted")
        {
            assert!(start.elapsed() < Duration::from_secs(10));
            thread::sleep(Duration::from_millis(5));
        }
        send(
            &mut healthy,
            Request::Input {
                request_id: 3,
                uuid,
                bytes: b"survives\n".to_vec(),
            },
        );
        until(
            &mut healthy,
            |m| matches!(m, Message::Output { bytes, .. } if bytes.ends_with(b"survives")),
        );
        assert!(matches!(
            recv(&mut pending),
            Message::Hello {
                request_id: 2,
                alive_sessions: 1,
                ..
            }
        ));
        let log = std::fs::read_to_string(&log).unwrap();
        assert_eq!(log.matches("accept resources exhausted").count(), 3);
        assert!(!log.contains("accept failed"));
        assert!(start.elapsed() >= 3 * ACCEPT_BACKOFF);
        stop.request().unwrap();
        let cpu = worker.join().unwrap();
        assert!(
            cpu < Duration::from_millis(90),
            "accept backoff used {cpu:?} CPU"
        );
    });
}

#[test]
fn closing_session_rejects_attach_and_preserves_the_final_stream() {
    let home = tempfile::tempdir_in("/tmp").unwrap();
    let mut config = Config::new(home.path());
    // The child must write its tail and wait for the test's sentinel, not
    // race the production escalation deadline.
    config.close_grace = Duration::from_secs(10);
    let mut server = Server::open(config).unwrap();
    let uuid = uuid(5);
    let (owner, mut peer) = add_session(
        &mut server,
        home.path(),
        uuid,
        r#"
        hup=0
        trap 'hup=1' HUP
        printf ready
        while [ "$hup" = 0 ]; do /bin/sleep .05; done 2>/dev/null
        printf tail
        while [ ! -f finish ]; do /bin/sleep .02; done
        exit 7
        "#,
    );
    let mut buf = [0; MAX_DATA];
    let deadline = Instant::now() + Duration::from_secs(10);
    while server.sessions[&uuid].ring.tail() < 5 {
        server.session(uuid).unwrap().read_ready = true;
        server.service_sessions(&mut buf, Instant::now());
        assert!(Instant::now() < deadline, "PTY did not become ready");
        thread::sleep(Duration::from_millis(5));
    }
    let mut attached = server.clients.remove(&owner).unwrap();
    attached
        .send(owner, &mut server.sessions, Instant::now())
        .unwrap();
    assert!(matches!(recv(&mut peer), Message::Spawned { .. }));
    assert_eq!(
        recv(&mut peer),
        Message::Output {
            uuid,
            offset: 0,
            bytes: b"ready".to_vec()
        }
    );
    server.request(
        owner,
        &mut attached,
        Request::Close {
            request_id: 2,
            uuid,
        },
    );
    server.clients.insert(owner, attached);

    let (socket, mut observer) = UnixStream::pair().unwrap();
    observer
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let other = server.allocate_id().unwrap();
    let mut client = Client::new(socket);
    client.handshake = Handshake::Compatible;
    let attach = |request_id| Request::Attach {
        request_id,
        uuid,
        from: 5,
    };
    assert!(server.sessions[&uuid].retire_at.is_none());
    assert_eq!(
        server.dispatch(other, &mut client, attach(3)).unwrap_err(),
        ErrorCode::NotRunning
    );

    // Read the tail into the ring without delivering it, then let the child
    // exit. Step the remaining phases without racing the linger wall clock.
    while server.sessions[&uuid].ring.tail() < 9 {
        server.session(uuid).unwrap().read_ready = true;
        server.service_sessions(&mut buf, Instant::now());
        assert!(Instant::now() < deadline, "PTY did not write its tail");
        thread::sleep(Duration::from_millis(5));
    }
    std::fs::write(home.path().join("finish"), []).unwrap();
    let now = loop {
        let now = Instant::now();
        server.session(uuid).unwrap().note_exit(now);
        server.service_sessions(&mut buf, now);
        if server.sessions[&uuid].retire_at.is_some() {
            break now;
        }
        assert!(now < deadline, "PTY did not finish closing");
        thread::sleep(Duration::from_millis(5));
    };
    assert!(server.retire_closed(now).is_some());
    server.request(other, &mut client, attach(4));
    server.request(other, &mut client, Request::List { request_id: 5 });
    client
        .send(other, &mut server.sessions, Instant::now())
        .unwrap();
    assert!(matches!(
        recv(&mut observer),
        Message::Error {
            request_id: 4,
            code: ErrorCode::NotRunning,
            ..
        }
    ));
    assert!(
        matches!(recv(&mut observer), Message::Sessions { request_id: 5, sessions }
        if sessions.len() == 1 && sessions[0].uuid == uuid && !sessions[0].group_alive)
    );
    assert_eq!(server.sessions[&uuid].owner, Some(owner));

    server
        .clients
        .get_mut(&owner)
        .unwrap()
        .send(owner, &mut server.sessions, Instant::now())
        .unwrap();
    assert!(server.retire_closed(now).is_none());
    assert!(!server.sessions.contains_key(&uuid));
    server
        .clients
        .get_mut(&owner)
        .unwrap()
        .send(owner, &mut server.sessions, Instant::now())
        .unwrap();
    assert_eq!(recv(&mut peer), Message::Ok { request_id: 2 });
    assert_eq!(
        recv(&mut peer),
        Message::Output {
            uuid,
            offset: 5,
            bytes: b"tail".to_vec()
        }
    );
    assert_eq!(
        recv(&mut peer),
        Message::Exit {
            uuid,
            exit: Exit::Code(7)
        }
    );
    assert_eq!(recv(&mut peer), Message::Detached { uuid });
}

#[test]
fn exhausting_kqueue_tokens_does_not_reuse_an_id() {
    let home = tempfile::tempdir_in("/tmp").unwrap();
    let mut server = Server::open(Config::new(home.path())).unwrap();
    server.next_id = usize::MAX - 1;
    assert_eq!(server.allocate_id().unwrap(), usize::MAX - 1);
    assert!(server.allocate_id().is_err());
    assert!(server.allocate_id().is_err());
}

#[test]
fn sender_can_detach_an_overwritten_cursor_without_the_driver_check() {
    let home = tempfile::tempdir_in("/tmp").unwrap();
    let mut server = Server::open(Config::new(home.path())).unwrap();
    let (id, mut peer) = add_session(&mut server, home.path(), uuid(3), "exec /bin/sleep 30");
    server
        .sessions
        .get_mut(&uuid(3))
        .unwrap()
        .ring
        .push(&vec![0; CAPACITY + 1])
        .unwrap();
    let client = server.clients.get_mut(&id).unwrap();
    client
        .send(id, &mut server.sessions, Instant::now())
        .unwrap();
    assert!(matches!(recv(&mut peer), Message::Spawned { .. }));
    assert_eq!(
        recv(&mut peer),
        Message::Lagged {
            uuid: uuid(3),
            at: 0
        }
    );
    assert!(client.cursors.is_empty());
    assert!(server.sessions.get(&uuid(3)).unwrap().owner.is_none());
}

#[test]
fn sender_keeps_the_leading_edge_and_batches_the_tail_per_session() {
    let home = tempfile::tempdir_in("/tmp").unwrap();
    let mut server = Server::open(Config::new(home.path())).unwrap();
    let (owner, mut peer) = add_session(&mut server, home.path(), uuid(1), "exec /bin/sleep 30");
    let (other, _) = add_session(&mut server, home.path(), uuid(2), "exec /bin/sleep 30");
    server.clients.get_mut(&other).unwrap().detach(uuid(2));
    let mut client = server.clients.remove(&owner).unwrap();
    client.attach(uuid(2), 0);
    server.session(uuid(2)).unwrap().owner = Some(owner);
    let start = Instant::now();
    server
        .session(uuid(1))
        .unwrap()
        .record_output(b"first", start)
        .unwrap();
    client.send(owner, &mut server.sessions, start).unwrap();
    assert!(matches!(recv(&mut peer), Message::Spawned { .. }));
    assert_eq!(
        recv(&mut peer),
        Message::Output {
            uuid: uuid(1),
            offset: 0,
            bytes: b"first".to_vec()
        }
    );

    let early = start + Duration::from_micros(100);
    server
        .session(uuid(1))
        .unwrap()
        .record_output(b"second", early)
        .unwrap();
    server
        .session(uuid(2))
        .unwrap()
        .record_output(b"echo", early)
        .unwrap();
    client.send(owner, &mut server.sessions, early).unwrap();
    assert_eq!(
        recv(&mut peer),
        Message::Output {
            uuid: uuid(2),
            offset: 0,
            bytes: b"echo".to_vec()
        }
    );
    let due = start + Duration::from_millis(1);
    assert_eq!(client.send_at(&server.sessions, early), Some(due));
    server
        .session(uuid(1))
        .unwrap()
        .record_output(b"third", early)
        .unwrap();
    client.send(owner, &mut server.sessions, due).unwrap();
    assert_eq!(
        recv(&mut peer),
        Message::Output {
            uuid: uuid(1),
            offset: 5,
            bytes: b"secondthird".to_vec()
        }
    );
    assert_eq!(client.send_at(&server.sessions, due), None);

    // The tail went out only 0.2 ms ago, but the PTY was quiet for 1.1 ms.
    let echo_at = start + Duration::from_micros(1200);
    server
        .session(uuid(1))
        .unwrap()
        .record_output(b"echo", echo_at)
        .unwrap();
    assert_eq!(client.send_at(&server.sessions, echo_at), Some(echo_at));
    client.send(owner, &mut server.sessions, echo_at).unwrap();
    assert_eq!(
        recv(&mut peer),
        Message::Output {
            uuid: uuid(1),
            offset: 16,
            bytes: b"echo".to_vec()
        }
    );
}

#[test]
fn sender_batches_descendant_output_after_delivering_root_exit() {
    let home = tempfile::tempdir_in("/tmp").unwrap();
    let mut server = Server::open(Config::new(home.path())).unwrap();
    let uuid = uuid(1);
    let (owner, mut peer) = add_session(&mut server, home.path(), uuid, "exec /bin/sleep 30");
    let mut client = server.clients.remove(&owner).unwrap();
    let start = Instant::now();
    server
        .session(uuid)
        .unwrap()
        .record_output(b"first", start)
        .unwrap();
    client.send(owner, &mut server.sessions, start).unwrap();
    assert!(matches!(recv(&mut peer), Message::Spawned { .. }));
    assert!(matches!(recv(&mut peer), Message::Output { .. }));

    let exit_at = start + Duration::from_micros(100);
    let s = server.session(uuid).unwrap();
    s.record_output(b"tail", exit_at).unwrap();
    s.exit = Some(Exit::Code(0));
    assert_eq!(client.send_at(&server.sessions, exit_at), Some(exit_at));
    client.send(owner, &mut server.sessions, exit_at).unwrap();
    assert!(matches!(recv(&mut peer), Message::Output { bytes, .. } if bytes == b"tail"));
    assert_eq!(
        recv(&mut peer),
        Message::Exit {
            uuid,
            exit: Exit::Code(0)
        }
    );

    let descendant_at = start + Duration::from_micros(200);
    server
        .session(uuid)
        .unwrap()
        .record_output(b"descendant", descendant_at)
        .unwrap();
    assert_eq!(
        client.send_at(&server.sessions, descendant_at),
        Some(exit_at + Duration::from_millis(1))
    );
    server.session(uuid).unwrap().start_close(descendant_at);
    assert_eq!(
        client.send_at(&server.sessions, descendant_at),
        Some(descendant_at)
    );
}

use crate::{close_fixture, process_load};

#[test]
fn close_timeout_delivers_tail_and_waitable_exit_before_detached() {
    let home = tempfile::tempdir_in("/tmp").unwrap();
    let listener = close_fixture::Listener::new(home.path());
    let mut server = Server::open(Config::new(home.path())).unwrap();
    let uuid = uuid(6);
    let script = close_fixture::script(
        r#"open my $slave, ">&=3" or die "slave: $!";
           $SIG{HUP} = "IGNORE"; print $bus "READY $$\n"; idle($bus);"#,
        r#"while [ ! -f finish ]; do /bin/sleep .01; done; printf tail; exit 7"#,
    );
    // Keep the slave open and avoid the controlling-terminal hangup that
    // otherwise discards unread output on Darwin when its leader exits.
    let argv = [
        "/bin/sh".into(),
        "-c".into(),
        format!("exec 3>&1\n{script}").into(),
    ];
    let command = SpawnCommand::prepare(&argv, home.path())
        .unwrap()
        .without_session_leadership();
    let size = Size {
        cols: 80,
        rows: 24,
        cell_w: 8,
        cell_h: 16,
    };
    let pty = Pty::spawn(command, pty_size(size), &[]).unwrap();
    let id = server.allocate_id().unwrap();
    let mut session = Session::new(
        id,
        pty,
        size,
        &server.queue,
        server.close_grace,
        server.ring_capacity,
        &mut server.reap_only,
    )
    .unwrap();
    let (owner, mut client, mut peer) = client_pair(&mut server);
    client.attach(uuid, 0);
    session.owner = Some(owner);
    server.clients.insert(owner, client);
    server.session_ids.insert(id, uuid);
    server.sessions.insert(uuid, session);
    let mut worker = listener.accept();
    worker.ready();
    let root = server.sessions[&uuid].pty.pid();
    std::fs::write(home.path().join("finish"), []).unwrap();
    let limit = Instant::now() + Duration::from_secs(3);
    while !crate::pty::child_waitable(root).unwrap() {
        assert!(Instant::now() < limit, "root did not become waitable");
        thread::sleep(Duration::from_millis(2));
    }

    let now = Instant::now();
    server.session(uuid).unwrap().expire_close(now);
    // No NOTE_EXIT has been serviced. At this point the root is waitable and
    // the same-group worker is still alive, so cleanup hits its deadline.
    server.service_sessions(&mut [0; MAX_DATA], now);
    assert!(server.sessions[&uuid].pty.cleanup_abandoned());
    assert_eq!(server.sessions[&uuid].exit, Some(Exit::Code(7)));
    let client = server.clients.get_mut(&owner).unwrap();
    client
        .send(owner, &mut server.sessions, Instant::now())
        .unwrap();
    assert_eq!(
        recv(&mut peer),
        Message::Output {
            uuid,
            offset: 0,
            bytes: b"tail".to_vec()
        }
    );
    assert_eq!(
        recv(&mut peer),
        Message::Exit {
            uuid,
            exit: Exit::Code(7)
        }
    );
    assert!(server.retire_closed(now).is_none());
    server
        .clients
        .get_mut(&owner)
        .unwrap()
        .send(owner, &mut server.sessions, Instant::now())
        .unwrap();
    assert_eq!(recv(&mut peer), Message::Detached { uuid });
    assert!(server.reap_only.is_empty());
}

#[test]
fn server_reaps_timed_out_child_even_after_stopping() {
    for stop_first in [false, true] {
        let home = tempfile::tempdir_in("/tmp").unwrap();
        let listener = close_fixture::Listener::new(home.path());
        let mut server = Server::open(Config::new(home.path())).unwrap();
        let id = uuid(7);
        let script = close_fixture::script(r#"print $bus "READY $$\n"; idle($bus);"#, "wait");
        let script = format!("trap '' HUP TERM\n{script}");
        let (_, mut peer) = add_session(&mut server, home.path(), id, &script);
        let mut worker = listener.accept();
        worker.ready();
        let root = server.sessions[&id].pty.pid();
        server.session(id).unwrap().expire_close(Instant::now());
        let stop = Stop::default();
        thread::scope(|scope| {
            let mut server_thread = Some(scope.spawn(|| server.serve(Some(&stop)).unwrap()));
            let _stop_on_failure = StopOnDrop(&stop);
            until(&mut peer, |message| {
                *message == Message::Detached { uuid: id }
            });
            if stop_first {
                stop.request().unwrap();
                server_thread.take().unwrap().join().unwrap();
            }
            assert!(!crate::pty::child_waitable(root).unwrap());
            drop(worker);
            let deadline = Instant::now() + Duration::from_secs(3);
            loop {
                match crate::pty::child_waitable(root) {
                    Err(error) if error.raw_os_error() == Some(libc::ECHILD) => break,
                    _ if Instant::now() >= deadline => {
                        // Clean up the fixture on failure only. The assertion
                        // requires the server or its reaper to have waited.
                        child_reaped(root);
                        panic!("root remained a child after close (stop first: {stop_first})");
                    }
                    _ => thread::sleep(Duration::from_millis(5)),
                }
            }
            if let Some(server_thread) = server_thread {
                stop.request().unwrap();
                server_thread.join().unwrap();
            }
        });
    }
}

#[test]
#[ignore = "release benchmark: active PTY service intervals during close scans"]
fn measure_concurrent_pty_service_during_streaming_close() {
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

    let _load = process_load::Load::reach(950);
    let home = tempfile::tempdir_in("/tmp").unwrap();
    let listener = close_fixture::Listener::new(home.path());
    let mut config = Config::new(home.path());
    config.close_grace = Duration::from_millis(50);
    let mut server = Server::open(config).unwrap();
    let target = uuid(1);
    let script = close_fixture::script(process_load::WORKER_TREE, "exec /usr/bin/yes closing");
    let script = format!("trap '' HUP TERM\n{script}");
    let (control_id, mut control) = add_session(&mut server, home.path(), target, &script);
    let mut worker = listener.accept();
    let pid = worker.ready();
    let active = uuid(2);
    let (_, mut stream) = add_session(&mut server, home.path(), active, "exec /usr/bin/yes active");
    // Keep draining the closing PTY even if its ring wraps, without delivery
    // or a Lagged event gating the completion measurement.
    server.clients.get_mut(&control_id).unwrap().detach(target);
    server.sessions.get_mut(&target).unwrap().owner = None;

    let measuring = AtomicBool::new(false);
    let samples = AtomicU64::new(0);
    let max_gap = AtomicU64::new(0);
    let counters = Arc::new((measuring, samples, max_gap));
    let io_counters = counters.clone();
    let target_reads = Arc::new(AtomicU64::new(0));
    let io_target_reads = target_reads.clone();
    let target_gate = counters.clone();
    server.sessions.get_mut(&target).unwrap().sample_read = Some(Box::new(move |_| {
        if target_gate.0.load(Ordering::Relaxed) {
            io_target_reads.fetch_add(1, Ordering::Relaxed);
        }
    }));
    let mut previous = None;
    server.sessions.get_mut(&active).unwrap().sample_read = Some(Box::new(move |now: Instant| {
        if io_counters.0.load(Ordering::Relaxed)
            && let Some(last) = previous
        {
            io_counters.1.fetch_add(1, Ordering::Relaxed);
            io_counters.2.fetch_max(
                now.duration_since(last).as_nanos() as u64,
                Ordering::Relaxed,
            );
        }
        previous = Some(now);
    }));

    let system = process_load::count();
    let stop = Stop::default();
    thread::scope(|scope| {
        let io = scope.spawn(|| server.serve(Some(&stop)).unwrap());
        let _stop_on_failure = StopOnDrop(&stop);
        until(&mut stream, |m| matches!(m, Message::Output { .. }));
        scope.spawn(move || {
            let _ = io::copy(&mut stream, &mut io::sink());
        });
        counters.0.store(true, Ordering::Relaxed);
        send(
            &mut control,
            Request::Close {
                request_id: 2,
                uuid: target,
            },
        );
        until(&mut control, |m| *m == Message::Ok { request_id: 2 });
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            send(&mut control, Request::List { request_id: 3 });
            if matches!(recv(&mut control), Message::Sessions { sessions, .. }
                if sessions.iter().all(|session| session.uuid != target))
            {
                break;
            }
            assert!(Instant::now() < deadline, "streaming target did not close");
            thread::sleep(Duration::from_millis(2));
        }
        counters.0.store(false, Ordering::Relaxed);
        // SAFETY: a zero signal only queries the recorded detached group.
        assert_eq!(unsafe { libc::kill(-pid, 0) }, -1);
        assert_eq!(io::Error::last_os_error().raw_os_error(), Some(libc::ESRCH));
        stop.request().unwrap();
        io.join().unwrap();
    });

    let samples = counters.1.load(Ordering::Relaxed);
    let closing_reads = target_reads.load(Ordering::Relaxed);
    assert!(samples > 10);
    assert!(closing_reads > 10);
    eprintln!(
        "{system} system processes, active PTY max read service gap {:?} across {samples} reads, closing PTY {closing_reads} reads",
        Duration::from_nanos(counters.2.load(Ordering::Relaxed))
    );
}

#[test]
fn conditional_release_rechecks_every_group_before_retiring_any_ring() {
    let home = tempfile::tempdir_in("/tmp").unwrap();
    let mut server = Server::open(Config::new(home.path())).unwrap();
    let (owner, mut client, mut peer) = client_pair(&mut server);
    let spare = uuid(1);
    let busy = uuid(2);
    let holder = r#"
        (trap '' HUP; : >ready; while [ ! -e finish ]; do /bin/sleep .02; done) &
        while [ ! -e ready ]; do /bin/sleep .02; done
        exit 7
    "#;
    for (id, script) in [(spare, "printf done"), (busy, holder)] {
        server.request(
            owner,
            &mut client,
            spawn_request(home.path(), id, &["/bin/sh", "-c", script]),
        );
    }
    server.clients.insert(owner, client);
    let stop = Stop::default();
    thread::scope(|scope| {
        let worker = scope.spawn(|| server.serve(Some(&stop)).unwrap());
        let _stop_on_failure = StopOnDrop(&stop);
        for _ in 0..2 {
            until(&mut peer, |message| matches!(message, Message::Exit { .. }));
        }
        let release = |peer: &mut UnixStream, request_id| {
            send(
                peer,
                Request::ReserveExited {
                    request_id,
                    uuids: vec![spare, busy],
                },
            );
            let Message::Sessions { sessions, .. } = until(
                peer,
                |message| matches!(message,Message::Sessions{request_id: id,..} if *id==request_id),
            ) else {
                unreachable!()
            };
            sessions
        };
        let retained = release(&mut peer, 3);
        assert_eq!(retained.len(), 2);
        assert!(
            retained
                .iter()
                .any(|s| s.uuid == spare && s.tail == 4 && !s.group_alive)
        );
        assert!(
            retained
                .iter()
                .any(|s| s.uuid == busy && s.exit == Some(Exit::Code(7)) && s.group_alive)
        );
        std::fs::write(home.path().join("finish"), []).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            send(&mut peer, Request::List { request_id: 4 });
            let Message::Sessions { sessions, .. } = recv(&mut peer) else {
                panic!("release must not detach a busy session")
            };
            assert_eq!(sessions.len(), 2);
            if sessions.iter().all(|s| !s.group_alive) {
                break;
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(10));
        }
        assert!(release(&mut peer, 5).is_empty());
        send(
            &mut peer,
            Request::ResolveExited {
                request_id: 6,
                reservation: 5,
                commit: false,
            },
        );
        assert!(matches!(recv(&mut peer), Message::Ok { request_id: 6 }));
        send(&mut peer, Request::List { request_id: 7 });
        assert!(matches!(recv(&mut peer), Message::Sessions{sessions,..} if sessions.len()==2));
        assert!(release(&mut peer, 8).is_empty());
        send(
            &mut peer,
            Request::ResolveExited {
                request_id: 9,
                reservation: 8,
                commit: true,
            },
        );
        assert!(matches!(recv(&mut peer), Message::Ok { request_id: 9 }));
        send(&mut peer, Request::List { request_id: 10 });
        assert!(matches!(recv(&mut peer), Message::Sessions{sessions,..} if sessions.is_empty()));
        stop.request().unwrap();
        worker.join().unwrap();
    });
}

#[test]
fn abandoning_a_reservation_releases_ownership_without_discarding_output() {
    let home = tempfile::tempdir_in("/tmp").unwrap();
    let mut server = Server::open(Config::new(home.path())).unwrap();
    let uuid = uuid(1);
    let (_, mut first) = add_session(&mut server, home.path(), uuid, "printf 'recover me'");
    let (second_id, second, mut next) = client_pair(&mut server);
    server.clients.insert(second_id, second);
    let stop = Stop::default();
    thread::scope(|scope| {
        let worker = scope.spawn(|| server.serve(Some(&stop)).unwrap());
        let _guard = StopOnDrop(&stop);
        until(&mut first, |msg| matches!(msg, Message::Exit { .. }));
        send(
            &mut first,
            Request::ReserveExited {
                request_id: 2,
                uuids: vec![uuid],
            },
        );
        assert!(matches!(recv(&mut first),Message::Sessions{sessions,..} if sessions.is_empty()));
        // A second connection cannot commit the reservation or displace it.
        send(
            &mut next,
            Request::ResolveExited {
                request_id: 3,
                reservation: 2,
                commit: true,
            },
        );
        assert!(matches!(recv(&mut next), Message::Ok { request_id: 3 }));
        let attach = || Request::Attach {
            request_id: 4,
            uuid,
            from: 0,
        };
        send(&mut next, attach());
        assert!(matches!(
            recv(&mut next),
            Message::Error {
                code: ErrorCode::Busy,
                ..
            }
        ));
        drop(first);
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            send(&mut next, attach());
            match recv(&mut next) {
                Message::Attached {
                    exit: Some(Exit::Code(0)),
                    ..
                } => break,
                Message::Error {
                    code: ErrorCode::Busy,
                    ..
                } if Instant::now() < deadline => thread::sleep(Duration::from_millis(5)),
                other => panic!("failed to reattach: {other:?}"),
            }
        }
        assert!(matches!(recv(&mut next),Message::Output{bytes,..} if bytes==b"recover me"));
        stop.request().unwrap();
        worker.join().unwrap();
    });
}

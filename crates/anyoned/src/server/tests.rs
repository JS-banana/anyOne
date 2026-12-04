use super::*;
use crate::{
    protocol::{Exit, Size},
    ring::CAPACITY,
};
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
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
    let (id, mut client, peer) = client_pair(server);
    server.request(
        id,
        &mut client,
        Request::Spawn {
            request_id: 1,
            uuid,
            argv: vec!["/bin/sh".into(), "-c".into(), script.into()],
            cwd: home.to_str().unwrap().into(),
            env: vec![],
            size: Size {
                cols: 80,
                rows: 24,
                cell_w: 8,
                cell_h: 16,
            },
        },
    );
    assert!(server.sessions.contains_key(&uuid));
    server.clients.insert(id, client);
    (id, peer)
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
    assert!(server.sessions[&uuid].read_can_resume(|| None));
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
    attached.send(owner, &mut server.sessions).unwrap();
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
    client.send(other, &mut server.sessions).unwrap();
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
        .send(owner, &mut server.sessions)
        .unwrap();
    assert!(server.retire_closed(now).is_none());
    assert!(!server.sessions.contains_key(&uuid));
    server
        .clients
        .get_mut(&owner)
        .unwrap()
        .send(owner, &mut server.sessions)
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
    client.send(id, &mut server.sessions).unwrap();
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

use crate::{close_fixture, process_load};

#[test]
#[ignore = "release benchmark: active PTY service intervals during close scans"]
fn measure_concurrent_pty_service_during_close() {
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

    let _load = process_load::Load::reach(950);
    let home = tempfile::tempdir_in("/tmp").unwrap();
    let listener = close_fixture::Listener::new(home.path());
    let mut config = Config::new(home.path());
    config.close_grace = Duration::from_millis(50);
    let mut server = Server::open(config).unwrap();
    let target = uuid(1);
    let script = close_fixture::script(process_load::WORKER_TREE, "wait");
    let (_, mut control) = add_session(&mut server, home.path(), target, &script);
    let mut worker = listener.accept();
    let pid = worker.ready();
    let active = uuid(2);
    let (_, mut stream) = add_session(&mut server, home.path(), active, "exec /usr/bin/yes active");

    let measuring = AtomicBool::new(false);
    let samples = AtomicU64::new(0);
    let max_gap = AtomicU64::new(0);
    let counters = Arc::new((measuring, samples, max_gap));
    let io_counters = counters.clone();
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
        until(&mut control, |m| *m == Message::Detached { uuid: target });
        counters.0.store(false, Ordering::Relaxed);
        // SAFETY: a zero signal only queries the recorded detached group.
        assert_eq!(unsafe { libc::kill(-pid, 0) }, -1);
        assert_eq!(io::Error::last_os_error().raw_os_error(), Some(libc::ESRCH));
        stop.request().unwrap();
        io.join().unwrap();
    });

    let samples = counters.1.load(Ordering::Relaxed);
    assert!(samples > 10);
    eprintln!(
        "{system} system processes, active PTY max read service gap {:?} across {samples} reads during close",
        Duration::from_nanos(counters.2.load(Ordering::Relaxed))
    );
}

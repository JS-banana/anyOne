mod bench;
mod frames;
mod redraw;
mod restore;

use super::{
    runtime::Summary,
    test_support::{Embedded, eventually, recv, send, temp},
    *,
};
use crate::vt::{
    AnyoneFrame, AnyoneRenderCell, AnyoneRenderResult, input::KeyEvent, pointer::MouseMode,
};
use anyoned::protocol::{self, Exit, MAX_DATA};
use std::{
    fs,
    io::{Read, Write},
    os::unix::net::{UnixListener, UnixStream},
    sync::mpsc::{self, Receiver},
    thread,
};

const SIZE: Size = Size {
    cols: 80,
    rows: 24,
    cell_w: 8,
    cell_h: 16,
};
fn test_uuid() -> Uuid {
    Uuid::new(*b"00000000-0000-4000-8000-000000000001").unwrap()
}
const WAIT: Duration = Duration::from_secs(5);

#[derive(Debug)]
enum Seen {
    Dirty(u64),
    Mouse(u64, MouseMode),
    Summary(u64, Box<Summary>),
    List(Result<Vec<protocol::Session>, Error>),
    Detached(u64),
    Incompatible,
    Failure,
}

fn events() -> (Box<Callback>, Receiver<Seen>) {
    let (send, recv) = mpsc::channel();
    let callback = move |id, event: Event<'_>| {
        let item = match event {
            Event::Dirty => Seen::Dirty(id),
            Event::MouseMode(mode) => Seen::Mouse(id, mode),
            Event::Summary(summary) => Seen::Summary(id, Box::new(summary.clone())),
            Event::Sessions(result) => Seen::List(result.map(<[_]>::to_vec)),
            Event::Detached => Seen::Detached(id),
            Event::DaemonIncompatible => Seen::Incompatible,
            Event::RuntimeFailed => Seen::Failure,
        };
        let _ = send.send(item);
    };
    (Box::new(callback), recv)
}

fn observe<T>(rx: &Receiver<Seen>, mut select: impl FnMut(Seen) -> Option<T>) -> T {
    let until = Instant::now() + WAIT;
    loop {
        let seen = rx
            .recv_timeout(until.saturating_duration_since(Instant::now()))
            .expect("expected runtime event");
        if let Some(value) = select(seen) {
            return value;
        }
    }
}

fn list(rt: &Runtime, rx: &Receiver<Seen>) -> Vec<protocol::Session> {
    rt.list_sessions().unwrap();
    observe(rx, |ev| match ev {
        Seen::List(list) => Some(list.unwrap()),
        _ => None,
    })
}

fn spawn(rt: &Runtime, home: &Path, argv: &[&str]) -> (u64, Uuid) {
    let spawned = rt
        .spawn(Spawn {
            cwd: home.into(),
            argv: argv.iter().map(|arg| (*arg).into()).collect(),
            size: SIZE,
        })
        .unwrap();
    (spawned.id, Uuid::new(spawned.uuid).unwrap())
}

fn shift_enter() -> KeyEvent {
    KeyEvent {
        action: 1,
        key_code: 0x24,
        modifiers: 1,
        text: String::new(),
        unmodified: String::new(),
        composing: false,
    }
}

fn screen_has(rt: &Runtime, id: u64, text: &str) {
    eventually(|| rt.screen_text(id).unwrap().contains(text));
}

fn file_is(path: &Path, bytes: &[u8]) {
    eventually(|| fs::read(path).is_ok_and(|data| data == bytes));
}

fn hello() -> Request {
    Request::Hello {
        request_id: 1,
        protocol: protocol::VERSION,
        client_version: "test".into(),
    }
}

fn observer(home: &Path) -> UnixStream {
    let mut peer = UnixStream::connect(home.join("run/anyoned.sock")).unwrap();
    peer.set_read_timeout(Some(WAIT)).unwrap();
    send(&mut peer, hello()).unwrap();
    assert!(matches!(
        recv(&mut peer).unwrap(),
        Message::Hello {
            protocol: protocol::VERSION,
            ..
        }
    ));
    peer
}

fn snapshot(peer: &mut UnixStream, uuid: Uuid) -> Option<protocol::Session> {
    send(peer, Request::List { request_id: 2 }).unwrap();
    let Message::Sessions { sessions, .. } = recv(peer).unwrap() else {
        panic!("expected list")
    };
    sessions.into_iter().find(|session| session.uuid == uuid)
}

#[test]
fn new_runtime_lists_and_restores_the_same_grid_and_modes() {
    let daemon = Embedded::new();
    let home = daemon.home.path();
    let (callback, rx) = events();
    let rt = daemon.runtime(callback);
    let (id, uuid) = spawn(
        &rt,
        home,
        &[
            "/bin/sh",
            "-c",
            r#"
        /bin/stty raw -echo
        printf 'primary\r\n\033[?1049h\033[>5u\033[?2004h\033[?1004h\033[?1003h\033[?1006h'
        printf 'alpha\r\nbeta\r\nlast line\033]2;two screens\007\033]7501;state=idle:app=test\007'
        exec /bin/cat >capture
    "#,
        ],
    );
    screen_has(&rt, id, "last line");
    let before = rt.screen_text(id).unwrap();
    let mouse_before = observe(&rx, |ev| match ev {
        Seen::Mouse(_, mode) => Some(mode),
        _ => None,
    });
    assert!(mouse_before.reporting && mouse_before.motion);
    drop(rt);

    let (callback, rx) = events();
    let rt = daemon.runtime(callback);
    let sessions = list(&rt, &rx);
    let [live] = &sessions[..] else {
        panic!("expected one live session: {sessions:?}")
    };
    assert_eq!(live.uuid, uuid);
    assert!(live.pid > 1 && live.group_alive && live.exit.is_none());
    assert!(live.head == 0 && live.tail > 0);
    assert_eq!(live.size, SIZE);

    let id = rt.attach(uuid, SIZE).unwrap();
    let summary = observe(&rx, |ev| match ev {
        Seen::Summary(session, summary) if session == id => Some(summary),
        _ => None,
    });
    assert_eq!(summary.title, "two screens");
    assert_eq!(summary.status.unwrap().state, 0);
    assert_eq!(rt.screen_text(id).unwrap(), before);
    {
        let terminal = rt.screen(id).unwrap();
        let mut terminal = terminal.lock().unwrap();
        assert!(terminal.alternate_screen());
        assert_eq!(terminal.mouse_mode(), mouse_before);
        assert_eq!(terminal.focus(true).unwrap(), b"\x1b[I");
        assert_eq!(
            terminal.paste(b"a", false).ok().unwrap(),
            b"\x1b[200~a\x1b[201~"
        );
    }
    rt.visible(id, true).unwrap();
    rt.key(id, shift_enter()).unwrap();
    rt.focus(id, true).unwrap();
    rt.paste(id, "word".into(), false).unwrap();
    rt.write(id, b"more").unwrap();
    file_is(
        &home.join("capture"),
        b"\x1b[13;2u\x1b[I\x1b[200~word\x1b[201~more",
    );
    rt.close(id).unwrap();
}

fn bind(home: &Path) -> UnixListener {
    fs::create_dir(home.join("run")).unwrap();
    let listener = UnixListener::bind(home.join("run/anyoned.sock")).unwrap();
    listener.set_nonblocking(true).unwrap();
    listener
}

fn accept(listener: &UnixListener) -> UnixStream {
    let mut stream = None;
    eventually(|| match listener.accept() {
        Ok((socket, _)) => {
            stream = Some(socket);
            true
        }
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => false,
        Err(error) => panic!("accept failed: {error}"),
    });
    let stream = stream.unwrap();
    stream.set_nonblocking(false).unwrap();
    stream.set_read_timeout(Some(WAIT)).unwrap();
    stream
}

fn request(peer: &mut UnixStream) -> Request {
    let mut prefix = [0; 4];
    peer.read_exact(&mut prefix).unwrap();
    let mut frame = vec![0; 4 + protocol::frame_len(prefix).unwrap()];
    frame[..4].copy_from_slice(&prefix);
    peer.read_exact(&mut frame[4..]).unwrap();
    Request::decode(&frame).unwrap()
}

fn respond(peer: &mut UnixStream, message: Message) {
    peer.write_all(&message.encode().unwrap()).unwrap();
}

#[test]
fn list_and_attach_never_start_a_daemon_even_with_a_stale_socket() {
    for stale in [false, true] {
        let home = temp();
        if stale {
            drop(bind(home.path()));
            // Exercise an actual refused connect, not a shutdown racing the
            // hello (which is intentionally reported as a transport failure).
            let socket = home.path().join("run/anyoned.sock");
            eventually(|| {
                UnixStream::connect(&socket)
                    .is_err_and(|error| error.kind() == io::ErrorKind::ConnectionRefused)
            });
        }
        let (callback, rx) = events();
        let rt = Runtime::start(
            callback,
            Some("/usr/bin/true".into()),
            Some(home.path().into()),
        )
        .unwrap();
        assert!(list(&rt, &rx).is_empty());
        assert_eq!(rt.attach(test_uuid(), SIZE), Err(Error::Unknown));
        assert!(rt.shared.inbox.lock().unwrap().sessions.is_empty());
        assert_eq!(home.path().join("run/anyoned.sock").exists(), stale);
        assert!(!home.path().join("run/anyoned.start.log").exists());
    }
}

#[test]
fn list_finishes_with_error_on_incompatible_hello_or_connection_loss() {
    for compatible in [false, true] {
        let home = temp();
        let listener = bind(home.path());
        let (callback, rx) = events();
        let rt = Runtime::start(
            callback,
            Some("/usr/bin/true".into()),
            Some(home.path().into()),
        )
        .unwrap();
        rt.list_sessions().unwrap();
        let mut peer = accept(&listener);
        assert!(matches!(
            request(&mut peer),
            Request::Hello { request_id: 1, .. }
        ));
        respond(
            &mut peer,
            Message::Hello {
                request_id: 1,
                protocol: protocol::VERSION + u32::from(!compatible),
                daemon_version: "test".into(),
                pid: 42,
                alive_sessions: 0,
            },
        );
        if compatible {
            assert!(matches!(request(&mut peer), Request::List { .. }));
            drop(peer);
            assert!(matches!(
                rx.recv_timeout(WAIT).unwrap(),
                Seen::List(Err(Error::System))
            ));
        } else {
            assert!(matches!(rx.recv_timeout(WAIT).unwrap(), Seen::Incompatible));
            assert!(matches!(
                rx.recv_timeout(WAIT).unwrap(),
                Seen::List(Err(Error::DaemonIncompatible))
            ));
            // Even an incompatible daemon with no live sessions is not replaced by list.
            assert_eq!(peer.read(&mut [0]).unwrap(), 0);
        }
        assert!(!home.path().join("run/anyoned.start.log").exists());
    }
}

#[test]
fn attach_from_runtime_callback_does_not_block() {
    let home = temp();
    let runtime_ref = Arc::new(std::sync::OnceLock::<std::sync::Weak<Runtime>>::new());
    let use_ref = Arc::clone(&runtime_ref);
    let (tx, rx) = mpsc::channel();
    let rt = Arc::new(
        Runtime::start(
            Box::new(move |_, event| {
                if matches!(event, Event::Sessions(Ok([]))) {
                    let runtime = use_ref.get().unwrap().upgrade().unwrap();
                    tx.send(runtime.attach(test_uuid(), SIZE)).unwrap();
                }
            }),
            None,
            Some(home.path().into()),
        )
        .unwrap(),
    );
    runtime_ref.set(Arc::downgrade(&rt)).unwrap();
    rt.list_sessions().unwrap();
    assert_eq!(rx.recv_timeout(WAIT).unwrap(), Err(Error::WouldBlock));
}

#[test]
fn empty_history_completes_without_waiting_for_output() {
    let daemon = Embedded::new();
    let home = daemon.home.path();
    let rt = daemon.runtime(Box::new(|_, _| {}));
    let (_, uuid) = spawn(&rt, home, &["/bin/sleep", "30"]);
    drop(rt);
    let (callback, rx) = events();
    let rt = daemon.runtime(callback);
    assert_eq!(list(&rt, &rx)[0].tail, 0);
    let id = rt.attach(uuid, SIZE).unwrap();
    assert!(
        matches!(rx.recv_timeout(WAIT).unwrap(), Seen::Mouse(session, mode) if session == id && mode == MouseMode::default())
    );
    assert!(
        matches!(rx.recv_timeout(WAIT).unwrap(), Seen::Summary(session, s) if session == id && s.exit.is_none())
    );
    assert!(
        matches!(
            rx.recv_timeout(Duration::from_millis(25)),
            Err(mpsc::RecvTimeoutError::Timeout)
        ),
        "hidden sessions must not wake the renderer"
    );
    rt.visible(id, true).unwrap();
    assert!(matches!(rx.recv_timeout(WAIT).unwrap(), Seen::Dirty(session) if session == id));
    rt.close(id).unwrap();
}

#[test]
fn exited_multi_round_history_publishes_only_latest_state_then_real_exit() {
    let daemon = Embedded::new();
    let home = daemon.home.path();
    let rt = daemon.runtime(Box::new(|_, _| {}));
    let (_, uuid) = spawn(
        &rt,
        home,
        &[
            "/bin/sh",
            "-c",
            r#"
        while [ ! -f go ]; do /bin/sleep .01; done
        printf '\033]7501;state=blocked:kind=permission:app=test\007\033]2;stale title\007'
        /bin/dd if=/dev/zero bs=65536 count=4 2>/dev/null || exit 2
        printf '\033c\033]7501;state=idle:app=test\007\033[?2026hcomplete screen'
        exit 7
    "#,
        ],
    );
    drop(rt);
    fs::write(home.join("go"), b"").unwrap();
    let mut peer = observer(home);
    eventually(|| {
        snapshot(&mut peer, uuid)
            .is_some_and(|s| s.exit == Some(Exit::Code(7)) && s.tail > 128 * 1024)
    });

    for target in [
        SIZE,
        Size {
            cols: 48,
            rows: 12,
            ..SIZE
        },
    ] {
        let (callback, rx) = events();
        let rt = daemon.runtime(callback);
        let id = rt.attach(uuid, target).unwrap();
        assert_eq!(rt.write(id, b"must not run"), Err(Error::NotRunning));
        assert_eq!(
            rt.paste(id, "not running".into(), false),
            Err(Error::NotRunning)
        );
        let next = || {
            observe(&rx, |ev| match ev {
                Seen::Summary(session, summary) if session == id => Some(summary),
                _ => None,
            })
        };
        let replayed = next();
        assert_eq!(replayed.status.unwrap().state, 0);
        assert_eq!(replayed.exit, None);
        assert_eq!(
            replayed.title, "",
            "RIS clears the actual VT title without an effect"
        );
        assert!(rt.screen_text(id).unwrap().starts_with("complete screen\n"));
        let exited = next();
        assert_eq!(exited.exit, Some(Exit::Code(7)));
        rt.reset_glyphs(64, 64);
        let mut frame = AnyoneFrame::default();
        let mut cells = [MaybeUninit::<AnyoneRenderCell>::uninit(); 80 * 24];
        assert_eq!(
            rt.render_frame(id, &mut cells, &mut frame),
            AnyoneRenderResult::AnyoneDrawn
        );
        assert_eq!((frame.cols, frame.rows), (target.cols, target.rows));
        // Rendering the first frame must not re-arm the historical hold. A
        // subsequent local selection needs to be visible without another byte.
        rt.select_all(id).unwrap();
        assert!(rt.selection_text(id).unwrap().contains("complete screen"));
        assert_eq!(
            rt.render_frame(id, &mut cells, &mut AnyoneFrame::default()),
            AnyoneRenderResult::AnyoneDrawn
        );
        assert_eq!(
            snapshot(&mut peer, uuid).unwrap().size,
            SIZE,
            "exited PTY was not resized"
        );
    }
}

#[test]
fn truncated_history_uses_restore_without_emitting_inband_size_reply() {
    let daemon = Embedded::with_ring_capacity(MAX_DATA);
    let home = daemon.home.path();
    let rt = daemon.runtime(Box::new(|_, _| {}));
    let (_, uuid) = spawn(
        &rt,
        home,
        &[
            "/bin/sh",
            "-c",
            r#"
        /bin/stty raw -echo
        while [ ! -f go ]; do /bin/sleep .01; done
        /bin/dd if=/dev/zero bs=65536 count=2 2>/dev/null || exit 2
        printf 'retained'
        exec /bin/cat >capture
    "#,
        ],
    );
    drop(rt);
    fs::write(home.join("go"), b"").unwrap();
    let mut peer = observer(home);
    eventually(|| {
        snapshot(&mut peer, uuid).is_some_and(|s| s.head > 0 && s.tail == 2 * MAX_DATA as u64 + 8)
    });
    send(
        &mut peer,
        Request::Restore {
            request_id: 3,
            uuid,
            at: 0,
            bytes: b"\x1b[?2048h\x1b]2;restored title\x07\x1b[?1004h".to_vec(),
        },
    )
    .unwrap();
    assert_eq!(recv(&mut peer).unwrap(), Message::Ok { request_id: 3 });

    let (callback, rx) = events();
    let rt = daemon.runtime(callback);
    let id = rt.attach(uuid, SIZE).unwrap();
    let s = observe(&rx, |ev| match ev {
        Seen::Summary(_, s) => Some(s),
        _ => None,
    });
    assert_eq!(s.title, "restored title");
    assert_eq!(s.dropped_replies, 0);
    assert!(rt.screen_text(id).unwrap().starts_with("retained"));
    rt.focus(id, true).unwrap();
    rt.write(id, b"end").unwrap();
    file_is(&home.join("capture"), b"\x1b[Iend");
    rt.close(id).unwrap();
}

#[test]
fn another_runtime_takes_attachment_without_closing_it_or_reporting_exit() {
    let daemon = Embedded::new();
    let home = daemon.home.path();
    let (callback, rx) = events();
    let old = daemon.runtime(callback);
    let (old_id, uuid) = spawn(
        &old,
        home,
        &[
            "/bin/sh",
            "-c",
            "/bin/stty raw -echo; printf ready; exec /bin/cat",
        ],
    );
    screen_has(&old, old_id, "ready");
    let other = daemon.runtime(Box::new(|_, _| {}));
    let new_id = other.attach(uuid, SIZE).unwrap();
    observe(&rx, |ev| match ev {
        Seen::Detached(id) if id == old_id => Some(()),
        Seen::Summary(_, s) => {
            assert!(s.exit.is_none() && !s.io_error);
            None
        }
        _ => None,
    });
    assert!(old.screen_text(old_id).unwrap().starts_with("ready"));
    assert_eq!(old.write(old_id, b"old"), Err(Error::NotRunning));
    assert_eq!(old.key(old_id, shift_enter()), Err(Error::NotRunning));
    assert_eq!(old.focus(old_id, true), Err(Error::NotRunning));
    assert_eq!(
        old.paste(old_id, "old".into(), false),
        Err(Error::NotRunning)
    );
    old.close(old_id).unwrap(); // Releases the old local handle without sending Close to anyoned.
    drop(old);
    other.write(new_id, b"new input").unwrap();
    screen_has(&other, new_id, "readynew input");
    other.close(new_id).unwrap();
}

#[test]
fn nonexistent_and_closing_attach_return_status_without_registering_sessions() {
    let daemon = Embedded::new();
    let home = daemon.home.path();
    let rt = daemon.runtime(Box::new(|_, _| {}));
    let (id, uuid) = spawn(
        &rt,
        home,
        &[
            "/bin/sh",
            "-c",
            "trap '' HUP TERM; printf ready; exec /bin/sleep 30",
        ],
    );
    screen_has(&rt, id, "ready");
    let mut peer = observer(home);
    send(
        &mut peer,
        Request::Close {
            request_id: 3,
            uuid,
        },
    )
    .unwrap();
    assert_eq!(recv(&mut peer).unwrap(), Message::Ok { request_id: 3 });
    let other = daemon.runtime(Box::new(|_, _| {}));
    assert_eq!(other.attach(test_uuid(), SIZE), Err(Error::Unknown));
    assert_eq!(other.attach(uuid, SIZE), Err(Error::NotRunning));
    assert!(other.shared.inbox.lock().unwrap().sessions.is_empty());
}

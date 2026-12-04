use super::{reconciliation::insert_missing, *};

#[test]
fn transient_list_error_retries_and_unblocks_existing_session_commands() {
    let temp = temp();
    let f = Fixture::new(temp.path());
    let uuid = insert_missing(&f.home, &f.project, "Live");
    let listener = bind(&f.home);
    let peer = thread::spawn(move || {
        let mut conn = accepted(listener, protocol::VERSION, 0);
        let Request::List { request_id } = request(&mut conn).unwrap() else {
            panic!("expected List")
        };
        let started = Instant::now();
        reply(
            &mut conn,
            Wire::Error {
                request_id,
                code: ErrorCode::System,
                message: String::new(),
            },
        );
        empty_list(&mut conn);
        assert!(started.elapsed() >= Duration::from_millis(250));
        assert!(request(&mut conn).is_none());
    });
    let mut client = f.open();
    client.wait(|e| matches!(e, Seen::Warning(Error::Runtime(RuntimeError::System))));
    client.snapshot(|s| session(s, uuid).is_some_and(|s| s.lifecycle == Lifecycle::Dormant));
    let close = client.workspace.close_session(uuid).unwrap();
    assert_eq!(client.result(close).unwrap(), Outcome::Done);
    assert!(row(&f.home, uuid).archived.is_some());
    drop(client);
    peer.join().unwrap();
}

#[test]
fn rejected_spawn_after_daemon_replacement_still_reconciles() {
    let temp = temp();
    let f = Fixture::new(temp.path());
    f.warm();
    let existing = insert_missing(&f.home, &f.project, "Live");
    let listener = bind(&f.home);
    let launch = listener.try_clone().unwrap();
    let path = f.home.join("run/anyoned.sock");
    let peer = thread::spawn(move || {
        // The client's replacement handshake waits for this test-owned PID.
        let mut old = Process::new("/bin/sleep")
            .arg("12")
            .env_clear()
            .spawn()
            .unwrap();
        let pid = old.id() as i32;
        let mut startup = accepted_pid(listener, protocol::VERSION + 1, 0, pid);
        assert!(request(&mut startup).is_none());
        let mut conn = accepted_pid(launch, protocol::VERSION + 1, 0, pid);
        let Request::Shutdown { request_id } = request(&mut conn).unwrap() else {
            panic!("expected Shutdown")
        };
        fs::remove_file(&path).unwrap();
        let compatible = UnixListener::bind(path).unwrap();
        reply(&mut conn, Wire::Ok { request_id });
        old.kill().unwrap();
        old.wait().unwrap();
        let mut conn = accepted(compatible, protocol::VERSION, 0);
        let Request::Spawn { request_id, .. } = request(&mut conn).unwrap() else {
            panic!("expected Spawn")
        };
        reply(
            &mut conn,
            Wire::Error {
                request_id,
                code: ErrorCode::InvalidArgument,
                message: String::new(),
            },
        );
        empty_list(&mut conn);
        assert!(request(&mut conn).is_none());
    });
    // The mock installs the replacement socket; this harmless executable
    // fills the launch slot without starting another daemon.
    let mut client =
        Client::open_with_daemon(&f.home, f.hydrate(None), Some("/usr/bin/true".into()));
    client.wait(|e| {
        matches!(
            e,
            Seen::Warning(Error::Runtime(RuntimeError::DaemonIncompatible))
        )
    });
    let (initial, ..) = client.snapshot(|s| session(s, existing).is_some());
    let project = session(&initial, existing).unwrap().project_id;
    let (create, uuid) = client
        .workspace
        .create_session(project, f.project.join("missing"), 1)
        .unwrap();
    assert!(matches!(
        client.result(create),
        Err(Error::Runtime(RuntimeError::Invalid))
    ));
    assert_eq!(row(&f.home, uuid).state, "Exited");
    client.snapshot(|s| session(s, existing).is_some_and(|s| s.lifecycle == Lifecycle::Dormant));
    drop(client);
    peer.join().unwrap();
}

#[test]
fn reconnect_focus_restores_visibility_without_another_set_visible() {
    let temp = temp();
    let f = Fixture::new(temp.path());
    f.warm();
    let listener = bind(&f.home);
    let reconnect = listener.try_clone().unwrap();
    let (drop_peer, disconnect) = mpsc::channel();
    let (listed, list_sent) = mpsc::channel();
    let peer = thread::spawn(move || {
        let mut conn = accepted(listener, protocol::VERSION, 0);
        empty_list(&mut conn);
        let Request::Spawn {
            request_id, uuid, ..
        } = request(&mut conn).unwrap()
        else {
            panic!("expected Spawn")
        };
        let session = live(uuid);
        reply(
            &mut conn,
            Wire::Spawned {
                request_id,
                uuid,
                pid: session.pid,
            },
        );
        disconnect.recv_timeout(WAIT).unwrap();
        drop(conn);
        let mut conn = accepted(reconnect, protocol::VERSION, 1);
        list(&mut conn, vec![session.clone()]);
        listed.send(()).unwrap();
        let mut attached = false;
        while let Some(req) = request(&mut conn) {
            match req {
                Request::Attach {
                    request_id,
                    uuid: target,
                    ..
                } => {
                    assert_eq!(target, uuid);
                    assert!(!attached);
                    attached = true;
                    reply(
                        &mut conn,
                        Wire::Attached {
                            request_id,
                            uuid,
                            pid: session.pid,
                            size: SIZE,
                            start: 0,
                            end: 0,
                            truncated: false,
                            restore: Vec::new(),
                            exit: None,
                        },
                    );
                    reply(
                        &mut conn,
                        Wire::Output {
                            uuid,
                            offset: 0,
                            bytes: b"reattached".to_vec(),
                        },
                    );
                }
                Request::List { request_id } => reply(
                    &mut conn,
                    Wire::Sessions {
                        request_id,
                        sessions: vec![session.clone()],
                    },
                ),
                Request::Restore { .. } => (),
                _ => panic!("unexpected request after reconnect"),
            }
        }
        assert!(attached);
    });
    let mut client = f.open();
    let project = client.project(&f.project);
    let uuid = client.launch(&f.project, project, 1);
    let show = client.workspace.set_visible(uuid, true).unwrap();
    client.result(show).unwrap();
    drop_peer.send(()).unwrap();
    list_sent.recv_timeout(WAIT).unwrap();
    client.snapshot(|s| {
        session(s, uuid)
            .is_some_and(|s| s.visible && s.core_id.is_none() && s.lifecycle == Lifecycle::Starting)
    });
    let focus = client.workspace.focus(uuid).unwrap();
    client.result(focus).unwrap();
    let (s, ..) = client.snapshot(|s| s.focused == Some(uuid));
    let id = session(&s, uuid).unwrap().core_id.unwrap();
    client.wait(|event| matches!(event, Seen::Dirty(core, _) if *core == id));
    eventually(|| {
        client
            .workspace
            .runtime()
            .screen_text(id)
            .is_ok_and(|s| s.contains("reattached"))
    });
    drop(client);
    peer.join().unwrap();
}

#[test]
fn rejected_attach_forgets_the_stale_ring_and_requests_a_list() {
    for (code, expected) in [
        (ErrorCode::UnknownSession, RuntimeError::Unknown),
        (ErrorCode::NotRunning, RuntimeError::NotRunning),
    ] {
        let temp = temp();
        let f = Fixture::new(temp.path());
        let uuid = insert_missing(&f.home, &f.project, "Exited");
        let listener = bind(&f.home);
        let (sent, listed) = mpsc::channel();
        let peer = thread::spawn(move || {
            let mut conn = accepted(listener, protocol::VERSION, 0);
            let mut exited = live(uuid);
            exited.exit = Some(Exit::Code(0));
            list(&mut conn, vec![exited]);
            let Request::Attach {
                request_id,
                uuid: target,
                ..
            } = request(&mut conn).unwrap()
            else {
                panic!("expected Attach")
            };
            assert_eq!(target, uuid);
            reply(
                &mut conn,
                Wire::Error {
                    request_id,
                    code,
                    message: String::new(),
                },
            );
            empty_list(&mut conn);
            sent.send(()).unwrap();
            assert!(request(&mut conn).is_none());
        });
        let mut client = f.open();
        let focus = client.workspace.focus(uuid).unwrap();
        assert!(matches!(client.result(focus), Err(Error::Runtime(error)) if error == expected));
        listed.recv_timeout(WAIT).unwrap();
        let focus = client.workspace.focus(uuid).unwrap();
        assert_eq!(client.result(focus).unwrap(), Outcome::Done);
        drop(client);
        peer.join().unwrap();
    }
}

fn live(uuid: Uuid) -> Remote {
    Remote {
        uuid,
        pid: std::process::id() as i32,
        size: SIZE,
        head: 0,
        tail: 0,
        exit: None,
        group_alive: true,
    }
}

#[test]
fn submitted_spawn_losing_reply_stays_starting_until_list_proves_the_outcome() {
    for exists in [true, false] {
        let temp = temp();
        let f = Fixture::new(temp.path());
        f.warm();
        let listener = bind(&f.home);
        let reconnect = listener.try_clone().unwrap();
        let (continue_list, after_check) = mpsc::channel();
        let peer = thread::spawn(move || {
            let mut conn = accepted(listener, protocol::VERSION, 0);
            empty_list(&mut conn);
            let Request::Spawn { uuid, .. } = request(&mut conn).unwrap() else {
                panic!("expected Spawn")
            };
            drop(conn);
            let mut conn = accepted(reconnect, protocol::VERSION, u32::from(exists));
            after_check.recv_timeout(WAIT).unwrap();
            list(&mut conn, exists.then(|| live(uuid)).into_iter().collect());
            assert!(request(&mut conn).is_none());
        });
        let mut client = f.open();
        let project = client.project(&f.project);
        let (command, uuid) = client
            .workspace
            .create_session(project, f.project.clone(), 1)
            .unwrap();
        assert!(matches!(client.result(command), Err(Error::SpawnUncertain)));
        let waiting = row(&f.home, uuid);
        assert_eq!(waiting.state, "Starting");
        assert!(waiting.error.is_none() && waiting.archived.is_none());
        continue_list.send(()).unwrap();
        let want = if exists {
            Lifecycle::Starting
        } else {
            Lifecycle::Exited
        };
        let (s, ..) = client.snapshot(|s| {
            session(s, uuid).is_some_and(|s| s.lifecycle == want && s.pid.is_some() == exists)
        });
        let record = row(&f.home, uuid);
        assert_eq!(record.state, want.as_str());
        assert_eq!(record.error.is_some(), !exists);
        assert_eq!(record.started.is_some(), exists);
        assert_eq!(record.pid, exists.then_some(std::process::id()));
        assert!(session(&s, uuid).unwrap().core_id.is_none());
        drop(client);
        peer.join().unwrap();
    }
}

#[test]
fn archived_close_intent_reissues_close_instead_of_reinserting() {
    let temp = temp();
    let f = Fixture::new(temp.path());
    f.warm();
    let uuid = insert_missing(&f.home, &f.project, "Live");
    {
        let (mut store, _) = store::Store::open_at(&f.home).unwrap();
        store
            .set_session_closing(model::uuid_text(&uuid), true)
            .unwrap();
        store.archive_session(model::uuid_text(&uuid), 11).unwrap();
    }
    let listener = bind(&f.home);
    let (closed, closes) = mpsc::channel();
    let peer = thread::spawn(move || {
        let mut conn = accepted(listener, protocol::VERSION, 1);
        for _ in 0..2 {
            list(&mut conn, vec![live(uuid)]);
            let Request::Close {
                uuid: target,
                request_id,
            } = request(&mut conn).unwrap()
            else {
                panic!("expected Close, not adoption")
            };
            assert_eq!(target, uuid);
            reply(&mut conn, Wire::Ok { request_id });
            closed.send(()).unwrap();
        }
        assert!(request(&mut conn).is_none());
    });
    let mut client = f.open();
    closes.recv_timeout(WAIT).unwrap();
    client.workspace.runtime().list_sessions().unwrap();
    closes.recv_timeout(WAIT).unwrap();
    let fence = client.workspace.set_app_active(true).unwrap();
    client.result(fence).unwrap();
    assert!(
        !client
            .queued
            .iter()
            .any(|event| matches!(event, Seen::Warning(_)))
    );
    assert_eq!(row(&f.home, uuid).archived, Some(11));
    drop(client);
    peer.join().unwrap();
}

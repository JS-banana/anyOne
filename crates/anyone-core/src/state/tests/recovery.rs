use super::{reconciliation::insert_missing, *};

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
            Lifecycle::Live
        } else {
            Lifecycle::Exited
        };
        let (s, ..) = client.snapshot(|s| session(s, uuid).is_some_and(|s| s.lifecycle == want));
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
    let uuid = insert_missing(&f.home, &f.project, Lifecycle::Live);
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

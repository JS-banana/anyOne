use super::super::tests::{remote_list, row};
use super::*;
use crate::test_support::{Embedded, eventually};
use anyoned::protocol::Exit;

const GRID: Size = Size {
    cols: 80,
    rows: 24,
    cell_w: 8,
    cell_h: 16,
};

fn model(daemon: &Embedded) -> State {
    let home = daemon.home.path().to_path_buf();
    let (mut store, _) = store::Store::open_at(&home).unwrap();
    let rows = store.load().unwrap();
    let runtime = Arc::new(daemon.runtime(Box::new(|_, _| {})));
    State::new(store, rows, runtime, Arc::default(), home, Arc::new(|_| {}))
}

#[test]
fn disappearing_orphan_cwd_retries_boundedly_then_closes_the_exit_ring() {
    let daemon = Embedded::new();
    let mut state = model(&daemon);
    let uuid = crate::test_support::uuid();
    let spawned = state
        .runtime
        .spawn_resolved(
            uuid,
            crate::agents::LaunchSpec {
                argv: vec![
                    "/bin/sh".into(),
                    "-c".into(),
                    "until [ -e finish ]; do /bin/sleep .01; done".into(),
                ],
                cwd: state.home.clone(),
                env: Vec::new(),
                ignored_env: Vec::new(),
            },
            GRID,
            Default::default(),
        )
        .unwrap();
    let remotes = || super::super::tests::remote_list(daemon.home.path());
    let remote = remotes().pop().unwrap();
    assert_eq!(remote.pid, spawned.pid);
    for nth in 0..=ORPHAN_RECHECKS {
        assert!(
            matches!(state.prepare_adoption(remote.clone(), |_| Ok(None)), Err(Error::AdoptionUnavailable(id)) if id == uuid)
        );
        assert_eq!(state.inventory.due.take().is_some(), nth < ORPHAN_RECHECKS);
    }
    std::fs::write(state.home.join("finish"), b"").unwrap();
    eventually(|| {
        remotes()
            .iter()
            .any(|remote| remote.exit == Some(Exit::Code(0)))
    });
    state.reconcile(remotes()).unwrap();
    eventually(|| remotes().is_empty());
    assert!(!state.inventory.orphan_rechecks.contains_key(&uuid));
    assert!(state.sessions.is_empty());
}

#[test]
fn changed_pid_start_time_rejects_a_stale_adoption_job() {
    let daemon = Embedded::new();
    let mut state = model(&daemon);
    let uuid = crate::test_support::uuid();
    let pid = std::process::id() as i32;
    let observed = observe::start_time(pid).unwrap().unwrap();
    let cwd = state.home.clone();
    let remote = RemoteSession {
        uuid,
        pid,
        size: GRID,
        head: 0,
        tail: 0,
        exit: None,
        group_alive: true,
    };
    state.inventory.adopting.insert(uuid);
    state.adopt_resolved(
        remote,
        observed - 1,
        cwd.clone(),
        AgentKind::Shell,
        Ok(git::ProjectIdentity {
            key: cwd.clone(),
            name: "not adopted".into(),
            root_path: cwd,
            git_common_dir: None,
            worktree: None,
            branch: None,
        }),
    );
    let saved = state.store.load().unwrap();
    assert!(saved.projects.is_empty() && saved.sessions.is_empty());
    assert!(state.inventory.due.is_some());
}

#[test]
fn successful_connection_advances_a_saturated_list_deadline_without_resetting_backoff() {
    let daemon = Embedded::new();
    let mut state = model(&daemon);
    for _ in 0..8 {
        state.listed(Err(RuntimeError::System));
    }
    let last = state.inventory.due.unwrap();
    assert!(last.saturating_duration_since(Instant::now()) > Duration::from_secs(4));
    state.schedule_list();
    assert_eq!(state.inventory.due, Some(last));
    let before = Instant::now();
    state.connected_for_spawn();
    let sooner = state.inventory.due.unwrap();
    assert!(sooner >= before + LIST_DELAY && sooner <= Instant::now() + LIST_DELAY);
    assert_eq!(state.inventory.retry_delay, MAX_LIST_DELAY);
    state.connected_for_spawn();
    assert_eq!(state.inventory.due, Some(sooner));
    state.listed(Err(RuntimeError::System));
    assert!(state.inventory.due.unwrap() > sooner);
}

#[test]
fn notification_can_land_on_a_retained_screen_when_the_process_exits_during_attach() {
    let daemon = Embedded::new();
    let mut state = model(&daemon);
    let project = crate::test_support::project(&mut state.store, &state.home, "live", "Live");
    let uuid = crate::test_support::uuid();
    let row = insert_session(
        &mut state.store,
        uuid,
        project,
        &state.home,
        store::SessionLaunch::Profile(5),
        Lifecycle::Starting,
        None,
    )
    .unwrap();
    state.sessions.push(Session::new(uuid, row));
    let mut remote = RemoteSession {
        uuid,
        pid: std::process::id() as i32,
        size: GRID,
        head: 0,
        tail: 0,
        exit: None,
        group_alive: true,
    };
    state.listed(Ok(vec![remote.clone()]));
    let target = NotificationTarget {
        uuid,
        run_us: state.sessions[0].run_us(),
        subcall: None,
    };
    // Another session may have kept the only attach slot busy for longer
    // than the exit confirmation budget while making normal replay progress.
    state.visit_notification(9, target, Instant::now() - Duration::from_secs(8));
    state.tick_attach(true);
    // Simulate callbacks in order. The exit watch fires before the daemon
    // delivers the retained VT. No stale database row may be focused here.
    state.remote_event(io::RemoteEvent::ProcessEnded(uuid));
    state.attach_result(1, Ok(7));
    state.tick_attach(true);
    assert_eq!(state.sessions[0].core_id, Some(7));
    assert!(state.focused.is_none());
    remote.exit = Some(Exit::Code(0));
    remote.group_alive = false;
    state.listed(Ok(vec![remote]));
    state.tick_attach(true);
    assert_eq!(state.sessions[0].finished_run(), Some(target.run_us));
    assert_eq!(state.focused, Some(uuid));
}

#[test]
fn closing_inventory_backoff_survives_occupied_uuid_errors_and_disconnect() {
    let daemon = Embedded::new();
    let mut state = model(&daemon);
    let home = state.home.clone();
    let uuid = crate::test_support::uuid();
    let project = crate::test_support::project(&mut state.store, &home, "closing", "Closing");
    let saved = insert_session(
        &mut state.store,
        uuid,
        project,
        &home,
        store::SessionLaunch::Profile(5),
        Lifecycle::Dormant,
        None,
    )
    .unwrap();
    state.sessions.push(Session::new(uuid, saved));
    state.inventory.known = true;
    state.command(1, Action::CloseSession(uuid));
    let deadline = |state: &State, expected: Duration| {
        let due = state.list_deadline().unwrap();
        let remaining = due.saturating_duration_since(Instant::now());
        assert!(
            (expected - Duration::from_millis(100)..=expected).contains(&remaining),
            "{remaining:?}"
        );
        due
    };
    deadline(&state, Duration::from_millis(250));
    let retained = RemoteSession {
        uuid,
        pid: std::process::id() as i32,
        size: GRID,
        head: 0,
        tail: 0,
        exit: Some(Exit::Code(0)),
        group_alive: false,
    };
    state.listed(Ok(vec![retained.clone()]));
    deadline(&state, Duration::from_millis(500));
    state.listed(Err(RuntimeError::System));
    let ordinary = deadline(&state, Duration::from_millis(250));
    assert_eq!(state.inventory.due.take(), Some(ordinary));
    let one_second = deadline(&state, Duration::from_secs(1));
    state.remote_event(io::RemoteEvent::Disconnected);
    let disconnected = deadline(&state, Duration::from_millis(250));
    assert_eq!(state.inventory.due.take(), Some(disconnected));
    assert_eq!(state.list_deadline(), Some(one_second));
    for wait in [2, 4, 5, 5] {
        state.listed(Ok(vec![retained.clone()]));
        deadline(&state, Duration::from_secs(wait));
        assert!(row(&home, uuid).archived.is_none());
    }
    state.listed(Ok(vec![]));
    state.tick_transcripts(Instant::now());
    assert!(state.list_deadline().is_none());
    assert!(row(&home, uuid).archived.is_some());
}

#[test]
fn closing_an_uncertain_spawn_waits_for_inventory_before_archiving() {
    let daemon = Embedded::new();
    let mut state = model(&daemon);
    let project =
        crate::test_support::project(&mut state.store, &state.home, "uncertain", "Uncertain");
    for exists in [false, true] {
        let uuid = crate::test_support::uuid();
        let mut record = insert_session(
            &mut state.store,
            uuid,
            project,
            &state.home,
            store::SessionLaunch::Profile(1),
            Lifecycle::Starting,
            None,
        )
        .unwrap();
        state.store.mark_spawn_uncertain(&record.id).unwrap();
        record.spawn_uncertain = true;
        state.sessions.push(Session::new(uuid, record));
        state.inventory.known = false;
        let local = if exists {
            Some(
                state
                    .runtime
                    .spawn_resolved(
                        uuid,
                        crate::agents::LaunchSpec {
                            argv: vec!["/bin/sleep".into(), "30".into()],
                            cwd: state.home.clone(),
                            env: Vec::new(),
                            ignored_env: Vec::new(),
                        },
                        GRID,
                        Default::default(),
                    )
                    .unwrap()
                    .id,
            )
        } else {
            None
        };
        state.command(1, Action::CloseSession(uuid));
        let pending = row(&state.home, uuid);
        assert!(pending.closing && pending.archived.is_none());
        assert_eq!(pending.state, "Starting");
        let remotes = remote_list(&state.home);
        assert_eq!(
            remotes
                .iter()
                .any(|remote| remote.uuid == uuid && remote.exit.is_none()),
            exists
        );
        state.sessions.last_mut().unwrap().core_id = local;
        state.listed(Ok(remotes));
        if exists {
            eventually(|| {
                remote_list(&state.home)
                    .iter()
                    .all(|remote| remote.uuid != uuid || remote.exit.is_some())
            });
            let listed = remote_list(&state.home);
            if listed.iter().any(|remote| remote.uuid == uuid) {
                state.listed(Ok(listed));
                assert!(row(&state.home, uuid).archived.is_none());
            }
            eventually(|| {
                remote_list(&state.home)
                    .iter()
                    .all(|remote| remote.uuid != uuid)
            });
            state.listed(Ok(remote_list(&state.home)));
        }
        state.tick_transcripts(Instant::now());
        let archived = row(&state.home, uuid);
        assert!(archived.archived.is_some());
        if !exists {
            assert_eq!(archived.state, "Exited");
            assert!(
                archived
                    .error
                    .as_deref()
                    .is_some_and(|text| text.contains("守护进程未找到"))
            );
        }
    }
}

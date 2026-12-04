use super::*;
use crate::io::test_support::{Embedded, eventually};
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
    let uuid = io::new_uuid().unwrap();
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
    state.reconcile(remotes());
    eventually(|| remotes().is_empty());
    assert!(!state.inventory.orphan_rechecks.contains_key(&uuid));
    assert!(state.sessions.is_empty());
}

#[test]
fn changed_pid_start_time_rejects_a_stale_adoption_job() {
    let daemon = Embedded::new();
    let mut state = model(&daemon);
    let uuid = io::new_uuid().unwrap();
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
            branch: None,
        }),
    );
    let saved = state.store.load().unwrap();
    assert!(saved.projects.is_empty() && saved.sessions.is_empty());
    assert!(state.inventory.due.is_some());
}

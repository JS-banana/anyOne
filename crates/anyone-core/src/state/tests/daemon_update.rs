use super::*;
use crate::{
    io::{DaemonProcess, test_support::RealDaemon},
    observe::{OldProcess, confirm_old_process, start_time},
};

fn copies(daemon: &RealDaemon) -> (PathBuf, PathBuf) {
    fs::set_permissions(daemon.home(), fs::Permissions::from_mode(0o700)).unwrap();
    let old = daemon.home().join("old");
    let new = daemon.home().join("new");
    fs::copy(daemon.executable(), &old).unwrap();
    fs::copy(daemon.executable(), &new).unwrap();
    assert_ne!(old.metadata().unwrap().ino(), new.metadata().unwrap().ino());
    (old, new)
}

fn running(pid: i32) -> i64 {
    start_time(pid).unwrap().unwrap()
}

fn restart(client: &Client, snapshot: &WorkspaceSnapshot) -> CommandId {
    assert!(snapshot.daemon_outdated && snapshot.daemon_alive_sessions_valid);
    client
        .workspace
        .restart_daemon(snapshot.daemon_generation, snapshot.daemon_alive_sessions)
        .unwrap()
}

fn start_old_with_sleep(daemon: &RealDaemon, old: PathBuf) -> (Uuid, DaemonProcess, (i32, i64)) {
    let home = daemon.home();
    let uuid = reconciliation::insert_missing(home, home, "Starting");
    let old_runtime = Runtime::start(Box::new(|_, _| {}), Some(old), Some(home.into())).unwrap();
    let sleep = old_runtime
        .spawn_resolved(
            uuid,
            crate::agents::LaunchSpec {
                argv: vec!["/bin/sleep".into(), "600".into()],
                cwd: home.into(),
                env: Vec::new(),
                ignored_env: Vec::new(),
            },
            SIZE,
            Default::default(),
        )
        .unwrap();
    (uuid, daemon.process(), (sleep.pid, running(sleep.pid)))
}

#[test]
fn audit_token_signals_only_its_live_daemon_instance() {
    let daemon = RealDaemon::new();
    let (old, _) = copies(&daemon);
    let (_, old, _) = start_old_with_sleep(&daemon, old);
    old.signal(libc::SIGTERM).unwrap();
    eventually(|| confirm_old_process(old.pid, old.started_at).unwrap() == OldProcess::Gone);
    assert_eq!(
        old.signal(libc::SIGTERM).unwrap_err().raw_os_error(),
        Some(libc::ESRCH)
    );
}

#[test]
fn confirmed_update_disconnects_before_stopping_sessions_and_reconciles_to_dormant() {
    let daemon = RealDaemon::new();
    let home = daemon.home();
    let (old, new) = copies(&daemon);
    let (uuid, old, (sleep_pid, sleep_started)) = start_old_with_sleep(&daemon, old);

    let mut client = Client::open_inner(home, None, Some(new));
    let (snapshot, ..) = client
        .snapshot(|s| s.daemon_outdated && session(s, uuid).is_some_and(|s| s.core_id.is_some()));
    assert_eq!(snapshot.daemon_alive_sessions, 1);
    assert!(!snapshot.daemon_updating);
    assert_eq!(daemon.pid(), old.pid);
    assert_eq!(running(sleep_pid), sleep_started);

    let restart = restart(&client, &snapshot);
    let generation = snapshot.daemon_generation;
    client.snapshot(|s| s.daemon_updating);
    client.wait(|seen| matches!(seen, Seen::DaemonDisconnected));
    assert_eq!(client.result(restart).unwrap(), Outcome::Done);
    let (snapshot, ..) = client.snapshot(|s| {
        !s.daemon_updating
            && !s.daemon_outdated
            && session(s, uuid).is_some_and(|s| s.lifecycle == Lifecycle::Dormant)
    });
    let dormant = session(&snapshot, uuid).unwrap();
    assert!(dormant.core_id.is_none());
    assert_eq!(
        (dormant.last_exit_code, dormant.last_exit_signal),
        (None, None)
    );
    assert_eq!(row(home, uuid).state, "Dormant");
    assert_eq!(
        confirm_old_process(old.pid, old.started_at).unwrap(),
        OldProcess::Gone
    );
    assert_eq!(
        confirm_old_process(sleep_pid, sleep_started).unwrap(),
        OldProcess::Gone
    );
    assert_ne!(daemon.pid(), old.pid);
    assert!(remote_list(home).is_empty());
    client.workspace.runtime().io_barrier().unwrap();
    assert!(
        client
            .queued
            .iter()
            .chain(&client.events.try_iter().collect::<Vec<_>>())
            .all(|event| !matches!(event, Seen::TerminalExit | Seen::Notification(..)))
    );
    let already_updated = client.workspace.restart_daemon(generation, 1).unwrap();
    assert!(matches!(
        client.result(already_updated),
        Err(Error::Runtime(RuntimeError::DaemonChanged))
    ));
}

struct PausedDaemon(DaemonProcess);

impl Drop for PausedDaemon {
    fn drop(&mut self) {
        let _ = self.0.signal(libc::SIGCONT);
    }
}

#[test]
fn timed_out_daemon_can_be_retried_after_its_verified_process_exits() {
    let daemon = RealDaemon::new();
    let home = daemon.home();
    let (old, new) = copies(&daemon);
    let (uuid, old, _) = start_old_with_sleep(&daemon, old);
    let paused = PausedDaemon(old);
    let mut client = Client::observing(home, None, Some(new), move |event| {
        if matches!(event, Event::DaemonDisconnected) {
            let _ = old.signal(libc::SIGSTOP);
        }
    });
    let (snapshot, ..) = client.snapshot(|s| s.daemon_outdated && s.daemon_alive_sessions == 1);
    let project = session(&snapshot, uuid).unwrap().project_id;
    assert_eq!(running(old.pid), old.started_at);
    let restart = restart(&client, &snapshot);
    client.snapshot(|s| s.daemon_updating);
    client.wait(|event| matches!(event, Seen::DaemonDisconnected));
    assert!(matches!(
        client
            .workspace
            .restart_daemon(snapshot.daemon_generation, 1),
        Err(Error::DaemonUpdating)
    ));
    assert!(matches!(
        client.workspace.create_session(project, home.into(), 1),
        Err(Error::DaemonUpdating)
    ));
    assert!(matches!(
        client.workspace.confirm_recovery(uuid),
        Err(Error::DaemonUpdating)
    ));
    for target in [Some(uuid), None] {
        assert!(matches!(
            client.workspace.reopen_session(target),
            Err(Error::DaemonUpdating)
        ));
    }
    let result = client.wait_for(
        Duration::from_secs(18),
        |event| matches!(event, Seen::Command(request, _) if *request == restart),
    );
    assert!(matches!(
        result,
        Seen::Command(_, Err(Error::DaemonRestartTimedOut))
    ));
    let (retry, ..) = client.snapshot(|s| s.daemon_outdated && !s.daemon_updating);
    assert_eq!(running(old.pid), old.started_at);
    let still_running = client
        .workspace
        .restart_daemon(retry.daemon_generation, retry.daemon_alive_sessions)
        .unwrap();
    assert!(matches!(
        client.result(still_running),
        Err(Error::DaemonRestartTimedOut)
    ));
    drop(paused);
    eventually(|| confirm_old_process(old.pid, old.started_at).unwrap() == OldProcess::Gone);
    let request = client
        .workspace
        .restart_daemon(retry.daemon_generation, retry.daemon_alive_sessions)
        .unwrap();
    assert_eq!(client.result(request).unwrap(), Outcome::Done);
    assert_ne!(daemon.pid(), old.pid);
    client.snapshot(|s| {
        !s.daemon_outdated && session(s, uuid).is_some_and(|s| s.lifecycle == Lifecycle::Dormant)
    });
}

fn start_idle_daemon(daemon: &RealDaemon, executable: PathBuf) -> DaemonProcess {
    let home = daemon.home();
    let (send, received) = mpsc::channel();
    let old_runtime = Runtime::start(
        Box::new(move |_, event| {
            if let IoEvent::Sessions(result) = event {
                send.send(result.map(<[_]>::len)).unwrap();
            }
        }),
        Some(executable),
        Some(home.into()),
    )
    .unwrap();
    old_runtime.list_restarted_daemon().unwrap();
    assert_eq!(received.recv_timeout(WAIT).unwrap(), Ok(0));
    daemon.process()
}

#[test]
fn opening_workspace_automatically_replaces_an_idle_outdated_daemon() {
    let daemon = RealDaemon::new();
    let home = daemon.home();
    let (old, new) = copies(&daemon);
    let old = start_idle_daemon(&daemon, old);

    let mut client = Client::open_inner(home, None, Some(new));
    client.snapshot(|s| !s.daemon_updating && !s.daemon_outdated);
    assert_eq!(
        confirm_old_process(old.pid, old.started_at).unwrap(),
        OldProcess::Gone
    );
    assert_ne!(daemon.pid(), old.pid);
    assert!(remote_list(home).is_empty());
}

#[test]
fn failed_idle_replacement_offers_a_launch_only_retry() {
    let daemon = RealDaemon::new();
    let home = daemon.home();
    let (old, new) = copies(&daemon);
    let old = start_idle_daemon(&daemon, old);
    fs::remove_file(&new).unwrap();
    script(&new, "exit 42");

    let mut client = Client::open_inner(home, None, Some(new.clone()));
    let (retry, ..) = client.snapshot(|s| s.daemon_outdated && s.daemon_alive_sessions_valid);
    assert_eq!(retry.daemon_alive_sessions, 0);
    assert_eq!(
        confirm_old_process(old.pid, old.started_at).unwrap(),
        OldProcess::Gone
    );
    assert!(!home.join("run/anyoned.sock").exists());

    fs::remove_file(&new).unwrap();
    fs::copy(daemon.executable(), &new).unwrap();
    let request = restart(&client, &retry);
    assert_eq!(client.result(request).unwrap(), Outcome::Done);
    assert_ne!(daemon.pid(), old.pid);
    client.snapshot(|s| !s.daemon_outdated && !s.daemon_updating);
}

#[test]
fn unavailable_replacement_keeps_an_idle_old_daemon_running() {
    let daemon = RealDaemon::new();
    let home = daemon.home();
    let (old, new) = copies(&daemon);
    let (uuid, process, _) = start_old_with_sleep(&daemon, old);
    let runtime = Runtime::start(Box::new(|_, _| {}), None, Some(home.into())).unwrap();
    runtime.close_remote(uuid, None).unwrap();
    eventually(|| remote_list(home).is_empty());

    fs::remove_file(&new).unwrap();
    let mut client = Client::open_inner(home, None, Some(new.clone()));
    let (snapshot, ..) = client.snapshot(|s| s.daemon_outdated && s.daemon_alive_sessions_valid);
    assert_eq!(snapshot.daemon_alive_sessions, 0);
    for missing in [true, false] {
        if !missing {
            fs::copy(daemon.executable(), &new).unwrap();
            fs::set_permissions(&new, fs::Permissions::from_mode(0o600)).unwrap();
        }
        let request = restart(&client, &snapshot);
        assert!(matches!(
            client.result(request),
            Err(Error::Runtime(RuntimeError::DaemonExecutableUnavailable))
        ));
        assert_eq!(running(process.pid), process.started_at);
        assert_eq!(daemon.pid(), process.pid);
    }
}

#[test]
fn launch_failure_keeps_confirmation_available_and_can_retry() {
    let daemon = RealDaemon::new();
    let home = daemon.home();
    let (old, new) = copies(&daemon);
    let (uuid, process, _) = start_old_with_sleep(&daemon, old);
    fs::remove_file(&new).unwrap();
    script(&new, "exit 42");
    let mut client = Client::open_inner(home, None, Some(new.clone()));
    let (snapshot, ..) = client.snapshot(|s| s.daemon_outdated && s.daemon_alive_sessions_valid);
    let request = restart(&client, &snapshot);
    assert!(matches!(
        client.result(request),
        Err(Error::Runtime(RuntimeError::System))
    ));
    assert_eq!(
        confirm_old_process(process.pid, process.started_at).unwrap(),
        OldProcess::Gone
    );
    let (retry, ..) = client
        .snapshot(|s| s.daemon_outdated && !s.daemon_updating && s.daemon_alive_sessions_valid);
    assert_eq!(retry.daemon_generation, snapshot.daemon_generation);
    fs::remove_file(&new).unwrap();
    fs::copy(daemon.executable(), &new).unwrap();
    let request = restart(&client, &retry);
    assert_eq!(client.result(request).unwrap(), Outcome::Done);
    assert_ne!(daemon.pid(), process.pid);
    client.snapshot(|s| {
        !s.daemon_outdated && session(s, uuid).is_some_and(|s| s.lifecycle == Lifecycle::Dormant)
    });
}

#[test]
fn restart_rejects_stale_generation_and_growth_but_allows_a_smaller_count() {
    let daemon = RealDaemon::new();
    let home = daemon.home();
    let (old, new) = copies(&daemon);
    let (_, old, _) = start_old_with_sleep(&daemon, old);
    let mut client = Client::open_inner(home, None, Some(new));
    let (shown, ..) = client.snapshot(|s| {
        s.daemon_outdated && s.daemon_alive_sessions == 1 && s.daemon_alive_sessions_valid
    });
    let request = client
        .workspace
        .restart_daemon(shown.daemon_generation + 1, 1)
        .unwrap();
    assert!(matches!(
        client.result(request),
        Err(Error::Runtime(RuntimeError::DaemonChanged))
    ));

    let extra = Runtime::start(Box::new(|_, _| {}), None, Some(home.into())).unwrap();
    let second = extra
        .spawn(io::Spawn {
            argv: vec!["/bin/sleep".into(), "600".into()],
            cwd: home.into(),
            size: SIZE,
        })
        .unwrap();
    let request = restart(&client, &shown);
    assert!(matches!(
        client.result(request),
        Err(Error::Runtime(RuntimeError::DaemonChanged))
    ));
    assert_eq!(daemon.pid(), old.pid);
    let (updated, ..) = client.snapshot(|s| s.daemon_alive_sessions == 2 && !s.daemon_updating);
    assert_eq!(updated.daemon_generation, shown.daemon_generation);

    extra.close(second.id).unwrap();
    eventually(|| remote_list(home).len() == 1);
    let request = restart(&client, &updated);
    assert_eq!(client.result(request).unwrap(), Outcome::Done);
    assert_ne!(daemon.pid(), old.pid);
}

#[test]
fn restart_reports_a_failed_dormancy_write_and_retries_the_row() {
    let daemon = RealDaemon::new();
    let home = daemon.home();
    let (old, new) = copies(&daemon);
    let (uuid, _, _) = start_old_with_sleep(&daemon, old);
    let mut client = Client::open_inner(home, None, Some(new));
    let (shown, ..) = client
        .snapshot(|s| s.daemon_outdated && session(s, uuid).is_some_and(|s| s.core_id.is_some()));
    let old_state = row(home, uuid).state;
    let connection = Connection::open(home.join("anyone.db")).unwrap();
    connection
        .execute_batch(
            "CREATE TRIGGER fail_dormancy BEFORE UPDATE OF state ON sessions
         WHEN new.state = 'Dormant' BEGIN SELECT RAISE(ABORT, 'test failed dormancy'); END;",
        )
        .unwrap();
    let request = restart(&client, &shown);
    assert!(
        matches!(client.result(request), Err(Error::DaemonReconcile(detail)) if detail.contains("ConstraintViolation"))
    );
    let (failed, ..) = client.snapshot(|s| !s.daemon_outdated && !s.daemon_updating);
    assert_eq!(
        session(&failed, uuid).unwrap().lifecycle,
        session(&shown, uuid).unwrap().lifecycle
    );
    assert_eq!(row(home, uuid).state, old_state);

    connection
        .execute_batch("DROP TRIGGER fail_dormancy")
        .unwrap();
    client.workspace.runtime().list_sessions().unwrap();
    client.snapshot(|s| session(s, uuid).is_some_and(|s| s.lifecycle == Lifecycle::Dormant));
    assert_eq!(row(home, uuid).state, "Dormant");
}

#[test]
fn restart_binds_the_open_codex_rollout_before_dormancy() {
    use crate::agents::{self, RecoveryMode};

    const VENDOR: &str = "01234567-89ab-4cde-8abc-0123456789ab";
    let daemon = RealDaemon::new();
    let (old, new) = copies(&daemon);
    let f = Fixture::new(daemon.home());
    f.warm();
    let directory = f.home.join("vendor");
    let rollout = directory.join(format!("sessions/rollout-update-{VENDOR}.jsonl"));
    fs::create_dir_all(rollout.parent().unwrap()).unwrap();
    fs::write(
        &rollout,
        format!(
            "{}\n",
            serde_json::json!({
                "type": "session_meta", "payload": {"id": VENDOR, "cwd": f.project}
            })
        ),
    )
    .unwrap();
    let uuid = io::new_uuid().unwrap();
    let (mut store, _) = store::Store::open_at(&f.home).unwrap();
    let project = store
        .insert_project(&store::ProjectFields {
            key: "codex-update".into(),
            name: "Codex fixture".into(),
            root_path: f.project.to_str().unwrap().into(),
            git_common_dir: None,
            sort_order: 0,
            created_at: 1,
        })
        .unwrap();
    crate::state::commands::insert_session(
        &mut store,
        uuid,
        project,
        &f.project,
        store::SessionLaunch::Profile(2),
        Lifecycle::Starting,
        None,
    )
    .unwrap();
    store
        .record_dispatch(
            model::uuid_text(&uuid),
            model::dispatch_time().unwrap(),
            Some(&directory),
        )
        .unwrap();
    drop(store);
    let runtime = Runtime::start(Box::new(|_, _| {}), Some(old), Some(f.home.clone())).unwrap();
    let gate = f.home.join("open-rollout");
    let opened = f.home.join("rollout-open");
    runtime.spawn_resolved(uuid, agents::LaunchSpec {
        argv: vec![
            "/bin/sh".into(),
            "-c".into(),
            r#"while [ ! -e "$1" ]; do /bin/sleep .01; done; exec 3< "$2"; : > "$3"; IFS= read -r hold"#.into(),
            "sh".into(),
            gate.as_os_str().into(),
            rollout.as_os_str().into(),
            opened.as_os_str().into(),
        ],
        cwd: f.project.clone(),
        env: Vec::new(),
        ignored_env: Vec::new(),
    }, SIZE, Default::default()).unwrap();
    drop(runtime);
    let mut client = Client::open_inner(&f.home, None, Some(new));
    let (shown, ..) = client.snapshot(|s| s.daemon_outdated && s.daemon_alive_sessions_valid);
    client.wait(|event| matches!(event, Seen::VendorRoundDrained(id) if *id == uuid));
    fs::write(&gate, b"").unwrap();
    eventually(|| opened.exists());

    let saved_session = || {
        let (mut store, _) = store::Store::open_at(&f.home).unwrap();
        store
            .load()
            .unwrap()
            .sessions
            .into_iter()
            .find(|s| s.id == model::uuid_text(&uuid))
            .unwrap()
    };
    let hydrated = env::cached_at(&f.home).unwrap();
    let recovery = |session: &store::Session| {
        let mut vars = hydrated.for_session(&session.id);
        vars.push(("CODEX_HOME".into(), directory.as_os_str().into()));
        agents::recover_in_environment(session, &hydrated.detection, vars, None, None).unwrap()
    };
    let before = saved_session();
    assert!(before.vendor_session_id.is_none());
    assert_eq!(
        recovery(&before).mode,
        RecoveryMode::New(agents::NewReason::MissingVendorId)
    );

    let request = restart(&client, &shown);
    assert_eq!(client.result(request).unwrap(), Outcome::Done);
    let saved = saved_session();
    assert_eq!(saved.state, "Dormant");
    assert_eq!(saved.vendor_session_id.as_deref(), Some(VENDOR));
    assert_eq!(recovery(&saved).mode, RecoveryMode::Resume);
}

#[test]
fn outdated_inventory_waits_for_valid_list_and_does_not_poll_retained_exit() {
    let dir = temp();
    let home = dir.path();
    fs::set_permissions(home, fs::Permissions::from_mode(0o700)).unwrap();
    let uuid = reconciliation::insert_missing(home, home, "Exited");
    let pid = std::process::id() as i32;
    let server = bind(home);
    let (ready, read) = mpsc::channel();
    let (advance, proceed) = mpsc::channel();
    let worker = thread::spawn(move || {
        // The last active session exited between hello and the first list.
        let mut connection = accepted_pid(server, protocol::VERSION, 1, pid);
        let mut requests = 0;
        while let Some(Request::List { request_id }) = request(&mut connection) {
            requests += 1;
            if requests == 1 {
                ready.send(()).unwrap();
                proceed.recv_timeout(WAIT).unwrap();
            }
            reply(
                &mut connection,
                Wire::Sessions {
                    request_id,
                    sessions: vec![Remote {
                        uuid,
                        pid,
                        size: SIZE,
                        head: 0,
                        tail: 0,
                        exit: Some(Exit::Code(0)),
                        group_alive: false,
                    }],
                },
            );
        }
        requests
    });
    let mut client = Client::open_inner(home, None, Some("/usr/bin/true".into()));
    read.recv_timeout(WAIT).unwrap();
    client.snapshot(|s| s.daemon_outdated && !s.daemon_alive_sessions_valid);
    advance.send(()).unwrap();
    client.snapshot(|s| {
        s.daemon_outdated && s.daemon_alive_sessions_valid && s.daemon_alive_sessions == 0
    });
    thread::sleep(Duration::from_secs(2));
    drop(client);
    assert!(
        worker.join().unwrap() <= 2,
        "more than one extra list while idle"
    );
}

#[test]
fn workspace_reconnect_uses_the_home_resolved_at_open() {
    use std::os::unix::fs::symlink;

    let daemon = RealDaemon::new();
    let (old, new) = copies(&daemon);
    let (_, old, _) = start_old_with_sleep(&daemon, old);
    let alias_dir = temp();
    let alias = alias_dir.path().join("alias");
    let leaf = daemon.home().file_name().unwrap();
    symlink(daemon.home().parent().unwrap(), &alias).unwrap();

    let fake_home = alias_dir.path().join(leaf);
    fs::create_dir(&fake_home).unwrap();
    let alternate = bind(&fake_home);
    alternate.set_nonblocking(true).unwrap();
    let mut client = Client::open_inner(&alias.join(leaf), None, Some(new));
    let (shown, ..) = client.snapshot(|s| s.daemon_outdated && s.daemon_alive_sessions_valid);

    fs::remove_file(&alias).unwrap();
    symlink(alias_dir.path(), &alias).unwrap();
    assert_eq!(
        alias.join(leaf).canonicalize().unwrap(),
        fake_home.canonicalize().unwrap()
    );

    let request = restart(&client, &shown);
    assert_eq!(client.result(request).unwrap(), Outcome::Done);
    assert_ne!(daemon.pid(), old.pid);
    assert_eq!(
        alternate.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[test]
fn stale_observation_cannot_answer_the_restart_preflight() {
    let home = temp();
    fs::set_permissions(home.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let uuid = reconciliation::insert_missing(home.path(), home.path(), "Exited");
    let closing = reconciliation::insert_missing(home.path(), home.path(), "Exited");
    let (mut store, _) = store::Store::open_at(home.path()).unwrap();
    store
        .set_session_closing(model::uuid_text(&closing), true)
        .unwrap();
    drop(store);
    let listener = bind(home.path());
    let (proceed, answer_preflight) = mpsc::channel();
    let worker = thread::spawn(move || {
        // The unverified hello PID makes an accidental suspend harmless in this fixture.
        let mut peer = accepted_pid(listener, protocol::VERSION, 1, 1);
        let listed = Remote {
            uuid,
            pid: std::process::id() as i32,
            size: SIZE,
            head: 0,
            tail: 0,
            exit: Some(Exit::Code(0)),
            group_alive: true,
        };
        let retained = Remote {
            uuid: closing,
            group_alive: false,
            ..listed.clone()
        };
        list(&mut peer, vec![listed.clone(), retained.clone()]);
        let Request::Close { request_id, uuid } = request(&mut peer).unwrap() else {
            panic!("expected Close before restart")
        };
        assert_eq!(uuid, closing);
        reply(&mut peer, Wire::Ok { request_id });

        let Some(Request::List {
            request_id: observation,
        }) = request(&mut peer)
        else {
            panic!("expected ordinary list");
        };
        let Some(Request::List {
            request_id: preflight,
        }) = request(&mut peer)
        else {
            panic!("expected restart preflight list");
        };
        assert_ne!(observation, preflight);
        reply(
            &mut peer,
            Wire::Sessions {
                request_id: observation,
                sessions: vec![retained],
            },
        );
        answer_preflight.recv_timeout(WAIT).unwrap();
        let extra = Remote {
            uuid: io::new_uuid().unwrap(),
            ..listed.clone()
        };
        reply(
            &mut peer,
            Wire::Sessions {
                request_id: preflight,
                sessions: vec![listed.clone(), extra],
            },
        );
        loop {
            match request(&mut peer).unwrap() {
                Request::Close { request_id, uuid } => {
                    assert_eq!(uuid, closing);
                    reply(&mut peer, Wire::Ok { request_id });
                }
                Request::List { request_id } => {
                    reply(
                        &mut peer,
                        Wire::Sessions {
                            request_id,
                            sessions: vec![listed],
                        },
                    );
                    break;
                }
                other => panic!("unexpected request while resuming closing: {other:?}"),
            }
        }
        assert!(request(&mut peer).is_none());
    });

    let mut client = Client::open_inner(home.path(), None, Some("/usr/bin/true".into()));
    let (shown, ..) = client.snapshot(|s| s.daemon_outdated && s.daemon_alive_sessions == 1);
    assert!(session(&shown, closing).is_some_and(|s| s.lifecycle == Lifecycle::Closing));
    client.workspace.runtime().list_sessions().unwrap();
    let request = restart(&client, &shown);
    client.snapshot(|s| {
        s.daemon_updating && s.daemon_alive_sessions_valid && s.daemon_alive_sessions == 0
    });
    proceed.send(()).unwrap();
    assert!(matches!(
        client.result(request),
        Err(Error::Runtime(RuntimeError::DaemonChanged))
    ));
    client.snapshot(|s| s.daemon_outdated && !s.daemon_updating && s.daemon_alive_sessions == 2);
    client.snapshot(|s| s.history_revision == 1 && session(s, closing).is_none());
    assert!(row(home.path(), closing).archived.is_some());
    drop(client);
    worker.join().unwrap();
}

#[test]
fn failed_restart_preflight_resumes_a_pending_close_without_an_in_flight_list() {
    let home = temp();
    fs::set_permissions(home.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let listed = reconciliation::insert_missing(home.path(), home.path(), "Exited");
    let closing = reconciliation::insert_missing(home.path(), home.path(), "Exited");
    let (mut store, _) = store::Store::open_at(home.path()).unwrap();
    store
        .set_session_closing(model::uuid_text(&closing), true)
        .unwrap();
    drop(store);
    let listener = bind(home.path());
    let fixture_home = home.path().to_owned();
    let (fail_preflight, permit_failure) = mpsc::channel();
    let (received, preflight_received) = mpsc::channel();
    let worker = thread::spawn(move || {
        let mut peer = accepted_pid(listener, protocol::VERSION, 1, 1);
        let listed = Remote {
            uuid: listed,
            pid: std::process::id() as i32,
            size: SIZE,
            head: 0,
            tail: 0,
            exit: Some(Exit::Code(0)),
            group_alive: true,
        };
        let retained = Remote {
            uuid: closing,
            group_alive: false,
            ..listed.clone()
        };
        list(&mut peer, vec![listed.clone(), retained.clone()]);
        let Request::Close { request_id, uuid } = request(&mut peer).unwrap() else {
            panic!("expected initial Close")
        };
        assert_eq!(uuid, closing);
        reply(&mut peer, Wire::Ok { request_id });
        let Request::List { request_id } = request(&mut peer).unwrap() else {
            panic!("expected restart preflight")
        };
        received.send(()).unwrap();
        permit_failure.recv_timeout(WAIT).unwrap();
        assert!(row(&fixture_home, closing).archived.is_none());
        reply(
            &mut peer,
            Wire::Sessions {
                request_id,
                sessions: vec![
                    listed.clone(),
                    retained,
                    Remote {
                        uuid: io::new_uuid().unwrap(),
                        ..listed.clone()
                    },
                ],
            },
        );
        // The client has submitted no ordinary List. Its only deadline
        // before this successful reply is the resumed closing check.
        list(&mut peer, vec![listed]);
        assert!(request(&mut peer).is_none());
    });
    let mut client = Client::open_inner(home.path(), None, Some("/usr/bin/true".into()));
    let (shown, ..) = client.snapshot(|s| {
        s.daemon_outdated
            && s.daemon_alive_sessions_valid
            && s.daemon_alive_sessions == 1
            && session(s, closing).is_some_and(|s| s.lifecycle == Lifecycle::Closing)
    });
    let restart = restart(&client, &shown);
    preflight_received.recv_timeout(WAIT).unwrap();
    client.snapshot(|s| s.daemon_updating);
    fail_preflight.send(()).unwrap();
    assert!(matches!(
        client.result(restart),
        Err(Error::Runtime(RuntimeError::DaemonChanged))
    ));
    client.snapshot(|s| s.history_revision == 1 && session(s, closing).is_none());
    assert!(row(home.path(), closing).archived.is_some());
    drop(client);
    worker.join().unwrap();
}

#[test]
fn restart_leaves_a_live_session_without_a_database_row_untouched() {
    let daemon = RealDaemon::new();
    let home = daemon.home();
    let (old, new) = copies(&daemon);
    let (_, old, _) = start_old_with_sleep(&daemon, old);
    let mut client = Client::open_inner(home, None, Some(new));
    let (shown, ..) = client.snapshot(|s| s.daemon_outdated && s.daemon_alive_sessions_valid);

    let external = Runtime::start(Box::new(|_, _| {}), None, Some(home.into())).unwrap();
    let orphan = external
        .spawn(io::Spawn {
            argv: vec!["/bin/sleep".into(), "600".into()],
            cwd: home.into(),
            size: SIZE,
        })
        .unwrap();
    let orphan_uuid = Uuid::new(orphan.uuid).unwrap();
    let orphan_started = running(orphan.pid);
    let (store, _) = store::Store::open_at(home).unwrap();
    assert!(
        store
            .session_presence(model::uuid_text(&orphan_uuid))
            .unwrap()
            .is_none()
    );

    // Confirm the exact total so that the missing record, not the count guard,
    // decides whether the daemon may be stopped.
    let request = client
        .workspace
        .restart_daemon(shown.daemon_generation, 2)
        .unwrap();
    assert!(matches!(
        client.result(request),
        Err(Error::DaemonAdoptionPending)
    ));
    client.snapshot(|s| s.daemon_outdated && !s.daemon_updating && s.daemon_alive_sessions == 2);
    assert_eq!(daemon.pid(), old.pid);
    assert_eq!(running(orphan.pid), orphan_started);
    assert!(
        remote_list(home)
            .iter()
            .any(|session| session.uuid == orphan_uuid)
    );
}

#[test]
fn restored_executable_identity_clears_the_update_without_disconnecting() {
    let daemon = RealDaemon::new();
    let (installed, _) = copies(&daemon);
    let (uuid, old, (sleep, started)) = start_old_with_sleep(&daemon, installed.clone());
    fs::set_permissions(&installed, fs::Permissions::from_mode(0o600)).unwrap();
    let mut client = Client::open_inner(daemon.home(), None, Some(installed.clone()));
    let (shown, ..) = client.snapshot(|s| {
        s.daemon_outdated
            && s.daemon_alive_sessions_valid
            && session(s, uuid).is_some_and(|s| s.core_id.is_some())
    });

    fs::set_permissions(&installed, fs::Permissions::from_mode(0o700)).unwrap();
    let request = restart(&client, &shown);
    assert_eq!(client.result(request).unwrap(), Outcome::Done);
    let (after, ..) = client.snapshot(|s| !s.daemon_outdated && !s.daemon_updating);
    assert_eq!(
        session(&after, uuid).unwrap().core_id,
        session(&shown, uuid).unwrap().core_id
    );
    assert_eq!(daemon.pid(), old.pid);
    assert_eq!(running(sleep), started);
    assert!(
        !client
            .queued
            .iter()
            .any(|event| matches!(event, Seen::DaemonDisconnected))
    );
}

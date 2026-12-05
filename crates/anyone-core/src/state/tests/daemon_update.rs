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

fn start_old_with_sleep(daemon: &RealDaemon, old: PathBuf) -> (Uuid, DaemonProcess, DaemonProcess) {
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
    let old_pid = daemon.pid();
    let process = |pid| DaemonProcess {
        pid,
        started_at: running(pid),
    };
    (uuid, process(old_pid), process(sleep.pid))
}

#[test]
fn confirmed_update_disconnects_before_stopping_sessions_and_reconciles_to_dormant() {
    let daemon = RealDaemon::new();
    let home = daemon.home();
    let (old, new) = copies(&daemon);
    let (uuid, old, sleep) = start_old_with_sleep(&daemon, old);

    let mut client = Client::open_inner(home, None, Some(new));
    let (snapshot, ..) = client
        .snapshot(|s| s.daemon_outdated && session(s, uuid).is_some_and(|s| s.core_id.is_some()));
    assert_eq!(snapshot.daemon_alive_sessions, 1);
    assert!(!snapshot.daemon_updating);
    assert_eq!(daemon.pid(), old.pid);
    assert_eq!(running(sleep.pid), sleep.started_at);

    let restart = client.workspace.restart_daemon().unwrap();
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
        confirm_old_process(sleep.pid, sleep.started_at).unwrap(),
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
    let already_updated = client.workspace.restart_daemon().unwrap();
    assert!(matches!(
        client.result(already_updated),
        Err(Error::Invalid)
    ));
}

struct PausedDaemon(DaemonProcess);

impl Drop for PausedDaemon {
    fn drop(&mut self) {
        let DaemonProcess { pid, started_at } = self.0;
        if confirm_old_process(pid, started_at).is_ok_and(|state| state == OldProcess::StillRunning)
        {
            // SAFETY: resume only the matching daemon in this test's private home.
            unsafe { libc::kill(pid, libc::SIGCONT) };
        }
    }
}

#[test]
fn stuck_daemon_times_out_without_force_kill_and_rejects_launches_during_update() {
    let daemon = RealDaemon::new();
    let home = daemon.home();
    let (old, new) = copies(&daemon);
    let (uuid, old, _) = start_old_with_sleep(&daemon, old);
    let mut client = Client::open_inner(home, None, Some(new));
    let (snapshot, ..) = client.snapshot(|s| s.daemon_outdated && s.daemon_alive_sessions == 1);
    let project = session(&snapshot, uuid).unwrap().project_id;
    assert_eq!(running(old.pid), old.started_at);
    // SAFETY: pause the real daemon started in this test's private home only.
    assert_eq!(unsafe { libc::kill(old.pid, libc::SIGSTOP) }, 0);
    let paused = PausedDaemon(old);

    let restart = client.workspace.restart_daemon().unwrap();
    client.snapshot(|s| s.daemon_updating);
    assert!(matches!(
        client.workspace.restart_daemon(),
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
    let result = client.wait_for(
        Duration::from_secs(18),
        |event| matches!(event, Seen::Command(request, _) if *request == restart),
    );
    assert!(matches!(
        result,
        Seen::Command(_, Err(Error::DaemonRestartTimedOut))
    ));
    client.snapshot(|s| s.daemon_outdated && !s.daemon_updating);
    assert_eq!(running(old.pid), old.started_at);
    drop(paused);
    eventually(|| confirm_old_process(old.pid, old.started_at).unwrap() == OldProcess::Gone);
}

#[test]
fn opening_workspace_automatically_replaces_an_idle_outdated_daemon() {
    let daemon = RealDaemon::new();
    let home = daemon.home();
    let (old, new) = copies(&daemon);
    let (send, received) = mpsc::channel();
    let old_runtime = Runtime::start(
        Box::new(move |_, event| {
            if let IoEvent::Sessions(result) = event {
                send.send(result.map(<[_]>::len)).unwrap();
            }
        }),
        Some(old),
        Some(home.into()),
    )
    .unwrap();
    old_runtime.list_restarted_daemon().unwrap();
    assert_eq!(received.recv_timeout(WAIT).unwrap(), Ok(0));
    let old_pid = daemon.pid();
    let old_started = running(old_pid);

    let mut client = Client::open_inner(home, None, Some(new));
    client.snapshot(|s| !s.daemon_updating && !s.daemon_outdated);
    assert_eq!(
        confirm_old_process(old_pid, old_started).unwrap(),
        OldProcess::Gone
    );
    assert_ne!(daemon.pid(), old_pid);
    assert!(remote_list(home).is_empty());
}

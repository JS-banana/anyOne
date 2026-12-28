//! Ordering contracts of the state loop (`State::run`). Later refactors must
//! keep these; each test fails if the contract is removed or reordered.

use super::reconciliation::insert_missing;
use super::*;

fn command_results(client: &mut Client, ids: &[CommandId]) -> Vec<CommandId> {
    let mut seen: Vec<_> = client
        .queued
        .iter()
        .filter_map(|event| match event {
            Seen::Command(id, _) if ids.contains(id) => Some(*id),
            _ => None,
        })
        .collect();
    while let Ok(event) = client.events.try_recv() {
        if let Seen::Command(id, _) = &event
            && ids.contains(id)
        {
            seen.push(*id);
        }
        client.queued.push_back(event);
    }
    seen
}

fn assert_done_in_order(client: &mut Client, ids: &[CommandId]) {
    for expected in ids {
        let Seen::Command(id, result) =
            client.wait(|event| matches!(event, Seen::Command(id, _) if ids.contains(id)))
        else {
            unreachable!()
        };
        assert_eq!(id, *expected);
        assert_eq!(result.unwrap(), Outcome::Done);
    }
}

#[test]
fn pending_spawn_allows_another_terminal_to_progress_but_serializes_its_own_close() {
    let home = temp();
    let f = Fixture::new(home.path());
    f.warm();
    let live = insert_missing(&f.home, &f.project, "Live");
    let listener = bind(&f.home);
    let mut client = f.open();
    let mut peer = accepted(listener, protocol::VERSION, 1);
    list(&mut peer, vec![reconciliation::mock_live(live, 0)]);
    let (attach, _) = reconciliation::attachment(&mut peer);
    reconciliation::attached(&mut peer, attach, live, 0);
    let (before, ..) = client.snapshot(|s| session(s, live).is_some_and(|s| s.core_id.is_some()));
    let original = session(&before, live).unwrap();
    let (launch, uuid) = client
        .workspace
        .create_session(original.project_id, f.project.clone(), 1)
        .unwrap();
    let request_id = loop {
        match request(&mut peer).unwrap() {
            Request::Restore { .. } => (),
            Request::Spawn {
                request_id,
                uuid: target,
                ..
            } if target == uuid => break request_id,
            other => panic!("expected spawn, got {other:?}"),
        }
    };
    let close = client.workspace.close_session(uuid).unwrap();
    let focus = client.workspace.focus(live).unwrap();
    let show = client.workspace.set_visible(live, true).unwrap();
    assert_done_in_order(&mut client, &[focus, show]);
    assert!(command_results(&mut client, &[launch, close]).is_empty());
    assert!(!row(&f.home, uuid).closing);
    reply(
        &mut peer,
        Wire::Output {
            uuid: live,
            offset: 0,
            bytes: b"unrelated\x1b]7501;state=working:app=claude\x07".to_vec(),
        },
    );
    client.snapshot(|s| {
        s.focused == Some(live)
            && session(s, live).is_some_and(|s| s.visible && s.lifecycle == Lifecycle::Running)
    });
    assert!(
        client
            .workspace
            .runtime()
            .screen_text(original.core_id.unwrap())
            .unwrap()
            .contains("unrelated")
    );
    reply(
        &mut peer,
        Wire::Spawned {
            request_id,
            uuid,
            pid: std::process::id() as i32,
        },
    );
    assert_eq!(client.result(launch).unwrap(), Outcome::Session(uuid));
    assert_eq!(client.result(close).unwrap(), Outcome::Done);
    loop {
        match request(&mut peer).unwrap() {
            Request::Restore { .. } => (),
            Request::Close { uuid: target, .. } if target == uuid => break,
            other => panic!("expected close, got {other:?}"),
        }
    }
    assert!(row(&f.home, uuid).closing);
    assert!(command_results(&mut client, &[launch, close]).is_empty());
}

#[test]
fn a_restart_waiting_for_spawn_precedes_a_later_dormant_focus() {
    let home = temp();
    let f = Fixture::new(home.path());
    f.warm();
    let dormant = insert_missing(&f.home, &f.project, "Dormant");
    let listener = bind(&f.home);
    let mut client = Client::open_inner(&f.home, None, Some("/usr/bin/true".into()));
    let mut peer = accepted_pid(listener, protocol::VERSION, 1, 1);
    empty_list(&mut peer);
    let (before, ..) = client.snapshot(|s| s.daemon_outdated && s.daemon_alive_sessions_valid);
    let (launch, uuid) = client
        .workspace
        .create_session(before.projects[0].id, f.project.clone(), 1)
        .unwrap();
    let Some(Request::Spawn { request_id, .. }) = request(&mut peer) else {
        panic!("expected initial launch")
    };
    let update = client
        .workspace
        .restart_daemon(before.daemon_generation, 0)
        .unwrap();
    let focus = client.workspace.focus(dormant).unwrap();
    client.snapshot(|s| s.focused == Some(dormant));
    reply(
        &mut peer,
        Wire::Spawned {
            request_id,
            uuid,
            pid: std::process::id() as i32,
        },
    );
    assert_eq!(client.result(launch).unwrap(), Outcome::Session(uuid));
    loop {
        match request(&mut peer).unwrap() {
            Request::Restore { .. } => (),
            Request::List { request_id } => {
                reply(
                    &mut peer,
                    Wire::Sessions {
                        request_id,
                        sessions: vec![reconciliation::mock_live(uuid, 0)],
                    },
                );
                break;
            }
            _ => panic!("later recovery overtook restart"),
        }
    }
    assert!(matches!(
        client.result(update),
        Err(Error::Runtime(RuntimeError::DaemonChanged))
    ));
    assert_eq!(client.result(focus).unwrap(), Outcome::Done);
    assert_eq!(row(&f.home, dormant).state, "Dormant");
}

#[test]
fn notification_waits_for_inventory_and_publishes_the_attached_run_before_success() {
    let home = temp();
    let f = Fixture::new(home.path());
    f.warm();
    let gone = insert_missing(&f.home, &f.project, "Ready");
    let live = insert_missing(&f.home, &f.project, "Starting");
    let listener = bind(&f.home);
    let mut client = f.open();
    let mut peer = accepted(listener, protocol::VERSION, 1);
    // Hydration publishes the database rows while List is still outstanding.
    let (initial, ..) = client.snapshot(|s| s.environment_refresh.is_some());
    assert_eq!(session(&initial, gone).unwrap().lifecycle, Lifecycle::Ready);
    assert_eq!(
        session(&initial, live).unwrap().lifecycle,
        Lifecycle::Starting
    );
    let target = |uuid| NotificationTarget {
        uuid,
        run_us: session(&initial, uuid).unwrap().run_us,
        subcall: None,
    };
    let stale = client
        .workspace
        .visit_notification_at(target(gone), Instant::now())
        .unwrap();
    let cancelled = client
        .workspace
        .visit_notification_at(target(live), Instant::now())
        .unwrap();
    let withdrawal = client.workspace.withdraw_notification(cancelled).unwrap();
    assert!(client.result(cancelled).is_err());
    client.result(withdrawal).unwrap();
    let visit = client
        .workspace
        .visit_notification_at(target(live), Instant::now())
        .unwrap();
    let fence = client.workspace.set_window_visible(false).unwrap();
    client.result(fence).unwrap();
    assert!(command_results(&mut client, &[stale, visit]).is_empty());
    list(&mut peer, vec![reconciliation::mock_live(live, 0)]);
    let (ticket, uuid) = reconciliation::attachment(&mut peer);
    assert_eq!(uuid, live);
    assert!(client.result(stale).is_err());
    assert!(
        !client
            .queued
            .iter()
            .any(|e| matches!(e, Seen::Snapshot(s, ..) if s.focused == Some(gone)))
    );
    assert!(command_results(&mut client, &[visit]).is_empty());
    reconciliation::attached(&mut peer, ticket, live, 0);
    assert_eq!(client.result(visit).unwrap(), Outcome::Done);
    assert!(
        client
            .queued
            .iter()
            .any(|e| matches!(e, Seen::Snapshot(s, ..)
        if s.focused == Some(live) && session(s, live).unwrap().core_id.is_some()
            && session(s, live).unwrap().run_us == target(live).run_us))
    );
    let manual = client
        .workspace
        .focus_existing_at(live, Instant::now())
        .unwrap();
    client.result(manual).unwrap();
    let late = client.workspace.withdraw_notification(visit).unwrap();
    client.result(late).unwrap();
    let fence = client.workspace.set_app_active(true).unwrap();
    client.result(fence).unwrap();
    client.snapshot(|s| s.app_active && s.focused == Some(live));
}

#[test]
fn notification_attach_during_archive_waits_for_the_confirmed_inventory() {
    for withdraw in [false, true] {
        let home = temp();
        let f = Fixture::new(home.path());
        f.warm();
        let live = insert_missing(&f.home, &f.project, "Starting");
        let (mut store, _) = store::Store::open_at(&f.home).unwrap();
        let project = crate::test_support::project(&mut store, &f.project, "Archive", "Archive");
        let other = super::history::exited(&mut store, project, &f.project, 1);
        drop(store);
        let listener = bind(&f.home);
        let mut client = f.open();
        let mut peer = accepted_version(
            listener,
            protocol::VERSION,
            1,
            42,
            format!("fixture{}", protocol::RELEASE_SUFFIX),
        );
        let (initial, ..) = client.snapshot(|s| s.environment_refresh.is_some());
        let target = NotificationTarget {
            uuid: live,
            run_us: session(&initial, live).unwrap().run_us,
            subcall: None,
        };
        let visit = client
            .workspace
            .visit_notification_at(target, Instant::now())
            .unwrap();
        list(&mut peer, vec![reconciliation::mock_live(live, 0)]);
        let (ticket, uuid) = reconciliation::attachment(&mut peer);
        assert_eq!(uuid, live);
        let archive = client
            .workspace
            .finish_exited(vec![(other, 1)], false)
            .unwrap();
        let Some(Request::ReserveExited { request_id, .. }) = request(&mut peer) else {
            panic!("expected reservation")
        };
        reconciliation::attached(&mut peer, ticket, live, 0);
        let (attached, ..) = client.snapshot(|s| session(s, live).unwrap().core_id.is_some());
        assert_eq!(attached.focused, None);
        assert!(command_results(&mut client, &[visit]).is_empty());
        if withdraw {
            let cancel = client.workspace.withdraw_notification(visit).unwrap();
            client.result(cancel).unwrap();
            assert!(matches!(client.result(visit), Err(Error::Invalid)));
        }
        reply(
            &mut peer,
            Wire::Sessions {
                request_id,
                sessions: vec![reconciliation::mock_live(live, 0)],
            },
        );
        loop {
            match request(&mut peer).unwrap() {
                Request::Restore { .. } | Request::ResolveExited { commit: true, .. } => (),
                Request::List { request_id } => {
                    assert!(command_results(&mut client, &[visit]).is_empty());
                    reply(
                        &mut peer,
                        Wire::Sessions {
                            request_id,
                            sessions: vec![reconciliation::mock_live(live, 0)],
                        },
                    );
                    break;
                }
                other => panic!("unexpected {other:?}"),
            }
        }
        client.result(archive).unwrap();
        if !withdraw {
            assert_eq!(client.result(visit).unwrap(), Outcome::Done);
        }
        let fence = client.workspace.set_app_active(true).unwrap();
        client.result(fence).unwrap();
        let (after, ..) = client.snapshot(|s| s.app_active);
        assert_eq!(after.focused, (!withdraw).then_some(live));
        if withdraw {
            assert!(
                !client
                    .queued
                    .iter()
                    .any(|ev| matches!(ev, Seen::Snapshot(s, ..) if s.focused == Some(live)))
            );
        }
    }
}

#[test]
fn commands_wait_for_the_list_barrier_and_replay_in_order() {
    let home = temp();
    let f = Fixture::new(home.path());
    f.warm();
    let uuid = insert_missing(&f.home, &f.project, "Dormant");
    let listener = bind(&f.home);
    let (release, released) = mpsc::channel();
    let wire = thread::spawn(move || {
        let mut conn = accepted(listener, protocol::VERSION, 0);
        released.recv_timeout(WAIT).unwrap();
        empty_list(&mut conn);
        while request(&mut conn).is_some() {}
    });
    let mut client = f.open();
    let first = client.workspace.rename_session(uuid, "1".into()).unwrap();
    let fence = client.workspace.set_app_active(true).unwrap();
    let last = client.workspace.rename_session(uuid, "2".into()).unwrap();
    // Sent after the others, yet answered while the first List is still held.
    let bypass = client.workspace.set_window_visible(false).unwrap();
    assert_eq!(client.result(bypass).unwrap(), Outcome::Done);
    let deferred = [first, fence, last];
    assert!(
        command_results(&mut client, &deferred).is_empty(),
        "a command finished before the List barrier"
    );

    release.send(()).unwrap();
    assert_done_in_order(&mut client, &deferred);
    client.snapshot(|s| session(s, uuid).is_some_and(|s| s.title.as_deref() == Some("2")));
    drop(client);
    wire.join().unwrap();
}

#[test]
fn a_restart_rejects_the_launch_queued_behind_it_and_defers_commands_while_checking() {
    let home = temp();
    let f = Fixture::new(home.path());
    f.warm();
    let child = f.project.join("child");
    fs::create_dir(&child).unwrap();
    script(
        &f.bin.join("git"),
        r#"while [ ! -e "$HOME/released" ]; do /bin/sleep .01; done; exit 1"#,
    );
    let dormant = insert_missing(&f.home, &f.project, "Dormant");
    let listener = bind(&f.home);
    let (release_list, list_released) = mpsc::channel();
    let (preflight_seen, preflight) = mpsc::channel();
    let wire = thread::spawn(move || {
        // Keep the outdated daemon, but never give it a verifiable signal target.
        let mut conn = accepted_pid(listener, protocol::VERSION, 1, 1);
        list_released.recv_timeout(WAIT).unwrap();
        empty_list(&mut conn);
        let Some(Request::List { request_id }) = request(&mut conn) else {
            panic!("expected the restart preflight List")
        };
        preflight_seen.send(()).unwrap();
        // An ordinary inventory can create attach work while Checking. The
        // next request must be our fence List, not an eager Attach.
        let live = reconciliation::mock_live(dormant, 0);
        list(&mut conn, vec![live.clone()]);
        list(&mut conn, vec![live.clone()]);
        reply(
            &mut conn,
            Wire::Sessions {
                request_id,
                // More live sessions than confirmed: abort and resume attachment.
                sessions: vec![live],
            },
        );
        let (id, uuid) = reconciliation::attachment(&mut conn);
        assert_eq!(uuid, dormant);
        reconciliation::attached(&mut conn, id, uuid, 0);
        while let Some(request) = request(&mut conn) {
            assert!(
                !matches!(request, Request::Spawn { .. }),
                "a rejected launch reached the daemon"
            );
        }
    });
    // Another executable makes the fixture daemon outdated.
    let mut client = Client::open_inner(&f.home, None, Some("/usr/bin/true".into()));
    let (snapshot, ..) = client.snapshot(|s| s.daemon_outdated && !s.projects.is_empty());
    let project = snapshot.projects[0].id;
    let (create, created) = client
        .workspace
        .create_session(project, f.project.clone(), 1)
        .unwrap();
    let (probing, pending) = client.workspace.create_session(project, child, 1).unwrap();
    let restart = client
        .workspace
        .restart_daemon(snapshot.daemon_generation, 0)
        .unwrap();
    // Both wait for the first List; replay runs create, then restart, then the
    // Launch that create queued.
    release_list.send(()).unwrap();
    assert!(matches!(client.result(create), Err(Error::DaemonUpdating)));
    assert!(matches!(client.result(probing), Err(Error::DaemonUpdating)));
    fs::write(f.home.join("released"), []).unwrap();
    preflight.recv_timeout(WAIT).unwrap();
    client.workspace.runtime().list_sessions().unwrap();
    client.snapshot(|s| s.daemon_updating && s.daemon_alive_sessions == 1);

    let rename = client
        .workspace
        .rename_session(dormant, "later".into())
        .unwrap();
    let bypass = client.workspace.set_window_visible(true).unwrap();
    assert_eq!(client.result(bypass).unwrap(), Outcome::Done);
    assert!(
        command_results(&mut client, &[rename, restart]).is_empty(),
        "a command finished during the restart preflight"
    );
    client.workspace.runtime().list_sessions().unwrap();
    assert!(matches!(
        client.result(restart),
        Err(Error::Runtime(RuntimeError::DaemonChanged))
    ));
    assert_eq!(client.result(rename).unwrap(), Outcome::Done);
    client.snapshot(|s| session(s, dormant).is_some_and(|s| s.core_id.is_some()));
    assert!(row(&f.home, created).error.is_some());
    assert!(
        !store::Store::open_at(&f.home)
            .unwrap()
            .0
            .load()
            .unwrap()
            .sessions
            .iter()
            .any(|s| s.id == model::uuid_text(&pending))
    );
    drop(client);
    wire.join().unwrap();
}

#[test]
fn cancelling_directory_checks_retires_running_and_queued_launches() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    f.warm();
    let mut client = f.open();
    let project = client.project(&f.project);
    let child = f.project.join("child");
    fs::create_dir(&child).unwrap();
    script(
        &f.bin.join("git"),
        r#": >"$HOME/checking"; while [ ! -e "$HOME/released" ]; do /bin/sleep .01; done; exit 1"#,
    );
    let (opening, uuid) = client
        .workspace
        .create_session(project, child.clone(), 1)
        .unwrap();
    eventually(|| f.home.join("checking").exists());
    let (queued, _) = client
        .workspace
        .create_session(project, child.clone(), 1)
        .unwrap();
    let earlier = client.workspace.validate_directory(project, child).unwrap();
    let latest = client
        .workspace
        .validate_directory(project, f.project.clone())
        .unwrap();
    let close = client.workspace.close_session(uuid).unwrap();
    assert_eq!(client.result(close).unwrap(), Outcome::Done);
    assert!(matches!(client.result(opening), Err(Error::NotFound)));
    assert!(matches!(
        client.result(earlier),
        Err(Error::DirectoryUnverified)
    ));
    assert!(matches!(
        client.result(latest),
        Ok(Outcome::Directory { .. })
    ));
    let removal = client.workspace.remove_project(project).unwrap();
    assert_eq!(client.result(removal).unwrap(), Outcome::Done);
    assert!(matches!(client.result(queued), Err(Error::NotFound)));
    fs::write(f.home.join("released"), []).unwrap();
    // Re-adding the same path waits behind the old probe, even if its id is reused.
    client.project(&f.project);
    assert!(command_results(&mut client, &[opening, queued, earlier, latest]).is_empty());
    let saved = store::Store::open_at(&f.home).unwrap().0.load().unwrap();
    assert!(saved.sessions.is_empty() && remote_list(&f.home).is_empty());
}

#[test]
fn directory_timeout_never_launches_as_a_plain_project_or_blocks_the_workspace() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    f.warm();
    script(
        &f.bin.join("git"),
        r#": >"$HOME/checking"; exec /bin/sleep 8"#,
    );
    let mut client = f.open();
    let (create, _) = client
        .workspace
        .create_session(0, f.project.clone(), 1)
        .unwrap();
    eventually(|| f.home.join("checking").exists());
    let visible = client.workspace.set_window_visible(true).unwrap();
    assert_eq!(client.result(visible).unwrap(), Outcome::Done);
    assert!(command_results(&mut client, &[create]).is_empty());
    assert!(matches!(
        client.result(create),
        Err(Error::DirectoryUnverified)
    ));
    let saved = store::Store::open_at(&f.home).unwrap().0.load().unwrap();
    assert!(
        saved.projects.is_empty() && saved.sessions.is_empty() && remote_list(&f.home).is_empty()
    );
}

#[test]
fn archives_reserve_one_at_a_time_and_commands_wait_behind_a_reservation() {
    let home = temp();
    let f = Fixture::new(home.path());
    f.warm();
    let (mut store, _) = store::Store::open_at(&f.home).unwrap();
    let project = crate::test_support::project(&mut store, &f.project, "Archive", "Archive");
    let first = super::history::exited(&mut store, project, &f.project, 1);
    let second = super::history::exited(&mut store, project, &f.project, 1);
    let kept = super::history::exited(&mut store, project, &f.project, 1);
    drop(store);
    let listener = bind(&f.home);
    let (reserving, reserved) = mpsc::channel();
    let (release, released) = mpsc::channel();
    let peer = thread::spawn(move || {
        let mut conn = accepted_version(
            listener,
            protocol::VERSION,
            0,
            42,
            format!("fixture{}", protocol::RELEASE_SUFFIX),
        );
        let mut reservation = None;
        let mut reservations = Vec::new();
        while let Some(req) = request(&mut conn) {
            match req {
                Request::List { request_id } => reply(
                    &mut conn,
                    Wire::Sessions {
                        request_id,
                        sessions: vec![],
                    },
                ),
                Request::ReserveExited { request_id, uuids } => {
                    // A second reservation before this one resolves would land here.
                    assert!(reservation.replace(request_id).is_none());
                    if reservations.is_empty() {
                        reserving.send(()).unwrap();
                        released.recv_timeout(WAIT).unwrap();
                    }
                    reservations.push(uuids);
                    reply(
                        &mut conn,
                        Wire::Sessions {
                            request_id,
                            sessions: vec![],
                        },
                    );
                }
                Request::ResolveExited {
                    reservation: token,
                    commit: true,
                    ..
                } => assert_eq!(Some(token), reservation.take()),
                other => panic!("unexpected {other:?}"),
            }
        }
        assert!(reservation.is_none());
        reservations
    });
    let mut client = f.open();
    let archive_first = client
        .workspace
        .finish_exited(vec![(first, 1)], false)
        .unwrap();
    reserved.recv_timeout(WAIT).unwrap();
    let archive_second = client
        .workspace
        .finish_exited(vec![(second, 1)], false)
        .unwrap();
    let rename = client
        .workspace
        .rename_session(kept, "later".into())
        .unwrap();
    let bypass = client.workspace.set_system_metrics(false).unwrap();
    assert_eq!(client.result(bypass).unwrap(), Outcome::Done);
    assert!(
        command_results(&mut client, &[archive_first, archive_second, rename]).is_empty(),
        "a command finished during the reservation"
    );
    release.send(()).unwrap();
    assert_done_in_order(&mut client, &[archive_first, archive_second, rename]);
    assert!(row(&f.home, first).archived.is_some());
    assert!(row(&f.home, second).archived.is_some());
    assert!(row(&f.home, kept).archived.is_none());
    client.workspace.close();
    assert_eq!(peer.join().unwrap(), [vec![first], vec![second]]);
}

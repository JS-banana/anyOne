use super::*;
use crate::agents::LaunchError;
use crate::state::commands::insert_session;

const VENDOR: &str = "01234567-89ab-4cde-8abc-0123456789ab";

fn add_project(store: &mut store::Store, root: &Path, name: &str) -> i64 {
    store
        .insert_project(&store::ProjectFields {
            key: name.into(),
            name: name.into(),
            root_path: root.to_str().unwrap().into(),
            git_common_dir: None,
            sort_order: 0,
            created_at: 1,
        })
        .unwrap()
}

fn exited(store: &mut store::Store, project: i64, cwd: &Path, profile: i64) -> Uuid {
    let uuid = io::new_uuid().unwrap();
    let id = model::uuid_text(&uuid);
    let status = store::SessionStatus {
        state: "Exited",
        unread: true,
        last_active_at: 2,
    };
    store
        .insert_session(&store::NewSession {
            id,
            project_id: project,
            cwd: cwd.to_str().unwrap(),
            launch: store::SessionLaunch::Profile(profile),
            status,
            created_at: 1,
        })
        .unwrap();
    store.record_dispatch(id, 1, None).unwrap();
    store.record_exit(id, status, Some(0), None, None).unwrap();
    uuid
}

fn history(client: &mut Client, first: Option<i64>, filter: &str) -> Vec<ArchivedSession> {
    let request = client.workspace.list_history(first, filter.into()).unwrap();
    match client.wait(
        |event| matches!(event, Seen::History(id, _) | Seen::Command(id, _) if *id == request),
    ) {
        Seen::History(_, rows) => rows,
        event => panic!("expected history, got {event:?}"),
    }
}

#[test]
fn closed_history_reopens_dormant_and_uses_the_existing_focus_recovery() {
    let home = temp();
    let f = Fixture::new(home.path());
    f.warm();
    let (mut store, _) = store::Store::open_at(&f.home).unwrap();
    let project = add_project(&mut store, &f.project, "恢复项目");
    let cases = [
        (
            "claude",
            1,
            ".claude/projects/test/claude.jsonl",
            Some(b"{}\n".as_slice()),
            false,
        ),
        (
            "codex",
            2,
            ".codex/sessions/rollout.jsonl",
            Some(b"{}\n".as_slice()),
            false,
        ),
        (
            "claude",
            1,
            ".claude/projects/test/empty.jsonl",
            Some(b"".as_slice()),
            true,
        ),
        ("codex", 2, ".codex/sessions/missing.jsonl", None, true),
    ];
    let launches: Vec<_> = cases
        .into_iter()
        .map(|(agent, profile, path, bytes, fresh)| {
            let uuid = exited(&mut store, project, &f.project, profile);
            let path = f.home.join(path);
            if let Some(bytes) = bytes {
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(&path, bytes).unwrap();
            }
            store
                .bind_vendor_session(model::uuid_text(&uuid), Some(VENDOR), path.to_str())
                .unwrap();
            (uuid, agent, fresh)
        })
        .collect();
    let without_id = exited(&mut store, project, &f.project, 1);
    let missing_cwd = exited(&mut store, project, &f.project.join("missing"), 1);
    drop(store);

    let listener = bind(&f.home);
    let wire_launches = launches.clone();
    let wire = thread::spawn(move || {
        let mut conn = accepted(listener, protocol::VERSION, 0);
        empty_list(&mut conn);
        for (expected, agent, fresh) in wire_launches {
            let Request::Spawn {
                request_id,
                uuid,
                argv,
                ..
            } = request(&mut conn).unwrap()
            else {
                panic!("expected on-demand spawn")
            };
            assert_eq!(uuid, expected);
            assert!(argv[0].ends_with(&format!("/bin/{agent}")));
            match (agent, fresh) {
                ("claude", false) => assert!(argv.ends_with(&["--resume".into(), VENDOR.into()])),
                ("claude", true) => assert!(
                    argv.ends_with(&["--session-id".into(), model::uuid_text(&uuid).into()])
                ),
                ("codex", false) => assert_eq!(&argv[1..3], ["resume", VENDOR]),
                ("codex", true) => {
                    assert_eq!(&argv[1..3], ["-m", "gpt-6.2-sol"]);
                    assert!(!argv.iter().any(|arg| arg == "resume" || arg == VENDOR));
                }
                _ => unreachable!(),
            }
            reply(
                &mut conn,
                Wire::Error {
                    request_id,
                    code: ErrorCode::System,
                    message: "fixture does not spawn".into(),
                },
            );
        }
        assert!(request(&mut conn).is_none());
    });
    let mut client = f.open();
    client.snapshot(|s| s.daemon_alive_sessions_valid);
    for (uuid, _, _) in launches
        .iter()
        .copied()
        .chain([(without_id, "", true), (missing_cwd, "", true)])
    {
        let request = client.workspace.close_session(uuid).unwrap();
        assert_eq!(client.result(request).unwrap(), Outcome::Done);
    }
    client.snapshot(|s| s.has_archived_sessions && s.sessions.is_empty());
    let rows = history(&mut client, Some(project), "");
    assert_eq!(rows.len(), 6);
    assert!(
        rows.iter()
            .all(|row| row.project_id == project && row.project_name == "恢复项目")
    );
    assert!(
        rows.iter()
            .find(|row| row.uuid == without_id)
            .unwrap()
            .starts_new_conversation
    );
    for (uuid, _, fresh) in launches {
        assert_eq!(
            rows.iter()
                .find(|row| row.uuid == uuid)
                .unwrap()
                .starts_new_conversation,
            fresh
        );
        for _ in 0..2 {
            let request = client.workspace.reopen_session(Some(uuid)).unwrap();
            assert_eq!(client.result(request).unwrap(), Outcome::Session(uuid));
        }
        let (snap, ..) = client
            .snapshot(|s| session(s, uuid).is_some_and(|s| s.lifecycle == Lifecycle::Dormant));
        let revived = session(&snap, uuid).unwrap();
        assert_eq!(revived.project_id, project);
        assert!(
            revived.core_id.is_none()
                && !revived.unread
                && snap.focused.is_none_or(|id| id != uuid)
        );
        assert_eq!(snap.sessions.iter().filter(|s| s.uuid == uuid).count(), 1);
        let focus = client.workspace.focus(uuid).unwrap();
        assert!(matches!(
            client.result(focus),
            Err(Error::Runtime(RuntimeError::System))
        ));
    }
    let reopen = client.workspace.reopen_session(Some(missing_cwd)).unwrap();
    assert_eq!(
        client.result(reopen).unwrap(),
        Outcome::Session(missing_cwd)
    );
    let focus = client.workspace.focus(missing_cwd).unwrap();
    assert!(matches!(
        client.result(focus),
        Err(Error::Launch(LaunchError::CwdUnavailable))
    ));
    assert_eq!(
        row(&f.home, missing_cwd).error.as_deref(),
        Some("会话原来的工作目录不可用")
    );
    let request = client
        .workspace
        .reopen_session(Some(io::new_uuid().unwrap()))
        .unwrap();
    assert!(matches!(client.result(request), Err(Error::NotFound)));
    drop(client);
    wire.join().unwrap();
}

#[test]
fn latest_and_group_order_use_the_full_history_across_projects() {
    let home = temp();
    let f = Fixture::new(home.path());
    f.warm();
    let (mut store, _) = store::Store::open_at(&f.home).unwrap();
    let first = add_project(&mut store, &f.project, "一组");
    let second = add_project(&mut store, &f.project, "二组");
    let third = add_project(&mut store, &f.project, "三组");
    let mut archived = Vec::new();
    for (project, at, title) in [
        (first, 1, "中文"),
        (second, 2, "中文"),
        (first, 3, "其他"),
        (third, 4, "中文"),
    ] {
        let uuid = exited(&mut store, project, &f.project, 1);
        let id = model::uuid_text(&uuid);
        store.set_session_title(id, Some(title), true).unwrap();
        store.archive_session(id, at).unwrap();
        archived.push(uuid);
    }
    drop(store);
    let mut client = f.open();
    client.snapshot(|s| s.has_archived_sessions && s.sessions.is_empty());
    let projects = |items: Vec<ArchivedSession>| {
        items
            .into_iter()
            .map(|row| row.project_id)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        projects(history(&mut client, None, "中文")),
        [third, first, second]
    );
    assert_eq!(projects(history(&mut client, None, "一组")), [first, first]);
    assert_eq!(
        projects(history(&mut client, Some(second), "cLaUdE")),
        [second, third, first, first]
    );
    assert_eq!(
        projects(history(&mut client, Some(second), "")),
        [second, third, first, first]
    );
    let reopen = client.workspace.reopen_session(None).unwrap();
    assert_eq!(
        client.result(reopen).unwrap(),
        Outcome::Session(archived[3])
    );
    let remove = client.workspace.remove_project(first).unwrap();
    assert_eq!(client.result(remove).unwrap(), Outcome::Done);
    assert_eq!(projects(history(&mut client, None, "")), [second]);
    let reopen = client.workspace.reopen_session(None).unwrap();
    assert_eq!(
        client.result(reopen).unwrap(),
        Outcome::Session(archived[1])
    );
    client.snapshot(|s| !s.has_archived_sessions && s.sessions.len() == 2);
    let reopen = client.workspace.reopen_session(None).unwrap();
    assert!(matches!(client.result(reopen), Err(Error::NotFound)));
}

#[test]
fn close_dormant_after_startup_archives_immediately_with_no_daemon_or_an_empty_replacement() {
    for replacement in [false, true] {
        let home = temp();
        let f = Fixture::new(home.path());
        f.warm();
        let (mut store, _) = store::Store::open_at(&f.home).unwrap();
        let project = add_project(&mut store, &f.project, "closed");
        let uuid = io::new_uuid().unwrap();
        insert_session(
            &mut store,
            uuid,
            project,
            &f.project,
            store::SessionLaunch::Profile(5),
            Lifecycle::Dormant,
            None,
        )
        .unwrap();
        drop(store);
        let peer = replacement.then(|| {
            let listener = bind(&f.home);
            thread::spawn(move || {
                let mut conn = accepted(listener, protocol::VERSION, 0);
                empty_list(&mut conn);
                assert!(
                    request(&mut conn).is_none(),
                    "the initial empty List is sufficient"
                );
            })
        });
        let mut client = f.open();
        client.snapshot(|s| s.daemon_alive_sessions_valid);
        let request = client.workspace.close_session(uuid).unwrap();
        assert_eq!(client.result(request).unwrap(), Outcome::Done);
        assert!(row(&f.home, uuid).archived.is_some());
        drop(client);
        if let Some(peer) = peer {
            peer.join().unwrap();
        }
    }
}

#[test]
fn reopened_sessions_keep_the_same_order_as_cold_start() {
    let home = temp();
    let f = Fixture::new(home.path());
    f.warm();
    let (mut store, _) = store::Store::open_at(&f.home).unwrap();
    let project = add_project(&mut store, &f.project, "order");
    let a = Uuid::new(*b"aaaaaaaa-bbbb-4ccc-8ddd-000000000001").unwrap();
    let b = Uuid::new(*b"aaaaaaaa-bbbb-4ccc-8ddd-000000000002").unwrap();
    for uuid in [b, a] {
        store
            .insert_session(&store::NewSession {
                id: model::uuid_text(&uuid),
                project_id: project,
                cwd: f.project.to_str().unwrap(),
                launch: store::SessionLaunch::Profile(5),
                status: store::SessionStatus {
                    state: "Dormant",
                    unread: false,
                    last_active_at: 1,
                },
                created_at: 1,
            })
            .unwrap();
    }
    drop(store);
    let ids = |s: &WorkspaceSnapshot| s.sessions.iter().map(|s| s.uuid).collect::<Vec<_>>();
    let mut client = f.open();
    let (initial, ..) = client.snapshot(|s| s.sessions.len() == 2);
    assert_eq!(ids(&initial), [a, b]);
    let close = client.workspace.close_session(a).unwrap();
    client.result(close).unwrap();
    let reopen = client.workspace.reopen_session(Some(a)).unwrap();
    client.result(reopen).unwrap();
    let (current, ..) = client.snapshot(|s| s.history_revision == 2);
    drop(client);
    let mut client = f.open();
    let (cold, ..) = client.snapshot(|s| s.sessions.len() == 2);
    assert_eq!(ids(&current), ids(&cold));
    assert_eq!(ids(&cold), [a, b]);
}

#[test]
fn reopening_a_failed_launch_preserves_the_session_marker_check() {
    use crate::{io::test_support::session_marker_child, observe::SessionProcess};
    struct OldProcess(std::process::Child);
    impl Drop for OldProcess {
        fn drop(&mut self) {
            drop(self.0.stdin.take());
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    f.warm();
    let mut store = store::Store::open_at(&f.home).unwrap().0;
    let project = add_project(&mut store, &f.project, "uncertain");
    let uuid = io::new_uuid().unwrap();
    let id = model::uuid_text(&uuid);
    insert_session(
        &mut store,
        uuid,
        project,
        &f.project,
        store::SessionLaunch::Profile(5),
        Lifecycle::Starting,
        None,
    )
    .unwrap();
    store.record_dispatch(id, 1, None).unwrap();
    store.mark_spawn_uncertain(id).unwrap();
    store
        .record_launch_failure(id, "lost Spawned reply", 2)
        .unwrap();
    store.archive_session(id, 3).unwrap();
    let observed = exited(&mut store, project, &f.project, 5);
    store
        .archive_session(model::uuid_text(&observed), 4)
        .unwrap();
    let saved = store.load().unwrap();
    let mut state = model::State::new(
        store,
        saved,
        Arc::new(daemon.runtime(Box::new(|_, _| {}))),
        Arc::default(),
        f.home.clone(),
        Arc::new(|_| {}),
    );
    let _old = OldProcess(session_marker_child(id));
    eventually(|| {
        matches!(
            crate::observe::session_process(uuid.as_bytes()),
            Ok(SessionProcess::Running)
        )
    });
    state.reopen_session(Some(uuid)).unwrap();
    let s = &state.sessions[0];
    assert_eq!(s.row.dispatched_at, Some(1));
    assert!(!s.row.spawn_uncertain);
    state.command(1, Action::Focus(uuid, Instant::now()));
    state.tick_recovery();
    assert!(state.recovery.is_some() && remote_list(&f.home).is_empty());

    state.scan_session = |_| panic!("an observed exit must not scan processes");
    state.reopen_session(Some(observed)).unwrap();
    state.command(2, Action::Focus(observed, Instant::now()));
    state.tick_recovery();
    assert_eq!(remote_list(&f.home)[0].uuid, observed);
}

#[test]
fn reopening_checks_an_adopted_fingerprint_before_an_unavailable_cwd() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    f.warm();
    let mut store = store::Store::open_at(&f.home).unwrap().0;
    let project = add_project(&mut store, &f.project, "adopted");
    let uuid = io::new_uuid().unwrap();
    let pid = std::process::id();
    let started = crate::observe::start_time(pid as i32).unwrap().unwrap();
    insert_session(
        &mut store,
        uuid,
        project,
        &f.project.join("gone"),
        store::SessionLaunch::Profile(5),
        Lifecycle::Dormant,
        Some((pid, started)),
    )
    .unwrap();
    let id = model::uuid_text(&uuid);
    store.archive_session(id, 1).unwrap();
    drop(store);
    let mut client = f.open();
    let reopen = client.workspace.reopen_session(Some(uuid)).unwrap();
    assert_eq!(client.result(reopen).unwrap(), Outcome::Session(uuid));
    let focus = client.workspace.focus(uuid).unwrap();
    assert!(matches!(
        client.result(focus),
        Err(Error::OldProcessRunning)
    ));
    assert!(remote_list(&f.home).is_empty());
    let saved = row(&f.home, uuid);
    assert_eq!((saved.pid, saved.started), (Some(pid), Some(started)));
}

#[test]
fn continue_exited_waits_for_release_and_only_focus_resumes_the_same_conversation() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    // A real PTY and daemon with a small, fully isolated executable fixture.
    script(
        &f.bin.join("claude"),
        r#"
        if [ "$1" = "--resume" ]; then
            printf '%s' "$2" > "$HOME/resumed"
            printf 'continued'
            exit 6
        fi
        dir="$HOME/.claude/projects/$(printf '%s' "$PWD" | /usr/bin/sed 's/[^a-zA-Z0-9]/-/g')"
        /bin/mkdir -p "$dir"
        printf '{}\n' > "$dir/$ANYONE_SESSION_ID.jsonl"
        printf '\033[?1049hworking'
        exit 0
    "#,
    );
    f.warm();
    let mut client = f.open();
    let project = client.project(&f.project);
    let id = client.launch(&f.project, project, 1);
    let (first, ..) =
        client.snapshot(|s| session(s, id).is_some_and(|s| s.last_exit_code == Some(0)));
    let ended = session(&first, id).unwrap();
    assert!(ended.exit_screen_empty);
    let run = ended.finished_run.unwrap();
    assert!(run > 0 && run / 1000 <= ended.last_active_at);
    let request = client
        .workspace
        .finish_exited(vec![(id, run)], true)
        .unwrap();
    assert_eq!(client.result(request).unwrap(), Outcome::Session(id));
    assert!(remote_list(&f.home).iter().all(|s| s.uuid != id));
    assert_eq!(row(&f.home, id).state, "Dormant");
    assert!(!f.home.join("resumed").exists());
    let focus = client.workspace.focus(id).unwrap();
    assert_eq!(client.result(focus).unwrap(), Outcome::Done);
    let (second, ..) =
        client.snapshot(|s| session(s, id).is_some_and(|s| s.last_exit_code == Some(6)));
    let continued = session(&second, id).unwrap();
    assert_eq!(
        fs::read_to_string(f.home.join("resumed")).unwrap(),
        model::uuid_text(&id)
    );
    assert_ne!(continued.finished_run, Some(run));
    assert!(!continued.exit_screen_empty);
    assert!(
        client
            .workspace
            .runtime()
            .screen_text(continued.core_id.unwrap())
            .unwrap()
            .contains("continued")
    );
    let stale = client
        .workspace
        .finish_exited(vec![(id, run)], false)
        .unwrap();
    assert!(matches!(client.result(stale), Err(Error::Invalid)));
    assert!(!row(&f.home, id).closing);
}

#[test]
fn batch_archive_requires_a_matching_project_and_only_observed_finished_runs() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    f.warm();
    let mut store = store::Store::open_at(&f.home).unwrap().0;
    let p = add_project(&mut store, &f.project, "Atlas");
    let other = add_project(&mut store, &f.home, "Other");
    let first = exited(&mut store, p, &f.project, 1);
    let shell = exited(&mut store, p, &f.project, 5);
    let second = exited(&mut store, other, &f.home, 2);
    drop(store);
    let mut client = f.open();
    client.snapshot(|s| s.daemon_alive_sessions_valid);
    let live = client.launch(&f.project, p, 2);
    for (targets, reopen) in [
        (vec![], false),
        (vec![(first, 1), (live, 1)], false),
        (vec![(first, 1), (second, 1)], false),
        (vec![(first, 1), (first, 1)], false),
        (vec![(first, 1), (shell, 1)], true),
        (vec![(shell, 1)], true),
        (vec![(first, 2)], true),
    ] {
        let request = client.workspace.finish_exited(targets, reopen).unwrap();
        assert!(matches!(client.result(request), Err(Error::Invalid)));
        assert!(!row(&f.home, first).closing);
    }
    let request = client
        .workspace
        .finish_exited(vec![(first, 1), (shell, 1)], false)
        .unwrap();
    assert_eq!(client.result(request).unwrap(), Outcome::Done);
    assert_eq!(history(&mut client, Some(p), "").len(), 2);
    assert!(row(&f.home, live).pid.is_some());
    assert!(!row(&f.home, second).closing);
    let request = client
        .workspace
        .finish_exited(vec![(second, 1)], true)
        .unwrap();
    assert_eq!(client.result(request).unwrap(), Outcome::Session(second));
    assert_eq!(row(&f.home, second).state, "Dormant");
}

#[test]
fn final_frame_uses_process_exit_not_program_error_or_the_current_viewport() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    script(
        &f.bin.join("codex"),
        r#"
        printf 'primary result\033[?1049h\033]7501;state=error:app=codex\007'
        IFS= read -r done
        kill -TERM "$$"
    "#,
    );
    f.warm();
    let mut client = f.open();
    let p = client.project(&f.project);
    let id = client.launch(&f.project, p, 2);
    let (running, ..) = client.snapshot(|s| {
        session(s, id).is_some_and(|s| s.lifecycle == Lifecycle::Error && s.pid.is_some())
    });
    let current = session(&running, id).unwrap();
    assert_eq!(current.finished_run, None);
    let stale = client.workspace.finish_exited(vec![(id, 1)], true).unwrap();
    assert!(matches!(client.result(stale), Err(Error::Invalid)));
    client
        .workspace
        .runtime()
        .write(current.core_id.unwrap(), b"\n")
        .unwrap();
    let (ended, ..) = client
        .snapshot(|s| session(s, id).is_some_and(|s| s.last_exit_signal == Some(libc::SIGTERM)));
    let last = session(&ended, id).unwrap();
    assert!(last.finished_run.is_some());
    assert!(!last.exit_screen_empty);
    assert!(
        client
            .workspace
            .runtime()
            .screen_text(last.core_id.unwrap())
            .unwrap()
            .contains("primary result")
    );
}

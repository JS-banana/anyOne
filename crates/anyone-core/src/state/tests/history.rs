use super::*;
use crate::agents::LaunchError;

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

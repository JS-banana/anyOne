use super::*;
use crate::agents::LaunchError;
use crate::state::commands::insert_session;

const VENDOR: &str = "01234567-89ab-4cde-8abc-0123456789ab";

fn add_project(store: &mut store::Store, root: &Path, name: &str) -> i64 {
    crate::test_support::project(store, root, name, name)
}

pub(super) fn exited(store: &mut store::Store, project: i64, cwd: &Path, profile: i64) -> Uuid {
    let uuid = crate::test_support::uuid();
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
        ("claude", 1, format!(".claude/projects/test/{VENDOR}.jsonl"), Some(serde_json::json!({"type":"user","sessionId":VENDOR,"cwd":f.project}).to_string()), false),
        ("codex", 2, format!(".codex/sessions/rollout-old-{VENDOR}.jsonl"), Some(serde_json::json!({"type":"session_meta","payload":{"id":VENDOR,"cwd":f.project,"source":"cli"}}).to_string()), false),
        ("claude", 1, ".claude/projects/test/empty.jsonl".into(), Some(String::new()), true),
        ("codex", 2, ".codex/sessions/missing.jsonl".into(), None, true),
    ];
    let launches: Vec<_> = cases
        .into_iter()
        .map(|(agent, profile, path, bytes, unavailable)| {
            let uuid = exited(&mut store, project, &f.project, profile);
            let path = f.home.join(path);
            if let Some(bytes) = bytes {
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(&path, bytes).unwrap();
            }
            store
                .bind_vendor_session(model::uuid_text(&uuid), Some(VENDOR), path.to_str())
                .unwrap();
            (uuid, agent, unavailable)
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
        for (expected, agent, unavailable) in wire_launches {
            if unavailable {
                continue;
            }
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
            match agent {
                "claude" => assert!(argv.ends_with(&["--resume".into(), VENDOR.into()])),
                "codex" => assert_eq!(&argv[1..3], ["resume", VENDOR]),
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
    assert_eq!(
        rows.iter().find(|r| r.uuid == without_id).unwrap().recovery,
        RecoveryPlan::Fresh
    );
    assert_eq!(
        rows.iter()
            .find(|r| r.uuid == missing_cwd)
            .unwrap()
            .recovery,
        RecoveryPlan::DirectoryUnavailable
    );
    for (uuid, _, unavailable) in launches {
        let item = rows.iter().find(|r| r.uuid == uuid).unwrap();
        assert_eq!(item.cwd, f.project.to_str().unwrap());
        assert_eq!(
            item.recovery,
            if unavailable {
                RecoveryPlan::Unverified
            } else {
                RecoveryPlan::Resume
            }
        );
        if unavailable {
            let request = client.workspace.reopen_session(Some(uuid)).unwrap();
            assert!(matches!(client.result(request), Err(Error::Launch(_))));
            assert!(row(&f.home, uuid).archived.is_some());
            continue;
        }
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
    assert!(matches!(
        client.result(reopen),
        Err(Error::Launch(LaunchError::CwdUnavailable))
    ));
    assert!(row(&f.home, missing_cwd).archived.is_some());
    let request = client
        .workspace
        .reopen_session(Some(crate::test_support::uuid()))
        .unwrap();
    assert!(matches!(client.result(request), Err(Error::NotFound)));
    drop(client);
    wire.join().unwrap();
}

#[test]
fn agents_reattach_then_resume_their_verified_history_once_on_focus() {
    // Only the first invocation creates a transcript. Codex and agy also keep
    // the identifying descriptor open for the real process ownership probe.
    let fixture = r#"
        set -eu
        [ -t 0 ] && [ -t 1 ] && [ -t 2 ] || exit 9
        id="$ANYONE_SESSION_ID"
        if [ ! -e "$HOME/starts" ]; then
            case "${0##*/}" in
                claude)
                    dir="$HOME/.claude/projects/test"
                    /bin/mkdir -p "$dir"
                    printf '{"type":"user","sessionId":"%s","cwd":"%s"}\n' "$id" "$PWD" > "$dir/$id.jsonl"
                    ;;
                pi)
                    dir="$HOME/.pi/agent/sessions/test"
                    /bin/mkdir -p "$dir"
                    printf '{"type":"session","id":"%s","cwd":"%s"}\n' "$id" "$PWD" > "$dir/date_$id.jsonl"
                    ;;
                codex)
                    dir="$HOME/.codex/sessions"
                    /bin/mkdir -p "$dir"
                    log="$dir/rollout-test-VENDOR.jsonl"
                    printf '{"type":"session_meta","payload":{"id":"VENDOR","cwd":"%s","source":"cli"}}\n' "$PWD" > "$log"
                    exec 3< "$log"
                    ;;
                agy)
                    dir="$HOME/.gemini/antigravity-cli"
                    log="$dir/brain/VENDOR/.system_generated/logs"
                    /bin/mkdir -p "$dir/conversations" "$log"
                    printf '{"type":"USER_INPUT","cwd":"%s"}\n' "$PWD" > "$log/transcript.jsonl"
                    printf fixture > "$dir/conversations/VENDOR.db"
                    exec 3< "$dir/conversations/VENDOR.db"
                    ;;
            esac
        fi
        IFS='|'
        printf '%s|%s|%s|%s\n' "$$" "$id" "$PWD" "$*" >> "$HOME/starts"
        printf 'ready\n'
        IFS= read -r hold
    "#.replace("VENDOR", VENDOR);

    for (profile, agent) in [(1, "claude"), (2, "codex"), (3, "agy"), (4, "pi")] {
        let daemon = Embedded::new();
        let f = Fixture::new(&daemon.home.path().canonicalize().unwrap());
        let cwd = f.project.join("nested folder");
        fs::create_dir(&cwd).unwrap();
        script(&f.bin.join(agent), &fixture);
        f.warm();
        let mut client = f.open();
        let project = client.project(&f.project);
        let uuid = client.launch(&cwd, project, profile);
        let id = model::uuid_text(&uuid);
        client.wait(|e| matches!(e, Seen::VendorRoundDrained(v) if *v == uuid));
        let started = row(&f.home, uuid);
        let pid = started.pid.unwrap();
        assert!(started.started.is_some());
        let starts = f.home.join("starts");
        let launches = |count| {
            eventually(|| {
                fs::read_to_string(&starts).is_ok_and(|s| s.matches('\n').count() >= count)
            });
            fs::read_to_string(&starts).unwrap()
        };
        let first = launches(1);
        assert_eq!(first.lines().count(), 1, "{agent}");
        let prefix = |pid| format!("{pid}|{id}|{}|", cwd.display());
        let args = first
            .strip_prefix(&prefix(pid))
            .unwrap()
            .strip_suffix('\n')
            .unwrap();
        let resumed = match agent {
            "claude" => {
                assert_eq!(args, format!("--session-id|{id}"));
                format!("--resume|{id}")
            }
            "codex" => format!("resume|{VENDOR}|{args}"),
            "agy" => format!("{args}|--conversation|{VENDOR}"),
            "pi" => {
                assert!(args.ends_with(&format!("--session-id|{id}")));
                args.to_owned()
            }
            _ => unreachable!(),
        };
        let change = client
            .workspace
            .update_profile(profile, crate::profile::Field::Model, "after".into())
            .unwrap();
        client.result(change).unwrap();
        drop(client);

        let mut client = f.open();
        let (snapshot, ..) = client
            .snapshot(|s| session(s, uuid).is_some_and(|s| s.replay_truncated == Some(false)));
        let attached = session(&snapshot, uuid).unwrap();
        assert_eq!(
            (attached.pid, attached.pid_started_at),
            (Some(pid), started.started)
        );
        assert_eq!(attached.agent_kind, agent);
        let close = client.workspace.close_session(uuid).unwrap();
        assert_eq!(client.result(close).unwrap(), Outcome::Done);
        client.snapshot(|s| s.has_archived_sessions && s.sessions.is_empty());
        let rows = history(&mut client, Some(project), "");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].uuid, uuid);
        assert_eq!(rows[0].recovery, RecoveryPlan::Resume, "{agent}");

        let reopen = client.workspace.reopen_session(Some(uuid)).unwrap();
        assert_eq!(client.result(reopen).unwrap(), Outcome::Session(uuid));
        assert_eq!(row(&f.home, uuid).state, "Dormant");
        assert!(remote_list(&f.home).is_empty());
        assert_eq!(fs::read_to_string(&starts).unwrap(), first);
        let first_focus = client.workspace.focus(uuid).unwrap();
        let repeated = client.workspace.focus(uuid).unwrap();
        for request in [first_focus, repeated] {
            assert_eq!(client.result(request).unwrap(), Outcome::Done);
        }
        let new = row(&f.home, uuid);
        assert_ne!((new.pid, new.started), (started.pid, started.started));
        let expected = format!("{first}{}{resumed}\n", prefix(new.pid.unwrap()));
        assert_eq!(launches(2), expected, "{agent}");
        let live = remote_list(&f.home);
        assert_eq!(live.len(), 1);
        assert_eq!(live[0].uuid, uuid);
        assert!(live[0].exit.is_none());
    }
}

#[test]
fn stale_history_and_latest_requests_cannot_unarchive_an_unverified_conversation() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    f.warm();
    let mut store = store::Store::open_at(&f.home).unwrap().0;
    let project = add_project(&mut store, &f.project, "history");
    let uuid = exited(&mut store, project, &f.project, 1);
    let path = f
        .home
        .join(format!(".claude/projects/example/{VENDOR}.jsonl"));
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(
        &path,
        format!("{{\"type\":\"user\",\"sessionId\":\"{VENDOR}\"}}\n"),
    )
    .unwrap();
    store
        .bind_vendor_session(model::uuid_text(&uuid), Some(VENDOR), path.to_str())
        .unwrap();
    store.archive_session(model::uuid_text(&uuid), 99).unwrap();
    drop(store);
    let mut client = f.open();
    assert_eq!(
        history(&mut client, None, "")[0].recovery,
        RecoveryPlan::Resume
    );
    let moved = path.with_extension("moved");
    fs::rename(&path, &moved).unwrap();
    for target in [Some(uuid), None] {
        let action = client.workspace.reopen_session(target).unwrap();
        assert!(matches!(client.result(action), Err(Error::Launch(_))));
        assert_eq!(row(&f.home, uuid).archived, Some(99));
        assert!(remote_list(&f.home).is_empty());
    }
    fs::rename(moved, path).unwrap();
    let retry = client.workspace.reopen_session(None).unwrap();
    assert_eq!(client.result(retry).unwrap(), Outcome::Session(uuid));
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
        let uuid = crate::test_support::uuid();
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

struct OldProcess(std::process::Child);
impl Drop for OldProcess {
    fn drop(&mut self) {
        drop(self.0.stdin.take());
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
#[test]
fn a_verified_session_marker_blocks_archive_and_dormant_recovery_without_a_pty() {
    use crate::test_support::session_marker_child;
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    f.warm();
    let mut store = store::Store::open_at(&f.home).unwrap().0;
    let p = add_project(&mut store, &f.project, "Independent");
    let id = exited(&mut store, p, &f.project, 1);
    let other = exited(&mut store, p, &f.project, 4);
    drop(store);
    let mut client = f.open();
    client.snapshot(|s| {
        s.daemon_alive_sessions_valid && session(s, id).is_some_and(|s| !s.remaining_processes)
    });
    // The tool becomes visible only *after* a user could have opened the sheet.
    let child = OldProcess(session_marker_child(model::uuid_text(&id)));
    eventually(|| {
        matches!(
            crate::observe::session_process(id.as_bytes()),
            Ok(crate::observe::SessionProcess::Running)
        )
    });
    let req = client
        .workspace
        .finish_exited(vec![(other, 1), (id, 1)], false)
        .unwrap();
    assert!(matches!(client.result(req), Err(Error::OldProcessRunning)));
    assert!(row(&f.home, other).archived.is_none());
    let req = client.workspace.finish_exited(vec![(id, 1)], true).unwrap();
    assert!(matches!(client.result(req), Err(Error::OldProcessRunning)));
    assert!(row(&f.home, id).archived.is_none());
    client.snapshot(|s| session(s, id).is_some_and(|s| s.remaining_processes));
    client.queued.clear();
    drop(child);
    client.snapshot(|s| session(s, id).is_some_and(|s| !s.remaining_processes));
    let req = client.workspace.finish_exited(vec![(id, 1)], true).unwrap();
    assert_eq!(client.result(req).unwrap(), Outcome::Session(id));
    // Even a completed archive is not permission to race a newly visible tool.
    let _child = OldProcess(session_marker_child(model::uuid_text(&id)));
    eventually(|| {
        matches!(
            crate::observe::session_process(id.as_bytes()),
            Ok(crate::observe::SessionProcess::Running)
        )
    });
    let focus = client.workspace.focus(id).unwrap();
    assert!(matches!(
        client.result(focus),
        Err(Error::OldProcessRunning)
    ));
    assert!(remote_list(&f.home).is_empty());
}

#[test]
fn reopening_a_failed_launch_preserves_the_session_marker_check() {
    use crate::{observe::SessionProcess, test_support::session_marker_child};
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    f.warm();
    let mut store = store::Store::open_at(&f.home).unwrap().0;
    let project = add_project(&mut store, &f.project, "uncertain");
    let uuid = crate::test_support::uuid();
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
    state.restore_archive(uuid).unwrap();
    let s = &state.sessions[0];
    assert_eq!(s.row.dispatched_at, Some(1));
    assert!(!s.row.spawn_uncertain);
    state.command(1, Action::Focus(uuid, Instant::now()));
    state.tick_recovery();
    assert!(state.recovery.is_some() && remote_list(&f.home).is_empty());

    state.scan_session = |_| panic!("an observed exit must not scan processes");
    state.restore_archive(observed).unwrap();
    state.command(2, Action::Focus(observed, Instant::now()));
    state.tick_recovery();
    finish_test_launch(&mut state);
    assert_eq!(remote_list(&f.home)[0].uuid, observed);
}

#[test]
fn reopening_checks_an_adopted_fingerprint_before_an_unavailable_cwd() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    f.warm();
    let mut store = store::Store::open_at(&f.home).unwrap().0;
    let project = add_project(&mut store, &f.project, "adopted");
    let uuid = crate::test_support::uuid();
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
    assert!(matches!(
        client.result(reopen),
        Err(Error::OldProcessRunning)
    ));
    assert_eq!(row(&f.home, uuid).archived, Some(1));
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
        printf '{"sessionId":"%s","type":"user"}\n' "$ANYONE_SESSION_ID" > "$dir/$ANYONE_SESSION_ID.jsonl"
        printf '\033[?1049hworking'
        exit 0
    "#,
    );
    f.warm();
    let mut client = f.open();
    let project = client.project(&f.project);
    let id = client.launch(&f.project, project, 1);
    // The process exit and proof that no writer remains are independent.
    let (first, ..) = client.snapshot(|s| {
        session(s, id).is_some_and(|s| s.last_exit_code == Some(0) && s.exit_screen_empty)
    });
    let ended = session(&first, id).unwrap();
    assert!(!ended.remaining_processes);
    let run = ended.finished_run.unwrap();
    assert!(run > 0 && run / 1000 <= ended.last_active_at);
    let check = client.workspace.inspect_recovery(id, run).unwrap();
    assert_eq!(
        client.result(check).unwrap(),
        Outcome::Recovery(RecoveryPlan::Resume)
    );
    assert!(remote_list(&f.home).iter().any(|s| s.uuid == id));
    let stale = client.workspace.inspect_recovery(id, run + 1).unwrap();
    assert!(matches!(client.result(stale), Err(Error::Invalid)));
    assert!(!f.home.join("resumed").exists());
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
    eventually(|| {
        client
            .workspace
            .runtime()
            .screen_text(last.core_id.unwrap())
            .is_ok_and(|text| text.contains("primary result"))
    });
}

#[test]
fn unobserved_child_keeps_its_pty_across_exit_archive_reopen_and_reattach() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    script(
        &f.bin.join("claude"),
        r#"
        (
            trap '' HUP
            trap 'touch "$HOME/interrupted"' TERM
            touch "$HOME/holder"
            while [ ! -e "$HOME/write" ]; do /bin/sleep .025; done
            : > "$HOME/sent"
            while [ ! -e "$HOME/finish" ]; do /bin/sleep .025; done
        ) &
        while [ ! -e "$HOME/holder" ]; do /bin/sleep .025; done
        printf 'retained output\r\n'
        exit 0
    "#,
    );
    script(&f.bin.join("pi"), "exit 0");
    f.warm();
    let mut client = f.open();
    let project = client.project(&f.project);
    let spare = client.launch(&f.project, project, 4);
    let id = client.launch(&f.project, project, 1);
    let (snap, ..) = client.snapshot(|s| {
        session(s, spare).is_some_and(|s| s.finished_run.is_some())
            && session(s, id).is_some_and(|s| s.remaining_processes && s.last_exit_code == Some(0))
    });
    let child = session(&snap, id).unwrap();
    let run = (id, child.finished_run.unwrap());
    let spare_run = (spare, session(&snap, spare).unwrap().finished_run.unwrap());
    assert!(!child.exit_screen_empty);
    for (runs, reopen) in [(vec![spare_run, run], false), (vec![run], true)] {
        let req = client.workspace.finish_exited(runs, reopen).unwrap();
        assert!(matches!(client.result(req), Err(Error::OldProcessRunning)));
    }
    let req = client.workspace.remove_project(project).unwrap();
    assert!(matches!(client.result(req), Err(Error::ProjectInUse)));
    assert_eq!(remote_list(&f.home).len(), 2);
    assert!(!row(&f.home, id).closing && !row(&f.home, spare).closing);
    fs::write(f.home.join("write"), []).unwrap();
    let core = child.core_id.unwrap();
    eventually(|| f.home.join("sent").exists());
    assert!(
        client
            .workspace
            .runtime()
            .screen_text(core)
            .unwrap()
            .contains("retained output")
    );
    client.workspace.close();
    let mut client = f.open();
    client.snapshot(|s| {
        session(s, id).is_some_and(|s| s.remaining_processes && !s.exit_screen_empty)
    });
    let req = client.workspace.focus(id).unwrap();
    client.result(req).unwrap();
    let (replayed, ..) = client
        .snapshot(|s| session(s, id).is_some_and(|s| s.core_id.is_some() && s.remaining_processes));
    let core = session(&replayed, id).unwrap().core_id.unwrap();
    eventually(|| {
        client
            .workspace
            .runtime()
            .screen_text(core)
            .is_ok_and(|text| text.contains("retained output"))
    });
    let req = client.workspace.set_visible(id, true).unwrap();
    client.result(req).unwrap();
    let (visible, ..) = client.snapshot(|s| {
        session(s, id).is_some_and(|s| s.visible && s.remaining_processes && s.read_version != 0)
    });
    let displayed = session(&visible, id).unwrap();
    assert_eq!(displayed.core_id, Some(core));
    assert_eq!(displayed.finished_run, Some(run.1));
    let req = client.workspace.finish_exited(vec![run], true).unwrap();
    assert!(matches!(client.result(req), Err(Error::OldProcessRunning)));
    assert!(!f.home.join("interrupted").exists());
    fs::write(f.home.join("finish"), []).unwrap();
    let (drained, ..) = client.snapshot(|s| {
        session(s, id).is_some_and(|s| {
            s.core_id == Some(core) && !s.remaining_processes && s.finished_run == Some(run.1)
        })
    });
    assert!(!session(&drained, id).unwrap().exit_screen_empty);
    let req = client
        .workspace
        .finish_exited(vec![spare_run, run], false)
        .unwrap();
    assert_eq!(client.result(req).unwrap(), Outcome::Done);
    assert_eq!(history(&mut client, Some(project), "").len(), 2);
    assert!(remote_list(&f.home).is_empty());
}

#[test]
fn failed_archive_and_reopen_preserve_both_output_rings_across_app_restart() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    script(
        &f.bin.join("claude"),
        r#"
        /bin/mkdir -p "$HOME/.claude/projects/fixture"
        printf '{"sessionId":"%s","type":"user"}\n' "$ANYONE_SESSION_ID" > "$HOME/.claude/projects/fixture/$ANYONE_SESSION_ID.jsonl"
        printf 'first screen'
    "#,
    );
    script(&f.bin.join("pi"), "printf 'second screen'");
    f.warm();
    let mut client = f.open();
    let project = client.project(&f.project);
    let first = client.launch(&f.project, project, 1);
    let second = client.launch(&f.project, project, 4);
    let (snap, ..) = client.snapshot(|s| {
        [first, second].iter().all(|id| {
            session(s, *id).is_some_and(|s| {
                s.finished_run.is_some() && !s.verifying_exit && !s.remaining_processes
            })
        })
    });
    let runs = [first, second].map(|id| (id, session(&snap, id).unwrap().finished_run.unwrap()));
    let connection = Connection::open(f.home.join("anyone.db")).unwrap();
    connection
        .execute_batch(&format!(
            "CREATE TRIGGER fail_last BEFORE UPDATE OF archived_at ON sessions
         WHEN OLD.id='{}' BEGIN SELECT RAISE(ABORT,'fixture'); END;
         CREATE TRIGGER fail_reopen BEFORE UPDATE OF state ON sessions
         WHEN NEW.state='Dormant' BEGIN SELECT RAISE(ABORT,'fixture'); END;",
            model::uuid_text(&second)
        ))
        .unwrap();
    for (targets, reopen) in [(runs.to_vec(), false), (vec![runs[0]], true)] {
        let request = client.workspace.finish_exited(targets, reopen).unwrap();
        assert!(matches!(client.result(request), Err(Error::Store(_))));
        for id in [first, second] {
            let r = row(&f.home, id);
            assert!(!r.closing && r.archived.is_none());
        }
        assert_eq!(remote_list(&f.home).len(), 2);
        assert!(history(&mut client, None, "").is_empty());
    }
    connection
        .execute_batch("DROP TRIGGER fail_last; DROP TRIGGER fail_reopen")
        .unwrap();
    drop(connection);
    client.workspace.close();
    let mut client = f.open();
    client.snapshot(|s| s.daemon_alive_sessions_valid);
    for (id, text) in [(first, "first screen"), (second, "second screen")] {
        let focus = client.workspace.focus(id).unwrap();
        client.result(focus).unwrap();
        let (snapshot, ..) =
            client.snapshot(|s| session(s, id).is_some_and(|s| s.core_id.is_some()));
        let core = session(&snapshot, id).unwrap().core_id.unwrap();
        eventually(|| {
            client
                .workspace
                .runtime()
                .screen_text(core)
                .is_ok_and(|s| s.contains(text))
        });
    }
    let req = client
        .workspace
        .finish_exited(runs.to_vec(), false)
        .unwrap();
    assert_eq!(client.result(req).unwrap(), Outcome::Done);
    assert_eq!(history(&mut client, None, "").len(), 2);
    eventually(|| remote_list(&f.home).is_empty());
}

#[test]
fn a_marked_tool_in_a_new_group_blocks_both_actions_until_it_exits() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    // No inherited PTY descriptor or Agent invocation. macOS can hide
    // /bin/sh's environment, but its session ID still identifies the owner.
    script(
        &f.bin.join("claude"),
        r#"
        /usr/bin/perl -MPOSIX -e '
            if (fork() == 0) {
                POSIX::setpgid(0,0) == 0 or die;
                open(STDIN,"<","/dev/null") or die;
                open(STDOUT,">","/dev/null") or die;
                open(STDERR,">","/dev/null") or die;
                exec "/bin/sh","-c",q{
                    echo "$$" > "$HOME/worker"
                    i=0
                    while [ ! -e "$HOME/finish" ] && [ -d "$HOME" ] && [ "$i" -lt 1000 ]; do
                        i=$((i+1))
                        /bin/sleep .025
                    done
                };
            }
        '
        while [ ! -s "$HOME/worker" ]; do /bin/sleep .02; done
        /bin/mkdir -p "$HOME/.claude/projects/fixture"
        printf '{"sessionId":"%s","type":"user"}\n' "$ANYONE_SESSION_ID" > "$HOME/.claude/projects/fixture/$ANYONE_SESSION_ID.jsonl"
        printf 'leader ended'
    "#,
    );
    f.warm();
    let mut client = f.open();
    let project = client.project(&f.project);
    let id = client.launch(&f.project, project, 1);
    let (busy, ..) = client.snapshot(|s| session(s, id).is_some_and(|s| s.remaining_processes));
    let run = (id, session(&busy, id).unwrap().finished_run.unwrap());
    let pid: i32 = fs::read_to_string(f.home.join("worker"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    // SAFETY: getpgid only queries the process's current group.
    assert_eq!(unsafe { libc::getpgid(pid) }, pid);
    let remote = remote_list(&f.home).pop().unwrap();
    assert_eq!(remote.exit, Some(Exit::Code(0)));
    assert_ne!(remote.pid, pid);
    // SAFETY: read-only session query against the isolated fixture.
    assert_eq!(unsafe { libc::getsid(pid) }, remote.pid);
    assert!(!remote.group_alive);
    client.workspace.close();
    let mut client = f.open();
    client.snapshot(|s| session(s, id).is_some_and(|s| s.remaining_processes));
    for reopen in [false, true] {
        let req = client.workspace.finish_exited(vec![run], reopen).unwrap();
        assert!(matches!(client.result(req), Err(Error::OldProcessRunning)));
        assert!(row(&f.home, id).archived.is_none());
        assert_eq!(remote_list(&f.home).len(), 1);
    }
    fs::write(f.home.join("finish"), []).unwrap();
    client.snapshot(|s| {
        session(s, id).is_some_and(|s| !s.remaining_processes && s.finished_run == Some(run.1))
    });
    eventually(|| crate::observe::start_time(pid).is_ok_and(|p| p.is_none()));
    let req = client.workspace.finish_exited(vec![run], true).unwrap();
    assert_eq!(client.result(req).unwrap(), Outcome::Session(id));
    assert_eq!(row(&f.home, id).state, "Dormant");
}

#[test]
fn automatic_archive_only_applies_to_new_direct_agent_exits() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    let hydrate = fs::read_to_string(&f.shell).unwrap();
    script(
        &f.shell,
        &format!("if [ \"$1\" = -l ]; then exit 7; fi\n{hydrate}"),
    );
    script(&f.bin.join("pi"), "printf 'last screen'; exit 9");
    f.warm();
    let mut client = f.open();
    let project = client.project(&f.project);
    let old = client.launch(&f.project, project, 4);
    client.snapshot(|s| session(s, old).is_some_and(|r| r.last_exit_code == Some(9)));
    let settings = client.workspace.set_auto_archive(true).unwrap();
    client.result(settings).unwrap();
    let shell = client.launch(&f.project, project, 5);
    client.snapshot(|s| session(s, shell).is_some_and(|r| r.last_exit_code == Some(7)));
    let new = client.launch(&f.project, project, 4);
    client.snapshot(|s| {
        s.history_revision == 1
            && session(s, new).is_none()
            && [old, shell]
                .iter()
                .all(|id| session(s, *id).is_some_and(|r| r.finished_run.is_some()))
    });
    assert!(!row(&f.home, new).closing);
    assert_eq!(history(&mut client, None, "")[0].uuid, new);
    eventually(|| remote_list(&f.home).iter().all(|s| s.uuid != new));
    assert!(
        [old, shell]
            .iter()
            .all(|id| row(&f.home, *id).archived.is_none())
    );
}

#[test]
fn saved_auto_archive_applies_to_the_first_inventory_but_not_previously_recorded_exits() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    f.warm();
    script(&f.bin.join("pi"), "printf 'previous result'");
    script(
        &f.bin.join("claude"),
        r#"
        while [ ! -e "$HOME/finish" ]; do /bin/sleep .03; done
        printf 'finished offline'
    "#,
    );
    let mut client = f.open();
    let project = client.project(&f.project);
    let previous = client.launch(&f.project, project, 4);
    client.snapshot(|s| session(s, previous).is_some_and(|s| s.finished_run.is_some()));
    let offline = client.launch(&f.project, project, 1);
    client.workspace.close();
    fs::write(f.home.join("finish"), []).unwrap();
    eventually(|| {
        remote_list(&f.home)
            .iter()
            .any(|s| s.uuid == offline && s.exit.is_some() && !s.group_alive)
    });
    assert!(row(&f.home, offline).archived.is_none());
    let mut reopened =
        Workspace::open_configured(f.home.clone(), None, |_| {}, false, true).unwrap();
    eventually(|| row(&f.home, offline).archived.is_some());
    assert!(!row(&f.home, offline).closing);
    assert!(row(&f.home, previous).archived.is_none());
    eventually(|| remote_list(&f.home).iter().all(|s| s.uuid != offline));
    assert!(remote_list(&f.home).iter().any(|s| s.uuid == previous));
    reopened.close();
}

#[test]
fn automatic_archive_waits_for_the_worker_and_can_be_disabled_while_waiting() {
    for cancel in [true, false] {
        let daemon = Embedded::new();
        let f = Fixture::new(daemon.home.path());
        script(
            &f.bin.join("claude"),
            r#"
            (
                trap '' HUP
                trap 'touch "$HOME/interrupted"; exit 2' TERM
                touch "$HOME/holder"
                while [ -d "$HOME" ] && [ ! -e "$HOME/finish" ]; do /bin/sleep .03; done
                : > "$HOME/finished"
            ) &
            while [ ! -e "$HOME/holder" ]; do /bin/sleep .02; done
            printf 'retained'
            exit 0
        "#,
        );
        f.warm();
        let mut client = f.open();
        let project = client.project(&f.project);
        let settings = client.workspace.set_auto_archive(true).unwrap();
        client.result(settings).unwrap();
        let id = client.launch(&f.project, project, 1);
        let (busy, ..) = client.snapshot(|s| {
            session(s, id).is_some_and(|s| s.remaining_processes && s.finished_run.is_some())
        });
        assert!(row(&f.home, id).archived.is_none() && !row(&f.home, id).closing);
        assert_eq!(remote_list(&f.home).len(), 1);
        if cancel {
            let disable = client.workspace.set_auto_archive(false).unwrap();
            client.result(disable).unwrap();
        }
        fs::write(f.home.join("finish"), []).unwrap();
        if cancel {
            let core = session(&busy, id).unwrap().core_id.unwrap();
            client.queued.clear();
            client.snapshot(|s| {
                session(s, id).is_some_and(|r| !r.remaining_processes && r.finished_run.is_some())
            });
            // Darwin can revoke the slave on leader exit. The independent
            // worker marker proves it ran to completion, the grid must keep
            // the original output. Late protocol frames are tested separately.
            assert!(
                client
                    .workspace
                    .runtime()
                    .screen_text(core)
                    .is_ok_and(|s| s.contains("retained"))
            );
            assert!(row(&f.home, id).archived.is_none());
        } else {
            client.snapshot(|s| s.history_revision == 1 && session(s, id).is_none());
            assert!(row(&f.home, id).archived.is_some());
            eventually(|| remote_list(&f.home).is_empty());
        }
        assert!(f.home.join("finished").exists());
        assert!(!f.home.join("interrupted").exists());
        assert!(!row(&f.home, id).closing);
    }
}

#[test]
fn disabling_while_reserving_cancels_only_the_pending_automatic_archive() {
    while_reserving(Decision::Disable);
}

#[test]
fn manual_resume_takes_precedence_over_the_same_automatic_archive() {
    while_reserving(Decision::Resume);
}

#[test]
fn losing_the_transcript_during_reservation_preserves_the_final_screen() {
    while_reserving(Decision::LostTranscript);
}

#[test]
fn manual_batch_preempts_an_overlapping_automatic_archive_as_a_whole() {
    while_reserving(Decision::Batch);
}

#[derive(Clone, Copy, Debug)]
enum Decision {
    Disable,
    Resume,
    LostTranscript,
    Batch,
}

fn while_reserving(decision: Decision) {
    let home = temp();
    let f = Fixture::new(home.path());
    f.warm();
    let (mut store, _) = store::Store::open_at(&f.home).unwrap();
    let project = add_project(&mut store, &f.project, "Automatic");
    let local = exited(&mut store, project, &f.project, 1);
    drop(store);
    let listener = bind(&f.home);
    let (observed, reserved) = mpsc::channel();
    let (advance, proceed) = mpsc::channel();
    let (resolved, acknowledged) = mpsc::channel();
    let records = f.home.join(".claude/projects/example");
    let directory = records.clone();
    let peer = thread::spawn(move || {
        let mut conn = accepted_version(
            listener,
            protocol::VERSION,
            0,
            42,
            format!("fixture{}", protocol::RELEASE_SUFFIX),
        );
        empty_list(&mut conn);
        let Some(Request::Spawn {
            uuid, request_id, ..
        }) = request(&mut conn)
        else {
            panic!("expected spawn")
        };
        let pid = std::process::id() as i32;
        fs::create_dir_all(&directory).unwrap();
        let key = model::uuid_text(&uuid);
        fs::write(
            directory.join(format!("{key}.jsonl")),
            format!("{{\"type\":\"user\",\"sessionId\":\"{key}\"}}\n"),
        )
        .unwrap();
        reply(
            &mut conn,
            Wire::Spawned {
                request_id,
                uuid,
                pid,
            },
        );
        reply(
            &mut conn,
            Wire::Exit {
                uuid,
                exit: Exit::Code(0),
            },
        );
        let retained = Remote {
            uuid,
            pid,
            size: SIZE,
            head: 0,
            tail: 0,
            exit: Some(Exit::Code(0)),
            group_alive: false,
        };
        let mut reservation = None;
        let mut released = false;
        let mut first = true;
        while let Some(req) = request(&mut conn) {
            match req {
                Request::List { request_id } => reply(
                    &mut conn,
                    Wire::Sessions {
                        request_id,
                        sessions: if released {
                            vec![]
                        } else {
                            vec![retained.clone()]
                        },
                    },
                ),
                Request::ReserveExited { request_id, uuids } => {
                    assert!(reservation.replace(request_id).is_none());
                    if first {
                        assert_eq!(uuids, [uuid]);
                        observed.send(()).unwrap();
                        proceed.recv_timeout(WAIT).unwrap();
                        first = false;
                    } else {
                        assert!(matches!(decision, Decision::Batch));
                        assert_eq!(uuids, [uuid, local]);
                    }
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
                    commit,
                    ..
                } => {
                    assert_eq!(Some(token), reservation.take());
                    released = commit;
                    resolved.send(commit).unwrap();
                }
                Request::Restore { .. } | Request::Detach { .. } => (),
                other => panic!("unexpected {other:?}"),
            }
        }
    });
    let mut client = f.open();
    let on = client.workspace.set_auto_archive(true).unwrap();
    client.result(on).unwrap();
    let id = client.launch(&f.project, project, 1);
    reserved.recv_timeout(WAIT).unwrap();
    let (shown, ..) = client.snapshot(|s| {
        session(s, id).is_some_and(|r| r.finished_run.is_some() && !r.verifying_exit)
    });
    let run = (id, session(&shown, id).unwrap().finished_run.unwrap());
    let manual = match decision {
        Decision::Disable => {
            for enabled in [false, true] {
                let req = client.workspace.set_auto_archive(enabled).unwrap();
                client.result(req).unwrap();
            }
            None
        }
        Decision::Resume | Decision::LostTranscript => {
            Some(client.workspace.finish_exited(vec![run], true).unwrap())
        }
        Decision::Batch => Some(
            client
                .workspace
                .finish_exited(vec![run, (local, 1)], false)
                .unwrap(),
        ),
    };
    // This independent command is a fence: the state thread has consumed
    // the user's decision before the delayed reservation reply arrives.
    let fence = client.workspace.set_system_metrics(false).unwrap();
    client.result(fence).unwrap();
    if matches!(decision, Decision::LostTranscript) {
        let path = records.join(format!("{}.jsonl", model::uuid_text(&id)));
        fs::rename(&path, path.with_extension("moved")).unwrap();
    }
    advance.send(()).unwrap();
    let result = manual.map(|r| client.result(r));
    let committed = acknowledged.recv_timeout(WAIT).unwrap();
    match decision {
        Decision::Disable => {
            assert!(!committed);
            assert!(row(&f.home, id).archived.is_none());
        }
        Decision::Resume => {
            assert!(
                matches!(result,Some(Ok(Outcome::Session(reopened))) if reopened == id),
                "{result:?}"
            );
            assert!(committed);
            let saved = row(&f.home, id);
            assert_eq!(saved.state, "Dormant");
            assert!(saved.archived.is_none() && row(&f.home, local).archived.is_none());
        }
        Decision::LostTranscript => {
            assert!(!committed, "a missing transcript must cancel the release");
            assert!(matches!(result, Some(Err(Error::Launch(_)))));
            assert_eq!(row(&f.home, id).state, "Exited");
            assert_eq!(row(&f.home, id).archived, None);
        }
        Decision::Batch => {
            assert!(matches!(result, Some(Ok(Outcome::Done))), "{result:?}");
            assert!(!committed);
            assert!(acknowledged.recv_timeout(WAIT).unwrap());
            let saved = row(&f.home, id).archived;
            assert!(saved.is_some() && saved == row(&f.home, local).archived);
        }
    }
    assert!(!row(&f.home, id).closing);
    client.workspace.close();
    peer.join().unwrap();
}

#[test]
fn reconnect_after_archive_commit_only_retires_an_orphan_when_drained() {
    let home = temp();
    let f = Fixture::new(home.path());
    f.warm();
    let (mut store, _) = store::Store::open_at(&f.home).unwrap();
    let project = add_project(&mut store, &f.project, "Committed history");
    let id = exited(&mut store, project, &f.project, 1);
    // Simulate a dropped connection after SQLite commit but before Resolve.
    store
        .archive_finished(std::iter::once(model::uuid_text(&id)), 42, None)
        .unwrap();
    drop(store);
    let listener = bind(&f.home);
    let (done, received) = mpsc::channel();
    let peer = thread::spawn(move || {
        let mut conn = accepted_version(
            listener,
            protocol::VERSION,
            1,
            42,
            format!("fixture{}", protocol::RELEASE_SUFFIX),
        );
        let mut retained = Remote {
            uuid: id,
            pid: 42,
            size: SIZE,
            head: 0,
            tail: 5,
            exit: Some(Exit::Code(0)),
            group_alive: true,
        };
        list(&mut conn, vec![retained.clone()]);
        // A still-running group must receive neither Close nor a release.
        retained.group_alive = false;
        list(&mut conn, vec![retained]);
        let Some(Request::ReserveExited { request_id, uuids }) = request(&mut conn) else {
            panic!("expected conditional retirement")
        };
        assert_eq!(uuids, [id]);
        reply(
            &mut conn,
            Wire::Sessions {
                request_id,
                sessions: vec![],
            },
        );
        let Some(Request::ResolveExited {
            reservation,
            commit: true,
            ..
        }) = request(&mut conn)
        else {
            panic!("expected commit")
        };
        assert_eq!(reservation, request_id);
        done.send(()).unwrap();
        assert!(request(&mut conn).is_none());
    });
    let mut client = f.open();
    received.recv_timeout(WAIT).unwrap();
    client.workspace.close();
    peer.join().unwrap();
    let saved = row(&f.home, id);
    assert_eq!(saved.archived, Some(42));
    assert!(!saved.closing);
}

#[test]
fn a_locked_daemon_without_a_listener_cannot_release_exited_sessions() {
    for unlink in [true, false] {
        let home = temp();
        let f = Fixture::new(home.path());
        f.warm();
        let (mut store, _) = store::Store::open_at(&f.home).unwrap();
        let project = add_project(&mut store, &f.project, "Listener recovery");
        let id = exited(&mut store, project, &f.project, 1);
        drop(store);
        // Model endpoint recovery with both ENOENT and ECONNREFUSED.
        drop(bind(&f.home));
        let socket = f.home.join("run/anyoned.sock");
        if unlink {
            fs::remove_file(&socket).unwrap();
        }
        let lock = fs::File::create(f.home.join("run/anyoned.lock")).unwrap();
        lock.lock().unwrap();
        let mut client = f.open();
        client.snapshot(|s| session(s, id).is_some());
        for reopen in [false, true] {
            let request = client
                .workspace
                .finish_exited(vec![(id, 1)], reopen)
                .unwrap();
            let result = client.result(request);
            let current = row(&f.home, id);
            assert!(
                result.is_err()
                    && current.archived.is_none()
                    && !current.closing
                    && current.state == "Exited",
                "listener absent while locked: {result:?}, archived={:?}",
                current.archived
            );
        }
        if !unlink {
            fs::remove_file(&socket).unwrap();
        }
        let listener = UnixListener::bind(socket).unwrap();
        let tail = b"retained final output";
        let peer = thread::spawn(move || {
            let mut conn = accepted_version(
                listener,
                protocol::VERSION,
                1,
                42,
                format!("fixture{}", protocol::RELEASE_SUFFIX),
            );
            while let Some(req) = request(&mut conn) {
                match req {
                    Request::List { request_id } => reply(
                        &mut conn,
                        Wire::Sessions {
                            request_id,
                            sessions: vec![Remote {
                                uuid: id,
                                pid: 42,
                                size: SIZE,
                                head: 0,
                                tail: tail.len() as u64,
                                exit: Some(Exit::Code(0)),
                                group_alive: true,
                            }],
                        },
                    ),
                    Request::Attach {
                        request_id, uuid, ..
                    } => {
                        assert_eq!(uuid, id);
                        reply(
                            &mut conn,
                            Wire::Attached {
                                request_id,
                                uuid,
                                pid: 42,
                                size: SIZE,
                                start: 0,
                                end: tail.len() as u64,
                                truncated: false,
                                restore: vec![],
                                exit: Some(Exit::Code(0)),
                            },
                        );
                        reply(
                            &mut conn,
                            Wire::Output {
                                uuid,
                                offset: 0,
                                bytes: tail.to_vec(),
                            },
                        );
                    }
                    Request::Restore { .. } | Request::Detach { .. } => (),
                    other => panic!("must not close or replace a live group: {other:?}"),
                }
            }
        });
        client.snapshot(|s| {
            s.daemon_alive_sessions_valid
                && session(s, id)
                    .is_some_and(|r| r.remaining_processes && r.finished_run == Some(1))
        });
        let req = client.workspace.focus(id).unwrap();
        assert_eq!(client.result(req).unwrap(), Outcome::Done);
        let (snap, ..) = client.snapshot(|s| session(s, id).is_some_and(|r| r.core_id.is_some()));
        let core = session(&snap, id).unwrap().core_id.unwrap();
        eventually(|| {
            client
                .workspace
                .runtime()
                .screen_text(core)
                .is_ok_and(|s| s.contains("retained final output"))
        });
        let req = client
            .workspace
            .finish_exited(vec![(id, 1)], false)
            .unwrap();
        assert!(matches!(client.result(req), Err(Error::OldProcessRunning)));
        client.workspace.close();
        peer.join().unwrap();
    }
}

#[test]
fn loss_of_release_reply_and_an_old_peer_never_authorize_close() {
    let home = temp();
    let f = Fixture::new(home.path());
    f.warm();
    let (mut store, _) = store::Store::open_at(&f.home).unwrap();
    let project = add_project(&mut store, &f.project, "Reconnect");
    let local = exited(&mut store, project, &f.project, 1);
    let id = exited(&mut store, project, &f.project, 2);
    drop(store);
    let listener = bind(&f.home);
    let ready = listener.try_clone().unwrap();
    let thread = thread::spawn(move || {
        let retained = Remote {
            uuid: id,
            pid: 42,
            size: SIZE,
            head: 0,
            tail: 0,
            exit: Some(Exit::Code(0)),
            group_alive: false,
        };
        let mut conn = accepted_version(
            ready,
            protocol::VERSION,
            0,
            42,
            format!("fixture{}", protocol::RELEASE_SUFFIX),
        );
        list(&mut conn, vec![retained.clone()]);
        let Some(Request::ReserveExited { uuids, .. }) = request(&mut conn) else {
            panic!("expected a conditional batch")
        };
        assert_eq!(uuids, [local, id]);
        drop(conn);
        let mut old = accepted(listener, protocol::VERSION, 0);
        while let Some(req) = request(&mut old) {
            let Request::List { request_id } = req else {
                panic!("an old peer must only be queried, got {req:?}")
            };
            reply(
                &mut old,
                Wire::Sessions {
                    request_id,
                    sessions: vec![retained.clone()],
                },
            );
        }
    });
    let mut client = f.open();
    client.snapshot(|s| s.daemon_alive_sessions_valid);
    let req = client
        .workspace
        .finish_exited(vec![(local, 1), (id, 1)], false)
        .unwrap();
    assert!(client.result(req).is_err());
    client.wait(|event| matches!(event, Seen::DaemonDisconnected));
    let req = client.workspace.finish_exited(vec![(id, 1)], true).unwrap();
    assert!(matches!(
        client.result(req),
        Err(Error::Runtime(RuntimeError::DaemonChanged))
    ));
    for uuid in [local, id] {
        let r = row(&f.home, uuid);
        assert!(!r.closing && r.archived.is_none());
    }
    client.workspace.close();
    thread.join().unwrap();
}

#[test]
fn bytes_delivered_after_root_exit_are_visible_before_and_after_drain() {
    let home = temp();
    let f = Fixture::new(home.path());
    f.warm();
    let listener = bind(&f.home);
    let (write, ready) = mpsc::channel();
    let peer = thread::spawn(move || {
        let mut conn = accepted_version(
            listener,
            protocol::VERSION,
            0,
            42,
            format!("fixture{}", protocol::RELEASE_SUFFIX),
        );
        empty_list(&mut conn);
        let Some(Request::Spawn {
            uuid, request_id, ..
        }) = request(&mut conn)
        else {
            panic!("expected spawn")
        };
        let pid = std::process::id() as i32;
        reply(
            &mut conn,
            Wire::Spawned {
                request_id,
                uuid,
                pid,
            },
        );
        reply(
            &mut conn,
            Wire::Exit {
                uuid,
                exit: Exit::Code(0),
            },
        );
        let mut retained = Remote {
            uuid,
            pid,
            size: SIZE,
            head: 0,
            tail: 0,
            exit: Some(Exit::Code(0)),
            group_alive: true,
        };
        let late = b"from background";
        while let Some(req) = request(&mut conn) {
            match req {
                Request::List { request_id } => {
                    reply(
                        &mut conn,
                        Wire::Sessions {
                            request_id,
                            sessions: vec![retained.clone()],
                        },
                    );
                    if retained.group_alive {
                        ready.recv_timeout(WAIT).unwrap();
                        reply(
                            &mut conn,
                            Wire::Output {
                                uuid,
                                offset: 0,
                                bytes: late.to_vec(),
                            },
                        );
                        retained.tail = late.len() as u64;
                        retained.group_alive = false;
                    }
                }
                Request::Restore { .. } | Request::Detach { .. } => (),
                other => panic!("unexpected request {other:?}"),
            }
        }
    });
    let mut client = f.open();
    let p = client.project(&f.project);
    let id = client.launch(&f.project, p, 1);
    let (waiting, ..) = client.snapshot(|s| session(s, id).is_some_and(|s| s.remaining_processes));
    let row = session(&waiting, id).unwrap();
    assert!(!row.exit_screen_empty);
    write.send(()).unwrap();
    client.queued.clear();
    let (finished, ..) = client.snapshot(|s| {
        session(s, id).is_some_and(|s| s.finished_run.is_some() && !s.remaining_processes)
    });
    let after = session(&finished, id).unwrap();
    assert!(!after.exit_screen_empty);
    assert!(
        client
            .workspace
            .runtime()
            .screen_text(after.core_id.unwrap())
            .unwrap()
            .contains("from background")
    );
    client.workspace.close();
    peer.join().unwrap();
}

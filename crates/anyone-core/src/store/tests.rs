use super::*;
use crate::test_support::temp;
use rusqlite::ffi;
use std::io::Write;
use std::os::unix::fs::symlink;

fn mode(path: &Path) -> u32 {
    fs::symlink_metadata(path).unwrap().mode() & 0o7777
}

fn set_mode(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

fn write_private(path: &Path, bytes: &[u8]) {
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .unwrap()
        .write_all(bytes)
        .unwrap();
}

fn pragma<T: rusqlite::types::FromSql>(conn: &Connection, name: &str) -> T {
    conn.pragma_query_value(None, name, |row| row.get(0))
        .unwrap()
}

fn sample_project() -> ProjectFields {
    ProjectFields {
        key: "/private/tmp/sample/.git".into(),
        name: "sample".into(),
        root_path: "/private/tmp/sample".into(),
        git_common_dir: Some("/private/tmp/sample/.git".into()),
        sort_order: 7,
        created_at: 1_234_567_890,
    }
}

fn sample_profile() -> ProfileFields {
    ProfileFields {
        agent_kind: "pi".into(),
        name: "custom".into(),
        is_default: false,
        sort_order: 10,
        launch: LaunchOptions {
            model: Some("sample model".into()),
            effort: Some("sample effort".into()),
            extra_args_json: r#"["--sample"]"#.into(),
            extra_env_json: r#"{"TOKEN":"fixture-secret"}"#.into(),
            option_as_alt: "left".into(),
        },
    }
}

fn new_session(project_id: i64, launch: SessionLaunch<'_>) -> NewSession<'_> {
    NewSession {
        id: "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee",
        project_id,
        cwd: "/private/tmp/sample/subdir",
        launch,
        status: SessionStatus {
            state: "Starting",
            unread: false,
            last_active_at: 1_234_567_891,
        },
        created_at: 1_234_567_891,
    }
}

#[test]
fn history_pages_matching_archives_in_each_project() {
    let temp = temp();
    let (mut store, _) = Store::open_at(temp.path()).unwrap();
    let first = store.insert_project(&sample_project()).unwrap();
    let second = store
        .insert_project(&ProjectFields {
            key: "/other".into(),
            ..sample_project()
        })
        .unwrap();
    let profile = store.insert_profile(&sample_profile()).unwrap();
    for n in 0..55 {
        let id = format!("aaaaaaaa-bbbb-4ccc-8ddd-{n:012}");
        let mut entry = new_session(
            if n == 54 { second } else { first },
            SessionLaunch::Profile(profile),
        );
        entry.id = &id;
        store.insert_session(&entry).unwrap();
        let title = if n < 3 {
            "中文 Ägent_%"
        } else {
            "其他会话"
        };
        store.set_session_title(&id, Some(title), true).unwrap();
        store.archive_session(&id, n).unwrap();
    }
    store
        .insert_session(&new_session(first, SessionLaunch::Profile(profile)))
        .unwrap();

    let times = |rows: Vec<Session>| {
        rows.into_iter()
            .map(|row| row.archived_at.unwrap())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        times(store.archived_sessions(first, "", 0, 50).unwrap()),
        (4..54).rev().collect::<Vec<_>>()
    );
    assert_eq!(
        times(store.archived_sessions(first, "", 50, 50).unwrap()),
        [3, 2, 1, 0]
    );
    assert_eq!(
        times(
            store
                .archived_sessions(first, "中文 äGENT_%", 1, 1)
                .unwrap()
        ),
        [1]
    );
    assert_eq!(
        times(store.archived_sessions(second, "", 0, 50).unwrap()),
        [54]
    );
    assert!(store.archived_sessions(first, "", 0, 0).unwrap().is_empty());
    assert!(
        store
            .archived_sessions(first, "%x", 0, 50)
            .unwrap()
            .is_empty()
    );
    for filter in ["PI", "Sample MoDEL"] {
        assert_eq!(
            times(store.archived_sessions(first, filter, 50, 3).unwrap()),
            [3, 2, 1]
        );
    }
    for hidden in ["fixture-secret", "--sample", "subdir"] {
        assert!(
            store
                .archived_sessions(first, hidden, 0, 50)
                .unwrap()
                .is_empty()
        );
    }
    assert_eq!(store.latest_archived(None).unwrap().unwrap().1, 54);
    store.delete_project(second).unwrap();
    assert_eq!(store.latest_archived(None).unwrap().unwrap().1, 53);
}

#[test]
fn history_search_keeps_the_start_clock_of_unnamed_agents() {
    let temp = temp();
    let (mut store, _) = Store::open_at(temp.path()).unwrap();
    let project = store.insert_project(&sample_project()).unwrap();
    let profile = store.insert_profile(&sample_profile()).unwrap();
    let mut entry = new_session(project, SessionLaunch::Profile(profile));
    // Use a local wall time away from DST transitions. Creation and archive
    // deliberately differ to catch accidental filtering by the latter.
    entry.created_at = store
        .conn
        .query_row(
            "SELECT unixepoch('2026-04-20 13:07:12', 'utc') * 1000 + 987",
            [],
            |row| row.get(0),
        )
        .unwrap();
    store.insert_session(&entry).unwrap();
    store
        .archive_session(entry.id, entry.created_at + 3_600_000)
        .unwrap();
    for filter in ["13:07", "PI · 13:07", "i · 13"] {
        let rows = store.archived_sessions(project, filter, 0, 1).unwrap();
        assert_eq!(rows.len(), 1, "{filter}");
        assert_eq!(rows[0].title, None);
    }
    assert!(
        store
            .archived_sessions(project, "14:07", 0, 1)
            .unwrap()
            .is_empty()
    );
    store
        .set_session_title(entry.id, Some("归档前的名称"), true)
        .unwrap();
    assert!(
        store
            .archived_sessions(project, "13:07", 0, 1)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn reopening_resets_process_state_and_keeps_the_launch_and_transcript() {
    let temp = temp();
    let (mut store, _) = Store::open_at(temp.path()).unwrap();
    let project = store.insert_project(&sample_project()).unwrap();
    let preset = sample_profile();
    let profile = store.insert_profile(&preset).unwrap();
    let entry = new_session(project, SessionLaunch::Profile(profile));
    let id = entry.id;
    let mut row = store.insert_session(&entry).unwrap();
    let path = "/tmp/history-fixture.jsonl";
    store
        .bind_vendor_session(id, Some("vendor"), Some(path))
        .unwrap();
    store
        .set_session_title(id, Some("原来的标题"), true)
        .unwrap();
    row.retired_usage.input = 100;
    row.context_tokens = Some(72);
    store.conn.execute(
        "UPDATE sessions SET closing = 1, unread = 1, pid = 42, pid_started_at = 84,
         spawn_uncertain = 1, last_error = 'failure', retired_input = ?2, dispatched_at = 12 WHERE id = ?1",
        params![id, row.retired_usage.input as i64],
    ).unwrap();
    store
        .save_transcripts(
            &row,
            None,
            [CursorWrite {
                path,
                position: crate::agents::lines::Position {
                    dev: 1,
                    inode: 2,
                    offset: 300,
                },
                tokens: Tokens {
                    input: 20,
                    output: 15,
                    ..Tokens::default()
                },
                dedupe_key: Some("message".into()),
                cost_usd: None,
            }],
            &Default::default(),
        )
        .unwrap();
    store.archive_session(id, 1000).unwrap();
    let before = store.load().unwrap();
    assert!(
        before.has_archived_sessions && before.sessions.is_empty() && before.transcripts.is_empty()
    );

    let ReopenedSession { row, transcripts } = store.reopen_session(id).unwrap();
    assert_eq!(row.project_id, project);
    assert_eq!(row.profile_id, Some(profile));
    assert_eq!(row.state, "Dormant");
    assert!(!row.closing && !row.unread && !row.spawn_uncertain);
    assert_eq!(
        (row.archived_at, row.pid_started_at, row.pid, row.last_error),
        (None, Some(84), Some(42), None)
    );
    assert_eq!(
        row.dispatched_at,
        Some(12),
        "an unconfirmed launch still gets checked on focus"
    );
    assert_eq!(row.title.as_deref(), Some("原来的标题"));
    assert!(row.title_is_manual);
    assert!(row.launch == preset.launch);
    assert_eq!(row.vendor_session_id.as_deref(), Some("vendor"));
    assert_eq!(row.transcript_path.as_deref(), Some(path));
    assert_eq!(row.context_tokens, Some(72));
    assert_eq!(row.retired_usage.input, 100);
    assert_eq!(transcripts[path].position.offset, 300);
    assert_eq!(transcripts[path].tokens.input, 20);
    assert_eq!(transcripts[path].tokens.output, 15);
    assert_eq!(transcripts[path].dedupe_key.as_deref(), Some("message"));
    store.set_session_title(id, Some("新标题"), true).unwrap();
    let repeated = store.reopen_session(id).unwrap();
    assert_eq!(repeated.row.title.as_deref(), Some("新标题"));
    assert!(!store.load().unwrap().has_archived_sessions);
    assert!(matches!(
        store.reopen_session("missing"),
        Err(Error::NotFound)
    ));
}

#[test]
fn creates_private_database_with_connection_pragmas() {
    let temp = temp();
    let home = temp.path().join("state");
    let (mut store, status) = Store::open_at(&home).unwrap();
    assert_eq!(status, OpenStatus::Ready);
    assert_eq!(mode(&home), 0o700);
    let db = home.join(DB);
    assert_eq!(mode(&db), 0o600);
    assert_eq!(
        fs::metadata(db).unwrap().uid(),
        fs::metadata(&home).unwrap().uid()
    );
    assert_eq!(pragma::<String>(&store.conn, "journal_mode"), "wal");
    assert_eq!(pragma::<i32>(&store.conn, "synchronous"), 1);
    assert_eq!(pragma::<i32>(&store.conn, "foreign_keys"), 1);
    assert_eq!(pragma::<i32>(&store.conn, "busy_timeout"), 5000);
    assert_eq!(pragma::<i64>(&store.conn, "user_version"), SCHEMA_VERSION);
    for suffix in ["-wal", "-shm"] {
        assert_eq!(mode(&home.join(format!("{DB}{suffix}"))), 0o600);
    }
    let workspace = store.load().unwrap();
    assert!(workspace.projects.is_empty() && workspace.sessions.is_empty());
}

#[test]
fn rejects_symlinks_and_bad_permissions_without_repair() {
    let temp = temp();
    let home = temp.path().join("state");
    let (store, _) = Store::open_at(&home).unwrap();
    drop(store);
    let linked_home = temp.path().join("linked-home");
    symlink(&home, &linked_home).unwrap();
    assert!(matches!(
        Store::open_at(&linked_home.join(".")),
        Err(Error::UnsafeDirectory)
    ));

    set_mode(&home, 0o755);
    assert!(matches!(Store::open_at(&home), Err(Error::UnsafeDirectory)));
    assert_eq!(mode(&home), 0o755);
    set_mode(&home, 0o700);

    let db = home.join(DB);
    set_mode(&db, 0o640);
    assert!(matches!(
        Store::open_at(&home),
        Err(Error::UnsafeDatabaseFile)
    ));
    assert_eq!(mode(&db), 0o640);
    set_mode(&db, 0o600);

    let target = temp.path().join("original.db");
    fs::rename(&db, &target).unwrap();
    let original = fs::read(&target).unwrap();
    symlink(&target, &db).unwrap();
    assert!(matches!(
        Store::open_at(&home),
        Err(Error::UnsafeDatabaseFile)
    ));
    assert!(db.is_symlink());
    assert_eq!(fs::read(&target).unwrap(), original);

    fs::remove_file(&db).unwrap();
    fs::rename(target, db).unwrap();
    let target = temp.path().join("sidecar-target");
    write_private(&target, b"not a sidecar");
    let wal = home.join(format!("{DB}-wal"));
    // macOS SQLite can leave a persisted WAL after closing the last connection.
    if wal.exists() {
        fs::remove_file(&wal).unwrap();
    }
    symlink(&target, wal).unwrap();
    assert!(matches!(
        Store::open_at(&home),
        Err(Error::UnsafeDatabaseFile)
    ));
    assert_eq!(fs::read(&target).unwrap(), b"not a sidecar");
}

#[test]
fn rejects_foreign_ownership() {
    let temp = temp();
    let home = temp.path();
    let (store, _) = Store::open_at(home).unwrap();
    drop(store);
    // A normal test user cannot chown files. Use the real metadata with a different
    // expected uid to exercise the same checks as Store::open_at without sudo.
    let other_uid = fs::metadata(home).unwrap().uid() ^ 1;
    assert!(matches!(
        prepare_home(home, other_uid),
        Err(Error::UnsafeDirectory)
    ));
    assert!(matches!(
        checked_file(&home.join(DB), other_uid),
        Err(Error::UnsafeDatabaseFile)
    ));
}

#[test]
fn seeds_the_documented_defaults_once() {
    let temp = temp();
    let home = temp.path();
    let (mut store, _) = Store::open_at(home).unwrap();
    let defaults = [
        ("claude", "claude", None, None, "[]"),
        (
            "codex",
            "codex",
            Some("gpt-6.2-sol"),
            Some("high"),
            r#"["--no-daemon"]"#,
        ),
        ("agy", "agy", Some("gemini-4-neon-high"), None, "[]"),
        (
            "pi",
            "pi",
            Some("openai-codex/gpt-6.2-sol"),
            Some("high"),
            "[]",
        ),
        ("shell", "终端", None, None, "[]"),
    ];
    let Workspace { profiles, .. } = store.load().unwrap();
    assert_eq!(profiles.len(), defaults.len());
    for (profile, (kind, name, model, effort, args)) in profiles.into_iter().zip(defaults) {
        let p = profile.fields;
        assert!(p.is_default);
        assert_eq!((p.agent_kind.as_str(), p.name.as_str()), (kind, name));
        assert_eq!(
            (p.launch.model.as_deref(), p.launch.effort.as_deref()),
            (model, effort)
        );
        assert_eq!(p.launch.extra_args_json, args);
        assert_eq!(p.launch.extra_env_json, "{}");
        assert_eq!(p.launch.option_as_alt, "true");
        store.delete_profile(profile.id).unwrap();
    }
    drop(store);
    let (mut store, status) = Store::open_at(home).unwrap();
    assert_eq!(status, OpenStatus::Ready);
    let marker: String = store
        .conn
        .query_row(
            "SELECT value FROM meta WHERE key = 'defaults_seeded'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(marker, "1");
    assert!(store.load().unwrap().profiles.is_empty());
}

#[test]
fn opening_an_existing_database_preserves_the_legacy_agy_permission_choice() {
    let home = temp();
    let (mut store, _) = Store::open_at(home.path()).unwrap();
    let mut agy = store
        .load()
        .unwrap()
        .profiles
        .into_iter()
        .find(|p| p.fields.agent_kind == "agy")
        .unwrap();
    agy.fields.launch.extra_args_json = r#"["--dangerously-skip-permissions"]"#.into();
    store.update_profile(agy.id, &agy.fields).unwrap();
    drop(store);
    let (mut store, _) = Store::open_at(home.path()).unwrap();
    let reopened = store
        .load()
        .unwrap()
        .profiles
        .into_iter()
        .find(|p| p.id == agy.id)
        .unwrap();
    assert_eq!(
        reopened.fields.launch.extra_args_json,
        agy.fields.launch.extra_args_json
    );
}

#[test]
fn enforces_one_default_per_kind_and_can_switch_it() {
    let temp = temp();
    let (mut store, _) = Store::open_at(temp.path()).unwrap();
    let mut custom = sample_profile();
    custom.is_default = true;
    assert!(matches!(
        store.insert_profile(&custom),
        Err(Error::Sqlite(
            ErrorCode::ConstraintViolation,
            ffi::SQLITE_CONSTRAINT_UNIQUE
        ))
    ));
    custom.is_default = false;
    let custom_id = store.insert_profile(&custom).unwrap();
    store.set_default_profile(custom_id).unwrap();
    assert!(matches!(
        store.set_default_profile(-1),
        Err(Error::NotFound)
    ));
    let workspace = store.load().unwrap();
    for p in workspace.profiles {
        assert_eq!(
            p.fields.is_default,
            p.fields.agent_kind != "pi" || p.id == custom_id
        );
    }
}

#[test]
fn profile_edits_and_deletion_keep_the_session_snapshot() {
    let temp = temp();
    let (mut store, _) = Store::open_at(temp.path()).unwrap();
    let project_id = store.insert_project(&sample_project()).unwrap();
    let profile = sample_profile();
    let profile_id = store.insert_profile(&profile).unwrap();
    let session = new_session(project_id, SessionLaunch::Profile(profile_id));
    let inserted = store.insert_session(&session).unwrap();
    assert_eq!(inserted.profile_id, Some(profile_id));
    assert_eq!(inserted.agent_kind, "pi");
    assert!(inserted.launch == profile.launch);

    let mut changed = profile.clone();
    changed.agent_kind = "shell".into();
    changed.is_default = true;
    changed.sort_order = -1;
    changed.launch = LaunchOptions {
        model: None,
        effort: None,
        extra_env_json: "{}".into(),
        extra_args_json: "[]".into(),
        option_as_alt: "false".into(),
    };
    store.update_profile(profile_id, &changed).unwrap();
    let loaded = store.load().unwrap();
    let edited = &loaded
        .profiles
        .iter()
        .find(|p| p.id == profile_id)
        .unwrap()
        .fields;
    assert_eq!(edited.agent_kind, profile.agent_kind);
    assert_eq!(edited.is_default, profile.is_default);
    assert_eq!(edited.sort_order, profile.sort_order);
    assert!(
        loaded
            .profiles
            .iter()
            .find(|p| p.id == profile_id)
            .unwrap()
            .fields
            .launch
            == changed.launch
    );
    assert_eq!(loaded.sessions[0].profile_id, Some(profile_id));
    assert!(loaded.sessions[0].launch == profile.launch);
    store.delete_profile(profile_id).unwrap();
    let session = store.load().unwrap().sessions.pop().unwrap();
    assert_eq!(session.profile_id, None);
    assert!(!session.adopted);
    assert!(session.launch == profile.launch);
}

#[test]
fn legacy_adoption_requires_a_fingerprint_without_dispatch_and_survives_exit() {
    let temp = temp();
    let (mut store, _) = Store::open_at(temp.path()).unwrap();
    let project = store.insert_project(&sample_project()).unwrap();
    let profile = store.insert_profile(&sample_profile()).unwrap();
    let legacy = new_session(project, SessionLaunch::Profile(profile));
    store
        .insert_session_with_fingerprint(&legacy, Some((42, 500)))
        .unwrap();
    let launched = NewSession {
        id: "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeee1",
        ..new_session(project, SessionLaunch::Profile(profile))
    };
    store
        .insert_session_with_fingerprint(&launched, Some((44, 600)))
        .unwrap();
    store.record_dispatch(launched.id, 400, None).unwrap();
    let archived = NewSession {
        id: "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeee2",
        ..new_session(project, SessionLaunch::Profile(profile))
    };
    store.insert_session(&archived).unwrap();
    store.record_dispatch(archived.id, 300, None).unwrap();
    store
        .record_exit(archived.id, archived.status, Some(0), None, None)
        .unwrap();
    store.archive_session(archived.id, 700).unwrap();
    assert!(
        store
            .reopen_session(archived.id)
            .unwrap()
            .row
            .dispatched_at
            .is_none()
    );
    store
        .conn
        .execute("DELETE FROM meta WHERE key='adoption_checked'", [])
        .unwrap();
    drop(store);
    let (mut store, _) = Store::open_at(temp.path()).unwrap();
    let rows = store.load().unwrap().sessions;
    assert_eq!(rows.len(), 3);
    for row in rows {
        if row.id == legacy.id {
            assert!(row.adopted);
            assert!(row.profile_id.is_none() && row.launch.model.is_none());
            assert_eq!(row.launch.extra_args_json, "[]");
            assert_eq!(row.launch.extra_env_json, "{}");
        } else {
            assert!(!row.adopted);
            assert_eq!(row.profile_id, Some(profile));
        }
    }
    store
        .record_exit(legacy.id, legacy.status, Some(0), None, None)
        .unwrap();
    store.archive_session(legacy.id, 900).unwrap();
    drop(store);
    let (mut store, _) = Store::open_at(temp.path()).unwrap();
    assert!(store.reopen_session(legacy.id).unwrap().row.adopted);
    // Preserve the historical row in place rather than rewriting its settings.
    assert_eq!(
        store
            .conn
            .query_row(
                "SELECT profile_id FROM sessions WHERE id=?1",
                [legacy.id],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        profile
    );
}

#[test]
fn adopted_provenance_is_local_to_the_lifetime_of_the_row() {
    let temp = temp();
    let (mut store, _) = Store::open_at(temp.path()).unwrap();
    let project = store.insert_project(&sample_project()).unwrap();
    let options = sample_profile();
    let mut session = new_session(
        project,
        SessionLaunch::WithoutProfile {
            agent_kind: "shell",
            launch: &options.launch,
        },
    );
    store
        .insert_session_with_fingerprint(&session, Some((42, 100)))
        .unwrap();
    assert!(store.load().unwrap().sessions[0].adopted);
    store.delete_project(project).unwrap();
    session.project_id = store.insert_project(&sample_project()).unwrap();
    store.insert_session(&session).unwrap();
    assert!(!store.load().unwrap().sessions[0].adopted);
}

#[test]
fn migrates_profile_groups_with_a_missing_default() {
    let temp = temp();
    let (mut legacy, _) = Store::open_at(temp.path()).unwrap();
    let mut copy = sample_profile();
    copy.sort_order = -1;
    let first = legacy.insert_profile(&copy).unwrap();
    let another = legacy.insert_profile(&copy).unwrap();
    legacy
        .conn
        .execute(
            "DELETE FROM launch_profiles WHERE agent_kind = 'pi' AND is_default = 1",
            [],
        )
        .unwrap();
    legacy.conn.pragma_update(None, "user_version", 9).unwrap();
    drop(legacy);
    let (mut store, _) = Store::open_at(temp.path()).unwrap();
    assert_eq!(
        store
            .load()
            .unwrap()
            .profiles
            .iter()
            .filter(|p| p.fields.agent_kind == "pi" && p.fields.is_default)
            .map(|p| p.id)
            .collect::<Vec<_>>(),
        vec![first]
    );
    assert_eq!(store.delete_profile(first).unwrap(), Some(another));
    assert_eq!(store.delete_profile(another).unwrap(), None);
}

#[test]
fn persists_project_and_session_updates_and_cascades_deletion() {
    let temp = temp();
    let home = temp.path();
    let (mut store, _) = Store::open_at(home).unwrap();
    let project = sample_project();
    let project_id = store.insert_project(&project).unwrap();
    assert!(matches!(
        store.insert_project(&project),
        Err(Error::Sqlite(ErrorCode::ConstraintViolation, _))
    ));
    store.rename_project(project_id, "renamed").unwrap();
    store.set_project_sort_order(project_id, 2).unwrap();
    let options = sample_profile();
    let mut session = new_session(
        -1,
        SessionLaunch::WithoutProfile {
            agent_kind: "shell",
            launch: &options.launch,
        },
    );
    assert!(matches!(
        store.insert_session(&session),
        Err(Error::Sqlite(
            ErrorCode::ConstraintViolation,
            ffi::SQLITE_CONSTRAINT_FOREIGNKEY
        ))
    ));
    session.project_id = project_id;
    let id = session.id;
    store.insert_session(&session).unwrap();
    store
        .update_session_status(
            id,
            SessionStatus {
                state: "WaitingInput:permission",
                unread: true,
                last_active_at: 1_234_567_892,
            },
        )
        .unwrap();
    store
        .update_process_fingerprint(id, Some(42), Some(1_234_567_891))
        .unwrap();
    store
        .bind_vendor_session(id, Some("vendor id"), Some("/private/tmp/transcript"))
        .unwrap();
    store
        .set_session_title(id, Some("custom title"), true)
        .unwrap();
    store.set_session_closing(id, true).unwrap();
    drop(store);

    let (mut store, _) = Store::open_at(home).unwrap();
    let workspace = store.load().unwrap();
    let persisted_project = &workspace.projects[0];
    assert_eq!(persisted_project.id, project_id);
    assert_eq!(persisted_project.fields.key, project.key);
    assert_eq!(persisted_project.fields.root_path, project.root_path);
    assert_eq!(
        persisted_project.fields.git_common_dir,
        project.git_common_dir
    );
    assert_eq!(persisted_project.fields.created_at, project.created_at);
    assert_eq!(persisted_project.fields.name, "renamed");
    assert_eq!(persisted_project.fields.sort_order, 2);
    let loaded = &workspace.sessions[0];
    assert_eq!(loaded.id, id);
    assert_eq!(loaded.project_id, project_id);
    assert_eq!(loaded.cwd, session.cwd);
    assert_eq!(loaded.agent_kind, "shell");
    assert_eq!(loaded.profile_id, None);
    assert_eq!(loaded.vendor_session_id.as_deref(), Some("vendor id"));
    assert_eq!(
        loaded.transcript_path.as_deref(),
        Some("/private/tmp/transcript")
    );
    assert_eq!(loaded.title.as_deref(), Some("custom title"));
    assert!(loaded.title_is_manual && loaded.unread && loaded.closing);
    assert_eq!(loaded.state, "WaitingInput:permission");
    assert_eq!(
        (loaded.pid, loaded.pid_started_at),
        (Some(42), Some(1_234_567_891))
    );
    assert_eq!(
        (loaded.created_at, loaded.last_active_at),
        (1_234_567_891, 1_234_567_892)
    );
    assert_eq!(loaded.archived_at, None);

    let exited = SessionStatus {
        state: "Exited",
        unread: false,
        last_active_at: 1_234_567_893,
    };
    store.record_exit(id, exited, Some(1), None, None).unwrap();
    let loaded = store.load().unwrap().sessions.pop().unwrap();
    assert_eq!(loaded.last_exit_code, Some(1));
    assert_eq!(loaded.last_exit_signal, None);
    assert_eq!((loaded.pid, loaded.pid_started_at), (None, None));
    assert_eq!(loaded.state, "Exited");
    assert!(loaded.closing && !loaded.unread);
    store.record_exit(id, exited, None, Some(15), None).unwrap();
    assert_eq!(store.load().unwrap().sessions[0].last_exit_signal, Some(15));
    store.archive_session(id, 1_234_567_894).unwrap();
    assert!(store.load().unwrap().sessions.is_empty());
    let archived_at: i64 = store
        .conn
        .query_row(
            "SELECT archived_at FROM sessions WHERE id = ?1",
            [id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(archived_at, 1_234_567_894);
    store.delete_project(project_id).unwrap();
    let count: i64 = store
        .conn
        .query_row("SELECT COUNT(*) FROM sessions", [], |row| row.get(0))
        .unwrap();
    assert_eq!(count, 0);
}

#[test]
fn migrates_an_existing_version_zero_database() {
    let temp = temp();
    let db = temp.path().join(DB);
    write_private(&db, b"");
    let conn = Connection::open(&db).unwrap();
    conn.pragma_update(None, "user_version", 0).unwrap();
    drop(conn);
    assert!(fs::metadata(&db).unwrap().len() > 0);
    let (mut store, status) = Store::open_at(temp.path()).unwrap();
    assert_eq!(status, OpenStatus::Ready);
    assert_eq!(pragma::<i64>(&store.conn, "user_version"), SCHEMA_VERSION);
    assert_eq!(store.load().unwrap().profiles.len(), 5);
}

#[test]
fn rolls_back_only_the_failing_migration() {
    let temp = temp();
    let mut conn = Connection::open(temp.path().join(DB)).unwrap();
    let migrations = [
        (1, "CREATE TABLE first (id INTEGER);"),
        (
            2,
            "CREATE TABLE second (id INTEGER); CREATE TABLE first (id INTEGER);",
        ),
    ];
    assert!(migrate(&mut conn, 0, &migrations).is_err());
    assert_eq!(pragma::<i64>(&conn, "user_version"), 1);
    let table: String = conn
        .query_row(
            "SELECT name FROM sqlite_master WHERE type = 'table'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(table, "first");
    let second_count: i32 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE name = 'second'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(second_count, 0);
}

#[test]
fn rejects_newer_schema_without_modifying_it() {
    let temp = temp();
    let db = temp.path().join(DB);
    write_private(&db, b"");
    let conn = Connection::open(&db).unwrap();
    let future = SCHEMA_VERSION + 1;
    conn.pragma_update(None, "user_version", future).unwrap();
    drop(conn);
    let original = fs::read(&db).unwrap();
    let result = Store::open_at(temp.path());
    assert!(
        matches!(result, Err(Error::NewerSchema { found, supported: SCHEMA_VERSION }) if found == future)
    );
    assert_eq!(fs::read(&db).unwrap(), original);
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 1);
}

#[test]
fn rejects_existing_foreign_key_violations_without_rebuilding() {
    let temp = temp();
    let (mut store, _) = Store::open_at(temp.path()).unwrap();
    let project_id = store.insert_project(&sample_project()).unwrap();
    let options = sample_profile();
    let session = new_session(
        project_id,
        SessionLaunch::WithoutProfile {
            agent_kind: "pi",
            launch: &options.launch,
        },
    );
    store.insert_session(&session).unwrap();
    store
        .conn
        .execute_batch("PRAGMA foreign_keys=OFF; UPDATE sessions SET project_id = -1;")
        .unwrap();
    drop(store);
    assert!(matches!(
        Store::open_at(temp.path()),
        Err(Error::ForeignKeyViolation)
    ));
    assert!(temp.path().join(DB).exists());
    assert!(fs::read_dir(temp.path()).unwrap().all(|entry| {
        !entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .contains(".corrupt.")
    }));
}

#[test]
fn preserves_corrupt_database_and_sidecars_then_rebuilds() {
    let temp = temp();
    let home = temp.path();
    let corrupt = b"this isn't a database";
    write_private(&home.join(DB), corrupt);
    write_private(&home.join(format!("{DB}-wal")), b"old wal");
    let shm = home.join(format!("{DB}-shm"));
    write_private(&shm, b"old shm");
    let shm_inode = fs::metadata(shm).unwrap().ino();
    let (mut store, status) = Store::open_at(home).unwrap();
    assert_eq!(status, OpenStatus::Rebuilt);
    let backup = fs::read_dir(home)
        .unwrap()
        .map(|entry| entry.unwrap())
        .find(|entry| {
            let name = entry.file_name();
            name.to_str()
                .unwrap()
                .strip_prefix("anyone.db.corrupt.")
                .is_some_and(|stamp| stamp.parse::<u64>().is_ok())
        })
        .unwrap()
        .file_name();
    assert_eq!(fs::read(home.join(&backup)).unwrap(), corrupt);
    assert_eq!(mode(&home.join(&backup)), 0o600);
    assert_eq!(
        fs::read(home.join(format!("{}-wal", backup.to_string_lossy()))).unwrap(),
        b"old wal"
    );
    // SQLite may rebuild the transient WAL index before it reports corruption.
    // Preserve that sidecar entry by renaming it, even if its contents changed.
    assert_eq!(
        fs::metadata(home.join(format!("{}-shm", backup.to_string_lossy())))
            .unwrap()
            .ino(),
        shm_inode
    );
    let workspace = store.load().unwrap();
    assert!(workspace.projects.is_empty() && workspace.sessions.is_empty());
    assert_eq!(workspace.profiles.len(), 5);
    drop(store);
    assert_eq!(Store::open_at(home).unwrap().1, OpenStatus::Ready);
}

#[test]
fn redacts_database_supplied_error_messages_in_display_and_debug() {
    let temp = temp();
    let (mut store, _) = Store::open_at(temp.path()).unwrap();
    let profile = sample_profile();
    let secret_json = &profile.launch.extra_env_json;
    store
        .conn
        .execute_batch(&format!(
            "CREATE TRIGGER reject_profile BEFORE INSERT ON launch_profiles
         WHEN NEW.extra_env_json = '{secret_json}'
         BEGIN SELECT RAISE(ABORT, '{secret_json}'); END;"
        ))
        .unwrap();
    let raw = store.conn.execute("INSERT INTO launch_profiles (agent_kind, name, extra_env_json, sort_order) VALUES ('pi', 'sample', ?1, 0)", [secret_json]).unwrap_err();
    assert!(raw.to_string().contains(secret_json));
    let error = store.insert_profile(&profile).unwrap_err();
    assert!(matches!(
        error,
        Error::Sqlite(
            ErrorCode::ConstraintViolation,
            ffi::SQLITE_CONSTRAINT_TRIGGER
        )
    ));
    assert!(!error.to_string().contains("fixture-secret"));
    assert!(!format!("{error:?}").contains("fixture-secret"));
    assert!(std::error::Error::source(&error).is_none());
}

#[test]
fn adds_transcript_schema_to_existing_v6_sessions() {
    let temp = temp();
    let db = temp.path().join(DB);
    write_private(&db, b"");
    let mut conn = Connection::open(&db).unwrap();
    migrate(&mut conn, 0, &MIGRATIONS[..6]).unwrap();
    initialize_workspace(&mut conn).unwrap();
    let mut legacy = Store { conn };
    let project = legacy.insert_project(&sample_project()).unwrap();
    legacy
        .insert_session(&new_session(project, SessionLaunch::Profile(1)))
        .unwrap();
    drop(legacy);
    let (mut store, _) = Store::open_at(temp.path()).unwrap();
    let workspace = store.load().unwrap();
    assert_eq!(pragma::<i64>(&store.conn, "user_version"), SCHEMA_VERSION);
    assert_eq!(workspace.sessions.len(), 1);
    assert_eq!(workspace.sessions[0].observed_model, None);
    assert_eq!(workspace.sessions[0].context_tokens, None);
    assert!(workspace.transcripts.is_empty());
}

#[test]
fn v9_preserves_v8_telemetry_with_unknown_model_observation_times() {
    let temp = temp();
    let db = temp.path().join(DB);
    write_private(&db, b"");
    let mut conn = Connection::open(&db).unwrap();
    migrate(&mut conn, 0, &MIGRATIONS[..8]).unwrap();
    initialize_workspace(&mut conn).unwrap();
    let mut legacy = Store { conn };
    let project = legacy.insert_project(&sample_project()).unwrap();
    let row = legacy
        .insert_session(&new_session(project, SessionLaunch::Profile(1)))
        .unwrap();
    legacy.conn.execute("UPDATE sessions SET observed_model = 'fixture', observed_effort = 'high', tap_observed_at = 1700000000000 WHERE id = ?1", [&row.id]).unwrap();
    drop(legacy);

    let (mut store, _) = Store::open_at(temp.path()).unwrap();
    assert_eq!(pragma::<i64>(&store.conn, "user_version"), SCHEMA_VERSION);
    let workspace = store.load().unwrap();
    let row = &workspace.sessions[0];
    assert_eq!(row.observed_model.as_deref(), Some("fixture"));
    assert_eq!(row.observed_effort.as_deref(), Some("high"));
    assert_eq!(row.tap_observed_at, Some(1_700_000_000_000));
    assert_eq!(row.observed_model_at_ms, None);
    assert_eq!(row.tap_model, None);
    assert_eq!(row.tap_model_at_ms, None);
}

#[test]
fn v8_preserves_v7_session_and_cursor_state_and_upserts_only_newer_quotas() {
    use super::quotas::{Key, Observation, Quotas, Window};
    let temp = temp();
    let db = temp.path().join(DB);
    write_private(&db, b"");
    let mut conn = Connection::open(&db).unwrap();
    migrate(&mut conn, 0, &MIGRATIONS[..7]).unwrap();
    initialize_workspace(&mut conn).unwrap();
    let mut legacy = Store { conn };
    let project = legacy.insert_project(&sample_project()).unwrap();
    let row = legacy
        .insert_session(&new_session(project, SessionLaunch::Profile(4)))
        .unwrap();
    legacy.conn.execute("INSERT INTO transcript_cursors(session_id,path,dev,inode,offset,output) VALUES (?1,'pi',3,4,250,500)", [&row.id]).unwrap();
    drop(legacy);

    let (mut store, _) = Store::open_at(temp.path()).unwrap();
    assert_eq!(pragma::<i64>(&store.conn, "user_version"), SCHEMA_VERSION);
    let old = store.load().unwrap();
    assert_eq!(old.sessions[0].cost_usd, None);
    assert_eq!(old.sessions[0].observed_effort, None);
    let cursor = &old.transcripts[&row.id]["pi"];
    assert_eq!(cursor.position.offset, 250);
    assert_eq!(cursor.tokens.output, 500);
    assert_eq!(cursor.cost_usd, None);
    assert!(!cursor.cost_scanned);
    assert!(old.quotas.is_empty());

    let key = Key {
        agent_kind: "codex".into(),
        account: "/fixture/account".into(),
        window: Window::SevenDays,
    };
    let update = |used_percent, observed_at_ms, resets_at_ms| Observation {
        used_percent: Some(used_percent),
        observed_at_ms,
        resets_at_ms,
    };
    let latest = update(20.0, 10, None);
    for observation in [
        latest,
        update(50.0, 9, Some(15)),
        update(51.0, 10, Some(16)),
    ] {
        store
            .save_transcripts(&row, None, [], &Quotas::from([(key.clone(), observation)]))
            .unwrap();
    }
    let other = Key {
        account: "/fixture/other".into(),
        ..key.clone()
    };
    let newer = update(40.0, 11, Some(18));
    store
        .save_transcripts(&row, None, [], &Quotas::from([(other.clone(), newer)]))
        .unwrap();
    assert_eq!(
        store.load().unwrap().quotas,
        Quotas::from([(key.clone(), latest), (other, newer)])
    );
    store
        .save_transcripts(&row, None, [], &Quotas::from([(key.clone(), newer)]))
        .unwrap();
    assert_eq!(store.load().unwrap().quotas[&key], newer);
}

#[test]
fn commits_all_cursor_values_atomically_and_cascades_on_session_delete() {
    use crate::agents::{lines::Position, usage::Tokens};

    let temp = temp();
    let (mut store, _) = Store::open_at(temp.path()).unwrap();
    let project = store.insert_project(&sample_project()).unwrap();
    let mut row = store
        .insert_session(&new_session(project, SessionLaunch::Profile(4)))
        .unwrap();
    let cursor = |path, offset, output| CursorWrite {
        path,
        position: Position {
            dev: 1,
            inode: 2,
            offset,
        },
        tokens: Tokens {
            output,
            ..Tokens::default()
        },
        dedupe_key: Some(format!("response-{offset}")),
        cost_usd: Some(0.25),
    };
    row.observed_model = Some("original".into());
    row.context_tokens = Some(1);
    row.cost_usd = Some(0.25);
    store
        .save_transcripts(&row, None, [cursor("a", 50, 600)], &Default::default())
        .unwrap();
    // Force the second upsert to fail, after changing the first cursor and session fields.
    store
        .conn
        .execute_batch(
            "CREATE TRIGGER fail_cursor BEFORE INSERT ON transcript_cursors WHEN new.path = 'a'
         BEGIN SELECT RAISE(ABORT, 'test rollback'); END;",
        )
        .unwrap();
    row.observed_model = Some("failed".into());
    row.context_tokens = Some(2);
    row.cost_usd = Some(0.75);
    assert!(
        store
            .save_transcripts(
                &row,
                Some("uncommitted title"),
                [cursor("b", 80, 500), cursor("a", 90, 800)],
                &Default::default(),
            )
            .is_err()
    );
    let workspace = store.load().unwrap();
    assert_eq!(
        workspace.sessions[0].observed_model.as_deref(),
        Some("original")
    );
    assert_eq!(workspace.sessions[0].context_tokens, Some(1));
    assert_eq!(workspace.sessions[0].title, None);
    assert_eq!(workspace.sessions[0].cost_usd, Some(0.25));
    let id = row.id.as_str();
    let files = &workspace.transcripts[id];
    assert_eq!(files.len(), 1);
    assert_eq!(files["a"].position.offset, 50);
    assert_eq!(files["a"].tokens.output, 600);
    assert_eq!(files["a"].dedupe_key.as_deref(), Some("response-50"));
    assert_eq!(files["a"].cost_usd, Some(0.25));
    store
        .conn
        .execute("DELETE FROM sessions WHERE id = ?1", [id])
        .unwrap();
    let count: i64 = store
        .conn
        .query_row("SELECT count(*) FROM transcript_cursors", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(count, 0);
}

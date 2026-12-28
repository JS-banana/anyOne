use super::{reconciliation::insert_missing, *};
use crate::{agents::LaunchError, test_support::RealDaemon};

fn dormant_record(
    f: &Fixture,
    cwd: &Path,
    profile: i64,
    fingerprint: Option<(u32, i64)>,
    vendor: Option<(&str, &Path)>,
) -> Uuid {
    let (mut store, _) = store::Store::open_at(&f.home).unwrap();
    let uuid = crate::test_support::uuid();
    let project = store
        .insert_project(&store::ProjectFields {
            key: model::uuid_text(&uuid).into(),
            name: "Recovery project".into(),
            root_path: f.project.to_str().unwrap().into(),
            git_common_dir: None,
            sort_order: 1,
            created_at: 1,
        })
        .unwrap();
    crate::state::commands::insert_session(
        &mut store,
        uuid,
        project,
        cwd,
        store::SessionLaunch::Profile(profile),
        Lifecycle::Dormant,
        fingerprint,
    )
    .unwrap();
    if let Some((id, transcript)) = vendor {
        store
            .bind_vendor_session(model::uuid_text(&uuid), Some(id), transcript.to_str())
            .unwrap();
    }
    uuid
}

#[test]
fn cold_recovery_checks_the_saved_arguments_and_expires_a_superseded_review() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    let mut db = store::Store::open_at(&f.home).unwrap().0;
    let mut agy = db
        .load()
        .unwrap()
        .profiles
        .into_iter()
        .find(|p| p.id == 3)
        .unwrap();
    agy.fields.launch.extra_args_json = r#"["--dangerously-skip-permissions"]"#.into();
    db.update_profile(3, &agy.fields).unwrap();
    let original = dormant_record(&f, &f.project, 3, None, None);
    db.archive_session(model::uuid_text(&original), 10).unwrap();
    agy.fields.launch.extra_args_json = "[]".into();
    db.update_profile(3, &agy.fields).unwrap();
    drop(db);
    let other = dormant_record(&f, &f.project, 3, None, None);
    f.warm();
    let mut client = f.open();
    let open = client.workspace.reopen_session(Some(original)).unwrap();
    assert_eq!(client.result(open).unwrap(), Outcome::Session(original));
    let request = client.workspace.focus(original).unwrap();
    let warning = Outcome::LaunchReview {
        agent: crate::agents::AgentKind::Agy,
        risks: crate::ffi::ANYONE_LAUNCH_BYPASS,
        recovery: Some(original),
    };
    assert_eq!(client.result(request).unwrap(), warning);
    assert_eq!(row(&f.home, original).state, "Dormant");
    let select = client
        .workspace
        .focus_existing_at(other, Instant::now())
        .unwrap();
    client.result(select).unwrap();
    let stale = client.workspace.resolve_launch(request, true).unwrap();
    assert!(matches!(client.result(stale), Err(Error::Invalid)));
    assert!(remote_list(&f.home).is_empty());
    let request = client.workspace.focus(original).unwrap();
    assert_eq!(client.result(request).unwrap(), warning);
    let yes = client.workspace.resolve_launch(request, true).unwrap();
    assert_eq!(client.result(yes).unwrap(), Outcome::Done);
    assert_eq!(remote_list(&f.home)[0].uuid, original);
}

#[test]
fn activity_focus_after_reconciliation_does_not_start_a_dormant_session() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    f.warm();
    let uuid = dormant_record(&f, &f.project, 1, None, None);
    let mut client = f.open();
    client.snapshot(|s| session(s, uuid).is_some_and(|r| r.lifecycle == Lifecycle::Dormant));
    let focus = client
        .workspace
        .focus_existing_at(uuid, Instant::now())
        .unwrap();
    assert_eq!(client.result(focus).unwrap(), Outcome::Done);
    client.snapshot(|s| {
        s.focused == Some(uuid) && session(s, uuid).unwrap().lifecycle == Lifecycle::Dormant
    });
    assert!(remote_list(&f.home).is_empty());
    assert!(row(&f.home, uuid).pid.is_none());

    let resume = client.workspace.focus(uuid).unwrap();
    assert_eq!(client.result(resume).unwrap(), Outcome::Done);
    assert_eq!(remote_list(&f.home)[0].uuid, uuid);
}

#[test]
fn focus_waits_without_signalling_the_original_process_and_retries_after_exit() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    f.warm();
    let mut old = Process::new("/bin/sleep")
        .arg("12")
        .env_clear()
        .spawn()
        .unwrap();
    let pid = old.id();
    let time = crate::observe::start_time(pid as i32).unwrap().unwrap();
    let uuid = dormant_record(&f, &f.project, 1, Some((pid, time)), None);
    let mut client = f.open();
    client.snapshot(|s| session(s, uuid).is_some_and(|s| s.lifecycle == Lifecycle::Dormant));
    let now = Instant::now();
    let focus = client.workspace.focus(uuid).unwrap();
    client.snapshot(|s| s.focused == Some(uuid));
    let fence = client.workspace.set_app_active(true).unwrap();
    assert_eq!(client.result(fence).unwrap(), Outcome::Done);
    assert!(remote_list(&f.home).is_empty());
    assert!(matches!(
        client.result(focus),
        Err(Error::OldProcessRunning)
    ));
    assert!(now.elapsed() >= Duration::from_secs(3));
    assert!(old.try_wait().unwrap().is_none());
    let failure = row(&f.home, uuid);
    assert_eq!(failure.error.as_deref(), Some("原进程正在收尾，稍后再试"));
    assert_eq!(failure.pid, Some(pid));
    assert_eq!(failure.started, Some(time));
    old.kill().unwrap();
    old.wait().unwrap();
    let retry = client.workspace.focus(uuid).unwrap();
    assert_eq!(client.result(retry).unwrap(), Outcome::Done);
    let restored = remote_list(&f.home).pop().unwrap();
    assert_eq!(restored.uuid, uuid);
    let saved = row(&f.home, uuid);
    assert_eq!(saved.pid, Some(restored.pid as u32));
    assert_ne!(saved.started, Some(time));
    assert!(saved.error.is_none());
}

#[test]
fn dead_leader_with_a_live_worker_blocks_recovery_until_the_worker_exits() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    f.warm();
    let mut root = Process::new("/bin/sleep")
        .arg("60")
        .env_clear()
        .spawn()
        .unwrap();
    let pid = root.id();
    let started = crate::observe::start_time(pid as i32).unwrap().unwrap();
    let uuid = dormant_record(&f, &f.project, 1, Some((pid, started)), None);
    store::Store::open_at(&f.home)
        .unwrap()
        .0
        .record_dispatch(
            model::uuid_text(&uuid),
            model::dispatch_time().unwrap(),
            None,
        )
        .unwrap();
    let mut worker = crate::test_support::session_marker_child(model::uuid_text(&uuid));
    eventually(|| {
        crate::observe::session_workers(
            &std::collections::HashSet::from([uuid]),
            &Default::default(),
        )
        .is_ok_and(|found| found.contains_key(&uuid))
    });
    root.kill().unwrap();
    root.wait().unwrap();

    let mut client = f.open();
    client.snapshot(|s| session(s, uuid).is_some_and(|s| s.lifecycle == Lifecycle::Dormant));
    let focus = client.workspace.focus(uuid).unwrap();
    let result = client.result(focus);
    assert!(worker.try_wait().unwrap().is_none());
    assert!(
        remote_list(&f.home).is_empty(),
        "a surviving task still owns the UUID"
    );
    assert!(matches!(result, Err(Error::OldProcessRunning)));
    let saved = row(&f.home, uuid);
    assert_eq!((saved.pid, saved.started), (Some(pid), Some(started)));

    drop(worker.stdin.take());
    assert!(worker.wait().unwrap().success());
    let retry = client.workspace.focus(uuid).unwrap();
    assert_eq!(client.result(retry).unwrap(), Outcome::Done);
    let restored = remote_list(&f.home);
    assert_eq!(restored.len(), 1);
    assert_eq!(restored[0].uuid, uuid);
    let again = client.workspace.focus(uuid).unwrap();
    assert_eq!(client.result(again).unwrap(), Outcome::Done);
    let after = remote_list(&f.home);
    assert_eq!(after.len(), 1);
    assert_eq!(after[0].pid, restored[0].pid);
}

#[test]
fn a_recycled_leader_pid_does_not_block_recovery_or_receive_a_signal() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    f.warm();
    let mut unrelated = Process::new("/bin/sleep")
        .arg("60")
        .env_clear()
        .spawn()
        .unwrap();
    let pid = unrelated.id();
    let started = crate::observe::start_time(pid as i32).unwrap().unwrap();
    let uuid = dormant_record(&f, &f.project, 1, Some((pid, started - 1)), None);
    let mut client = f.open();
    let focus = client.workspace.focus(uuid).unwrap();
    let result = client.result(focus);
    assert!(unrelated.try_wait().unwrap().is_none());
    unrelated.kill().unwrap();
    unrelated.wait().unwrap();
    assert_eq!(result.unwrap(), Outcome::Done);
    assert_eq!(remote_list(&f.home)[0].uuid, uuid);
}

#[test]
fn recovery_without_fingerprint_waits_for_the_session_marker() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    f.warm();
    let uuid = dormant_record(&f, &f.project, 1, None, None);
    let (mut store, _) = store::Store::open_at(&f.home).unwrap();
    store
        .record_dispatch(
            model::uuid_text(&uuid),
            model::dispatch_time().unwrap(),
            None,
        )
        .unwrap();
    drop(store);
    let mut old = crate::test_support::session_marker_child(model::uuid_text(&uuid));
    eventually(|| {
        matches!(
            crate::observe::session_process(uuid.as_bytes()),
            Ok(crate::observe::SessionProcess::Running)
        )
    });
    let mut client = f.open();
    client.snapshot(|s| session(s, uuid).is_some_and(|s| s.lifecycle == Lifecycle::Dormant));
    let start = Instant::now();
    let focus = client.workspace.focus(uuid).unwrap();
    let result = client.result(focus);
    assert!(
        matches!(result, Err(Error::OldProcessRunning)),
        "{result:?}"
    );
    assert!(start.elapsed() >= Duration::from_secs(3));
    assert!(old.try_wait().unwrap().is_none());
    assert!(remote_list(&f.home).is_empty());
    old.kill().unwrap();
    old.wait().unwrap();
    let again = client.workspace.focus(uuid).unwrap();
    match client.result(again) {
        Ok(Outcome::Done) => (),
        Err(Error::RecoveryConfirmationRequired) => {
            let confirmation = client.workspace.confirm_recovery(uuid).unwrap();
            assert_eq!(client.result(confirmation).unwrap(), Outcome::Done);
        }
        result => panic!("{result:?}"),
    }
    assert_eq!(remote_list(&f.home)[0].uuid, uuid);
}

#[test]
fn cold_legacy_binding_does_not_read_an_exec_rollout_or_create_a_checkpoint() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    let vendor = "01234567-89ab-4cde-8abc-0123456789ab";
    let path = f
        .home
        .join(format!(".codex/sessions/rollout-old-{vendor}.jsonl"));
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let original = path.with_extension("saved");
    let header = |source: &str| {
        format!(
            "{}\n",
            serde_json::json!({
                "type":"session_meta", "payload":{"id":vendor,"cwd":f.project,"source":source}
            })
        )
    };
    fs::write(&original, header("cli")).unwrap();
    fs::write(
        &path,
        format!(
            "{}{}\n",
            header("exec"),
            serde_json::json!({
                "type":"event_msg","payload":{"type":"user_message","message":"unrelated exec"}
            })
        ),
    )
    .unwrap();
    let uuid = dormant_record(&f, &f.project, 2, None, Some((vendor, &path)));
    f.warm();
    let mut client = f.open();
    client.snapshot(|s| s.daemon_alive_sessions_valid);
    let focus = client.workspace.focus(uuid).unwrap();
    assert!(matches!(client.result(focus), Err(Error::Launch(_))));
    drop(client);
    let saved = store::Store::open_at(&f.home).unwrap().0.load().unwrap();
    assert_eq!(saved.sessions[0].title, None);
    assert!(!saved.transcripts.contains_key(model::uuid_text(&uuid)));
    fs::rename(&original, &path).unwrap();
    let mut client = f.open();
    let retry = client.workspace.focus(uuid).unwrap();
    assert_eq!(client.result(retry).unwrap(), Outcome::Done);
    assert_eq!(remote_list(&f.home)[0].uuid, uuid);
}

#[test]
fn doubtful_rollouts_never_replace_the_original_conversation() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    let vendor = "01234567-89ab-4cde-8abc-0123456789ab";
    let path = f
        .home
        .join(format!(".codex/sessions/rollout-saved-{vendor}.jsonl"));
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let header = |id: &str, cwd: &Path, source: &str| {
        format!(
            "{}\n",
            serde_json::json!({
                "type":"session_meta", "payload":{"id": id,"cwd":cwd,"source": source}
            })
        )
    };
    let record = header(vendor, &f.project, "cli");
    fs::write(&path, &record).unwrap();
    let uuid = dormant_record(&f, &f.project, 2, None, Some((vendor, &path)));
    let compressed = path.with_extension("jsonl.zst");
    fs::rename(&path, &compressed).unwrap();
    f.warm();
    let mut client = f.open();
    for content in [
        None,
        Some(String::new()),
        Some(header(vendor, &f.project, "exec")),
        Some(header(vendor, &f.home, "cli")),
        Some(header("other", &f.project, "cli")),
        Some("{partial".into()),
    ] {
        if let Some(data) = content {
            fs::write(&path, data).unwrap();
        }
        let focus = client.workspace.focus(uuid).unwrap();
        assert!(matches!(client.result(focus), Err(Error::Launch(_))));
        assert!(remote_list(&f.home).is_empty());
        let db = db(&f.home);
        assert_eq!(db.query_row(
            "SELECT count(*) FROM sessions WHERE id=?1 AND state='Dormant' AND vendor_session_id=?2 AND transcript_path=?3 AND reset_vendor_on_spawn=0",
            (model::uuid_text(&uuid), vendor, path.to_str().unwrap()), |r| r.get::<_, i64>(0)
        ).unwrap(), 1);
    }
    fs::rename(compressed, &path).unwrap();
    let focus = client.workspace.focus(uuid).unwrap();
    assert_eq!(client.result(focus).unwrap(), Outcome::Done);
    assert_eq!(remote_list(&f.home)[0].uuid, uuid);
}

#[test]
fn unreadable_and_missing_transcripts_keep_the_binding() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    let vendor = "01234567-89ab-4cde-8abc-0123456789ab";
    let path = f.home.join("old-rollout.jsonl");
    fs::write(&path, b"saved transcript\n").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
    let uuid = dormant_record(&f, &f.project, 2, None, Some((vendor, &path)));
    f.warm();
    let mut client = Client::open_inner(&f.home, None, None);
    client.snapshot(|s| session(s, uuid).is_some_and(|s| s.lifecycle == Lifecycle::Dormant));
    let stored = || {
        db(&f.home)
            .query_row(
                "SELECT vendor_session_id, transcript_path FROM sessions WHERE id = ?",
                [model::uuid_text(&uuid)],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .unwrap()
    };
    let original = stored();
    let attempt = client.workspace.focus(uuid).unwrap();
    assert!(matches!(
        client.result(attempt),
        Err(Error::Launch(LaunchError::TranscriptAccess(
            std::io::ErrorKind::PermissionDenied
        )))
    ));
    assert_eq!(stored(), original);
    assert_eq!(row(&f.home, uuid).state, "Dormant");
    assert!(remote_list(&f.home).is_empty());

    fs::remove_file(&path).unwrap();
    let attempt = client.workspace.focus(uuid).unwrap();
    assert!(matches!(
        client.result(attempt),
        Err(Error::Launch(LaunchError::TranscriptAccess(
            std::io::ErrorKind::NotFound
        )))
    ));
    assert_eq!(row(&f.home, uuid).state, "Dormant");
    assert_eq!(stored(), original);
    assert!(remote_list(&f.home).is_empty());
}

#[test]
fn dormant_focus_starts_only_the_selected_uuid_with_saved_or_zero_round_arguments() {
    let daemon = RealDaemon::new();
    let f = Fixture::new(daemon.home());
    let vendor = "01234567-89ab-4cde-8abc-0123456789ab";
    let transcript = f
        .home
        .join(format!(".claude/projects/project/{vendor}.jsonl"));
    fs::create_dir_all(transcript.parent().unwrap()).unwrap();
    fs::write(
        &transcript,
        format!(
            "{}\n",
            serde_json::json!({"type":"user","sessionId":vendor,"cwd":f.project})
        ),
    )
    .unwrap();
    for agent in ["claude", "codex"] {
        script(
            &f.bin.join(agent),
            r#"
            printf '%s\n' "$@" > "$HOME/args-$ANYONE_SESSION_ID"
            IFS= read -r line
        "#,
        );
    }
    f.warm();
    let resume = dormant_record(&f, &f.project, 1, None, Some((vendor, &transcript)));
    let zero = dormant_record(&f, &f.project, 2, None, None);
    let missing = dormant_record(&f, &f.project.join("removed"), 1, None, None);
    // Exercise recovery without a tap even when Cargo built one alongside anyoned.
    let daemon_dir = f.home.join("daemon-fixture");
    fs::create_dir(&daemon_dir).unwrap();
    let anyoned = daemon_dir.join("anyoned");
    fs::copy(daemon.executable(), &anyoned).unwrap();
    let mut client = Client::open_with_daemon(&f.home, f.hydrate(None), Some(anyoned));
    client.snapshot(|s| {
        s.sessions.len() == 3 && s.sessions.iter().all(|s| s.lifecycle == Lifecycle::Dormant)
    });
    let socket = f.home.join("run/anyoned.sock");
    assert!(!socket.exists());
    let failed = client.workspace.focus(missing).unwrap();
    assert!(matches!(
        client.result(failed),
        Err(Error::Launch(LaunchError::CwdUnavailable))
    ));
    assert!(!socket.exists());
    assert_eq!(
        row(&f.home, missing).error.as_deref(),
        Some("会话原来的工作目录不可用")
    );

    let args = |uuid| f.home.join(format!("args-{}", model::uuid_text(&uuid)));
    let focus = client.workspace.focus(resume).unwrap();
    assert_eq!(client.result(focus).unwrap(), Outcome::Done);
    assert_eq!(
        remote_list(&f.home)
            .into_iter()
            .map(|s| s.uuid)
            .collect::<Vec<_>>(),
        [resume]
    );
    eventually(|| {
        fs::read_to_string(args(resume)).is_ok_and(|line| line == format!("--resume\n{vendor}\n"))
    });
    let (snapshot, ..) = client.snapshot(|s| {
        session(s, resume).is_some_and(|s| s.core_id.is_some()) && s.focused == Some(resume)
    });
    assert_eq!(
        session(&snapshot, zero).unwrap().lifecycle,
        Lifecycle::Dormant
    );
    assert!(!args(zero).exists());
    assert!(!args(missing).exists());

    let focus = client.workspace.focus(zero).unwrap();
    assert_eq!(client.result(focus).unwrap(), Outcome::Done);
    eventually(|| fs::read_to_string(args(zero)).is_ok_and(|line| line.contains("--no-daemon")));
    let args = fs::read_to_string(args(zero)).unwrap();
    assert!(!args.lines().any(|arg| arg == "resume" || arg == vendor));
    assert_eq!(remote_list(&f.home).len(), 2);
    assert_eq!(row(&f.home, zero).state, "Starting");
    assert_eq!(row(&f.home, missing).state, "Dormant");
}

#[test]
fn persisted_uncertain_spawn_missing_on_reopen_is_exited_with_a_reason() {
    let temp = temp();
    let f = Fixture::new(temp.path());
    let uuid = insert_missing(&f.home, &f.project, "Starting");
    {
        let (mut store, _) = store::Store::open_at(&f.home).unwrap();
        store.mark_spawn_uncertain(model::uuid_text(&uuid)).unwrap();
    }
    let mut client = f.open();
    let (snapshot, ..) = client.snapshot(|s| session(s, uuid).is_some());
    let saved = session(&snapshot, uuid).unwrap();
    assert_eq!(saved.lifecycle, Lifecycle::Exited);
    assert!(
        saved
            .last_error
            .as_deref()
            .is_some_and(|text| text.contains("守护进程未找到"))
    );
    assert!(!f.home.join("run/anyoned.sock").exists());
}

#[test]
fn transient_list_error_retries_and_unblocks_existing_session_commands() {
    let temp = temp();
    let f = Fixture::new(temp.path());
    let uuid = insert_missing(&f.home, &f.project, "Live");
    let listener = bind(&f.home);
    let peer = thread::spawn(move || {
        let mut conn = accepted(listener, protocol::VERSION, 0);
        let Request::List { request_id } = request(&mut conn).unwrap() else {
            panic!("expected List")
        };
        let started = Instant::now();
        reply(
            &mut conn,
            Wire::Error {
                request_id,
                code: ErrorCode::System,
                message: String::new(),
            },
        );
        empty_list(&mut conn);
        assert!(started.elapsed() >= Duration::from_millis(250));
        assert!(request(&mut conn).is_none());
    });
    let mut client = f.open();
    client.wait(|e| matches!(e, Seen::Warning(Error::Runtime(RuntimeError::System))));
    client.snapshot(|s| session(s, uuid).is_some_and(|s| s.lifecycle == Lifecycle::Dormant));
    let close = client.workspace.close_session(uuid).unwrap();
    assert_eq!(client.result(close).unwrap(), Outcome::Done);
    assert!(row(&f.home, uuid).archived.is_some());
    drop(client);
    peer.join().unwrap();
}

#[test]
fn rejected_spawn_after_daemon_replacement_still_reconciles() {
    let temp = temp();
    let f = Fixture::new(temp.path());
    f.warm();
    let existing = insert_missing(&f.home, &f.project, "Live");
    let listener = bind(&f.home);
    let launch = listener.try_clone().unwrap();
    let path = f.home.join("run/anyoned.sock");
    let peer = thread::spawn(move || {
        // The client's replacement handshake waits for this test-owned PID.
        let mut old = Process::new("/bin/sleep")
            .arg("12")
            .env_clear()
            .spawn()
            .unwrap();
        let pid = old.id() as i32;
        let mut startup = accepted_pid(listener, protocol::VERSION + 1, 0, pid);
        assert!(request(&mut startup).is_none());
        let mut conn = accepted_pid(launch, protocol::VERSION + 1, 0, pid);
        let Request::Shutdown { request_id } = request(&mut conn).unwrap() else {
            panic!("expected Shutdown")
        };
        fs::remove_file(&path).unwrap();
        let compatible = UnixListener::bind(path).unwrap();
        reply(&mut conn, Wire::Ok { request_id });
        old.kill().unwrap();
        old.wait().unwrap();
        let mut conn = accepted_version(
            compatible,
            protocol::VERSION,
            0,
            std::process::id() as i32,
            anyoned::executable_version(Some(Path::new("/usr/bin/true"))),
        );
        let Request::Spawn { request_id, .. } = request(&mut conn).unwrap() else {
            panic!("expected Spawn")
        };
        reply(
            &mut conn,
            Wire::Error {
                request_id,
                code: ErrorCode::InvalidArgument,
                message: String::new(),
            },
        );
        empty_list(&mut conn);
        assert!(request(&mut conn).is_none());
    });
    // The mock installs the replacement socket; this harmless executable
    // fills the launch slot without starting another daemon.
    let mut client =
        Client::open_with_daemon(&f.home, f.hydrate(None), Some("/usr/bin/true".into()));
    client.wait(|e| {
        matches!(
            e,
            Seen::Warning(Error::Runtime(RuntimeError::DaemonIncompatible))
        )
    });
    let (initial, ..) = client.snapshot(|s| session(s, existing).is_some());
    let project = session(&initial, existing).unwrap().project_id;
    // Directory validation now precedes Spawn. Use a valid directory so
    // the replacement daemon's explicit rejection above is still exercised.
    let (create, uuid) = client
        .workspace
        .create_session(project, f.project.clone(), 1)
        .unwrap();
    assert!(matches!(
        client.result(create),
        Err(Error::Runtime(RuntimeError::Invalid))
    ));
    assert_eq!(row(&f.home, uuid).state, "Exited");
    client.snapshot(|s| session(s, existing).is_some_and(|s| s.lifecycle == Lifecycle::Dormant));
    drop(client);
    peer.join().unwrap();
}

#[test]
fn reconnect_focus_restores_visibility_without_another_set_visible() {
    let temp = temp();
    let f = Fixture::new(temp.path());
    f.warm();
    let listener = bind(&f.home);
    let reconnect = listener.try_clone().unwrap();
    let (drop_peer, disconnect) = mpsc::channel();
    let (listed, list_sent) = mpsc::channel();
    let peer = thread::spawn(move || {
        let mut conn = accepted(listener, protocol::VERSION, 0);
        empty_list(&mut conn);
        let Request::Spawn {
            request_id, uuid, ..
        } = request(&mut conn).unwrap()
        else {
            panic!("expected Spawn")
        };
        let session = live(uuid);
        reply(
            &mut conn,
            Wire::Spawned {
                request_id,
                uuid,
                pid: session.pid,
            },
        );
        disconnect.recv_timeout(WAIT).unwrap();
        drop(conn);
        let mut conn = accepted(reconnect, protocol::VERSION, 1);
        list(&mut conn, vec![session.clone()]);
        listed.send(()).unwrap();
        let mut attached = false;
        while let Some(req) = request(&mut conn) {
            match req {
                Request::Attach {
                    request_id,
                    uuid: target,
                    ..
                } => {
                    assert_eq!(target, uuid);
                    assert!(!attached);
                    attached = true;
                    reply(
                        &mut conn,
                        Wire::Attached {
                            request_id,
                            uuid,
                            pid: session.pid,
                            size: SIZE,
                            start: 0,
                            end: 0,
                            truncated: false,
                            restore: Vec::new(),
                            exit: None,
                        },
                    );
                    reply(
                        &mut conn,
                        Wire::Output {
                            uuid,
                            offset: 0,
                            bytes: b"reattached".to_vec(),
                        },
                    );
                }
                Request::List { request_id } => reply(
                    &mut conn,
                    Wire::Sessions {
                        request_id,
                        sessions: vec![session.clone()],
                    },
                ),
                Request::Restore { .. } => (),
                _ => panic!("unexpected request after reconnect"),
            }
        }
        assert!(attached);
    });
    let mut client = f.open();
    let project = client.project(&f.project);
    let uuid = client.launch(&f.project, project, 1);
    let show = client.workspace.set_visible(uuid, true).unwrap();
    client.result(show).unwrap();
    drop_peer.send(()).unwrap();
    list_sent.recv_timeout(WAIT).unwrap();
    client.snapshot(|s| {
        session(s, uuid)
            .is_some_and(|s| s.visible && s.core_id.is_none() && s.lifecycle == Lifecycle::Starting)
    });
    let focus = client.workspace.focus(uuid).unwrap();
    client.result(focus).unwrap();
    let (s, ..) = client.snapshot(|s| {
        s.focused == Some(uuid) && session(s, uuid).is_some_and(|s| s.core_id.is_some())
    });
    let id = session(&s, uuid).unwrap().core_id.unwrap();
    client.wait(|event| matches!(event, Seen::Dirty(core, _) if *core == id));
    eventually(|| {
        client
            .workspace
            .runtime()
            .screen_text(id)
            .is_ok_and(|s| s.contains("reattached"))
    });
    drop(client);
    peer.join().unwrap();
}

#[test]
fn rejected_attach_forgets_the_stale_ring_and_requests_a_list() {
    for (code, expected) in [
        (ErrorCode::UnknownSession, RuntimeError::Unknown),
        (ErrorCode::NotRunning, RuntimeError::NotRunning),
    ] {
        let temp = temp();
        let f = Fixture::new(temp.path());
        let uuid = insert_missing(&f.home, &f.project, "Exited");
        let listener = bind(&f.home);
        let (sent, listed) = mpsc::channel();
        let peer = thread::spawn(move || {
            let mut conn = accepted(listener, protocol::VERSION, 0);
            let mut exited = live(uuid);
            exited.exit = Some(Exit::Code(0));
            list(&mut conn, vec![exited]);
            let Request::Attach {
                request_id,
                uuid: target,
                ..
            } = request(&mut conn).unwrap()
            else {
                panic!("expected Attach")
            };
            assert_eq!(target, uuid);
            reply(
                &mut conn,
                Wire::Error {
                    request_id,
                    code,
                    message: String::new(),
                },
            );
            empty_list(&mut conn);
            sent.send(()).unwrap();
            assert!(request(&mut conn).is_none());
        });
        let mut client = f.open();
        let focus = client.workspace.focus(uuid).unwrap();
        assert!(matches!(client.result(focus), Err(Error::Runtime(error)) if error == expected));
        listed.recv_timeout(WAIT).unwrap();
        let focus = client.workspace.focus(uuid).unwrap();
        assert_eq!(client.result(focus).unwrap(), Outcome::Done);
        drop(client);
        peer.join().unwrap();
    }
}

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
        let (submitted, in_flight) = mpsc::channel();
        let (release, released) = mpsc::channel();
        let peer = thread::spawn(move || {
            let mut conn = accepted(listener, protocol::VERSION, 0);
            empty_list(&mut conn);
            let Request::Spawn { uuid, .. } = request(&mut conn).unwrap() else {
                panic!("expected Spawn")
            };
            submitted.send(()).unwrap();
            // Do not acknowledge or disconnect until a state command has
            // completed. Bound the wait even on a broken implementation.
            let _ = released.recv_timeout(Duration::from_secs(3));
            drop(conn);
            let mut conn = accepted(reconnect, protocol::VERSION, u32::from(exists));
            after_check.recv_timeout(WAIT).unwrap();
            list(&mut conn, exists.then(|| live(uuid)).into_iter().collect());
            if exists {
                let Request::Attach {
                    request_id,
                    uuid: attached,
                    ..
                } = request(&mut conn).unwrap()
                else {
                    panic!("expected automatic attach");
                };
                assert_eq!(uuid, attached);
                reply(
                    &mut conn,
                    Wire::Attached {
                        request_id,
                        uuid,
                        pid: std::process::id() as i32,
                        size: SIZE,
                        start: 0,
                        end: 0,
                        truncated: false,
                        restore: vec![],
                        exit: None,
                    },
                );
                while let Some(request) = request(&mut conn) {
                    assert!(matches!(request, Request::Restore { .. }));
                }
                return;
            }
            assert!(request(&mut conn).is_none());
        });
        let mut client = f.open();
        let project = client.project(&f.project);
        let (command, uuid) = client
            .workspace
            .create_session(project, f.project.clone(), 1)
            .unwrap();
        in_flight.recv_timeout(WAIT).unwrap();
        let start = Instant::now();
        let visible = client.workspace.set_window_visible(false).unwrap();
        assert_eq!(client.result(visible).unwrap(), Outcome::Done);
        let elapsed = start.elapsed();
        assert!(
            elapsed < Duration::from_secs(1),
            "blocked by Spawn for {elapsed:?}"
        );
        release.send(()).unwrap();
        assert!(matches!(client.result(command), Err(Error::SpawnUncertain)));
        let waiting = row(&f.home, uuid);
        assert_eq!(waiting.state, "Starting");
        assert!(waiting.error.is_none() && waiting.archived.is_none());
        continue_list.send(()).unwrap();
        let want = if exists {
            Lifecycle::Starting
        } else {
            Lifecycle::Exited
        };
        let (s, ..) = client.snapshot(|s| {
            session(s, uuid).is_some_and(|s| {
                s.lifecycle == want && s.pid.is_some() == exists && s.core_id.is_some() == exists
            })
        });
        let record = row(&f.home, uuid);
        assert_eq!(record.state, want.as_str());
        assert_eq!(record.error.is_some(), !exists);
        assert_eq!(record.started.is_some(), exists);
        assert_eq!(record.pid, exists.then_some(std::process::id()));
        assert!(!session(&s, uuid).unwrap().visible);
        drop(client);
        peer.join().unwrap();
    }
}

#[test]
fn silent_spawn_expires_and_a_late_success_can_only_return_via_list() {
    let home = temp();
    let f = Fixture::new(home.path());
    f.warm();
    let listener = bind(&f.home);
    let mut client = f.open();
    let mut peer = accepted(listener, protocol::VERSION, 0);
    empty_list(&mut peer);
    let project = client.project(&f.project);
    let (create, uuid) = client
        .workspace
        .create_session(project, f.project.clone(), 1)
        .unwrap();
    let Some(Request::Spawn { request_id, .. }) = request(&mut peer) else {
        panic!("expected Spawn")
    };
    // Keep this socket open. No reply, failure or other IO wakes the driver.
    assert!(matches!(client.result(create), Err(Error::SpawnUncertain)));
    assert_eq!(row(&f.home, uuid).state, "Starting");
    let Some(Request::List {
        request_id: checking,
    }) = request(&mut peer)
    else {
        panic!("missing uncertainty check")
    };
    reply(
        &mut peer,
        Wire::Spawned {
            request_id,
            uuid,
            pid: std::process::id() as i32,
        },
    );
    reply(
        &mut peer,
        Wire::Error {
            request_id: checking,
            code: ErrorCode::Busy,
            message: String::new(),
        },
    );
    let focus = client.workspace.focus(uuid).unwrap();
    assert_eq!(client.result(focus).unwrap(), Outcome::Done);
    let (waiting, ..) = client.snapshot(|s| s.focused == Some(uuid));
    assert!(session(&waiting, uuid).unwrap().core_id.is_none());
    list(&mut peer, vec![live(uuid)]);
    let (new_id, target) = reconciliation::attachment(&mut peer);
    assert_eq!(target, uuid);
    assert_ne!(new_id, request_id);
    reconciliation::attached(&mut peer, new_id, uuid, 0);
    let (restored, ..) = client.snapshot(|s| session(s, uuid).is_some_and(|r| r.core_id.is_some()));
    assert_eq!(
        session(&restored, uuid).unwrap().core_id,
        Some(u64::from(new_id))
    );
    assert!(
        client
            .workspace
            .runtime()
            .screen_text(u64::from(request_id))
            .is_err()
    );
    assert_eq!(row(&f.home, uuid).pid, Some(std::process::id()));
}

#[test]
fn archived_close_intent_reissues_close_instead_of_reinserting() {
    let temp = temp();
    let f = Fixture::new(temp.path());
    f.warm();
    let uuid = insert_missing(&f.home, &f.project, "Live");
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

#[test]
fn incomplete_scan_requires_confirmation_for_a_previously_dispatched_session() {
    use crate::observe::SessionProcess;
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    f.warm();
    let uuid = dormant_record(&f, &f.project, 1, None, None);
    let never_dispatched = dormant_record(&f, &f.project, 1, None, None);
    let (mut store, _) = store::Store::open_at(&f.home).unwrap();
    store
        .record_dispatch(
            model::uuid_text(&uuid),
            model::dispatch_time().unwrap(),
            None,
        )
        .unwrap();
    let saved = store.load().unwrap();
    let mut state = State::new(
        store,
        saved,
        Arc::new(daemon.runtime(Box::new(|_, _| {}))),
        Arc::default(),
        f.home.clone(),
        Arc::new(|_| {}),
    );
    state.scan_session = |_| Ok(SessionProcess::Incomplete);
    state.listed(Ok(vec![]));
    state.command(1, Action::Focus(uuid, Instant::now()));
    state.tick_recovery();
    assert!(state.sessions[state.index(uuid).unwrap()].needs_recovery_confirmation());
    assert!(remote_list(&f.home).is_empty());

    state.command(2, Action::ConfirmRecovery(uuid));
    state.scan_session = |_| Ok(SessionProcess::Running);
    state.tick_recovery();
    assert!(state.recovery.is_some());
    assert!(remote_list(&f.home).is_empty());
    state.scan_session = |_| Ok(SessionProcess::Incomplete);
    state.tick_recovery();
    finish_test_launch(&mut state);
    assert_eq!(remote_list(&f.home)[0].uuid, uuid);

    state.command(3, Action::Focus(never_dispatched, Instant::now()));
    state.tick_recovery();
    finish_test_launch(&mut state);
    assert!(
        remote_list(&f.home)
            .iter()
            .any(|remote| remote.uuid == never_dispatched)
    );
}

#[test]
fn agy_directory_conflict_is_shown_without_losing_saved_history() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    let original = f.home.join("old/.gemini/antigravity-cli");
    let transcript = original.join("brain/old/.system_generated/logs/transcript.jsonl");
    fs::create_dir_all(transcript.parent().unwrap()).unwrap();
    fs::write(&transcript, b"history").unwrap();
    f.warm();
    let uuid = dormant_record(&f, &f.project, 3, None, Some(("old", &transcript)));
    let mut client = f.open();
    let focus = client.workspace.focus(uuid).unwrap();
    assert!(matches!(
        client.result(focus),
        Err(Error::Launch(LaunchError::TranscriptDirectoryConflict))
    ));
    client.snapshot(|s| {
        session(s, uuid).is_some_and(|s| {
            s.lifecycle == Lifecycle::Dormant
                && s.last_error.as_deref() == Some("原转录与当前启动的数据目录不一致")
        })
    });
    let (mut store, _) = store::Store::open_at(&f.home).unwrap();
    let saved = store.load().unwrap().sessions.pop().unwrap();
    assert_eq!(saved.vendor_session_id.as_deref(), Some("old"));
    assert_eq!(
        saved.transcript_path.as_deref().map(Path::new),
        Some(transcript.as_path())
    );
    assert!(saved.dispatched_at.is_none() && remote_list(&f.home).is_empty());
}

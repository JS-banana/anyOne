use super::*;

const VENDOR: &str = "01234567-89ab-4cde-8abc-0123456789ab";

fn set_codex_home(f: &Fixture) {
    let (mut store, _) = store::Store::open_at(&f.home).unwrap();
    let mut codex = store
        .load()
        .unwrap()
        .profiles
        .into_iter()
        .find(|p| p.fields.agent_kind == "codex")
        .unwrap();
    codex.fields.launch.extra_env_json = r#"{"CODEX_HOME":"vendor-data"}"#.into();
    store.update_profile(codex.id, &codex.fields).unwrap();
}

fn binding(home: &Path, uuid: Uuid) -> (Option<String>, Option<String>) {
    db(home)
        .query_row(
            "SELECT vendor_session_id, transcript_path FROM sessions WHERE id = ?",
            [model::uuid_text(&uuid)],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap()
}

#[test]
fn codex_probes_on_launch_running_and_attach() {
    for trigger in ["launch", "running", "attach"] {
        let daemon = Embedded::new();
        let f = Fixture::new(daemon.home.path());
        set_codex_home(&f);
        let path = f
            .project
            .join(format!("vendor-data/sessions/rollout-test-{VENDOR}.jsonl"));
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            format!(
                "{}\n",
                serde_json::json!({
                    "type": "session_meta", "payload": {"id": VENDOR, "cwd": f.project},
                })
            ),
        )
        .unwrap();
        std::os::unix::fs::symlink(&path, f.home.join("rollout")).unwrap();
        script(
            &f.bin.join("codex"),
            r#"
            while [ ! -e "$HOME/open" ]; do /bin/sleep .01; done
            exec 3< "$HOME/rollout"
            printf '\033]2;Descriptor open\007'
            if [ -e "$HOME/working" ]; then printf '\033]7501;state=working:app=codex\007'; fi
            IFS= read -r command
        "#,
        );
        f.warm();
        if trigger == "launch" {
            fs::write(f.home.join("open"), b"").unwrap();
        }
        let mut client = f.open();
        let project = client.project(&f.project);
        let uuid = client.launch(&f.project, project, 2);
        match trigger {
            "running" => {
                // Open after the last launch deadline. Entering Running is the
                // only event that can arm a fresh round on this attachment.
                client.wait(|event| matches!(event, Seen::VendorRoundDrained(id) if *id == uuid));
                assert_eq!(binding(&f.home, uuid), (None, None));
                fs::write(f.home.join("working"), b"").unwrap();
                fs::write(f.home.join("open"), b"").unwrap();
                client.snapshot(|s| {
                    session(s, uuid).is_some_and(|s| s.lifecycle == Lifecycle::Running)
                });
            }
            "attach" => {
                drop(client);
                client = f.open();
                client.snapshot(|s| session(s, uuid).is_some_and(|s| s.core_id.is_none()));
                fs::write(f.home.join("open"), b"").unwrap();
                eventually(|| remote_list(&f.home)[0].tail > 0);
                assert_eq!(binding(&f.home, uuid), (None, None));
                let request = client.workspace.focus(uuid).unwrap();
                assert_eq!(client.result(request).unwrap(), Outcome::Done);
            }
            _ => (),
        }
        eventually(|| binding(&f.home, uuid).0.as_deref() == Some(VENDOR));
        assert_eq!(
            binding(&f.home, uuid).1.as_deref().map(Path::new),
            Some(path.canonicalize().unwrap().as_path()),
        );
    }
}

#[test]
fn codex_exit_does_not_claim_another_sessions_rollout() {
    for claimed in [false, true] {
        let daemon = Embedded::new();
        let f = Fixture::new(daemon.home.path());
        let dir = f.home.join(".codex/sessions");
        let path = dir.join(format!("rollout-peer-{VENDOR}.jsonl"));
        fs::create_dir_all(dir).unwrap();
        script(
            &f.bin.join("codex"),
            &format!(
                r#"
            IFS= read -r command
            if [ "$command" = "hold" ]; then
                exec 3< "$HOME/.codex/sessions/rollout-peer-{VENDOR}.jsonl"
                printf '\033]7501;state=working:app=codex\007'
                IFS= read -r command
            fi
        "#
            ),
        );
        f.warm();
        let mut client = f.open();
        let project = client.project(&f.project);
        let first = client.launch(&f.project, project, 2);
        let second = client.launch(&f.project, project, 2);
        let (snapshot, ..) =
            client.snapshot(|s| s.sessions.iter().filter(|s| s.core_id.is_some()).count() == 2);
        let core = |uuid| session(&snapshot, uuid).unwrap().core_id.unwrap();
        fs::write(
            &path,
            format!(
                "{}\n",
                serde_json::json!({"type":"session_meta","payload":{"id":VENDOR,"cwd":f.project}})
            ),
        )
        .unwrap();
        if claimed {
            client
                .workspace
                .runtime()
                .write(core(second), b"hold\n")
                .unwrap();
            eventually(|| binding(&f.home, second).0.as_deref() == Some(VENDOR));
        }
        client
            .workspace
            .runtime()
            .write(core(first), b"exit\n")
            .unwrap();
        client.snapshot(|s| session(s, first).is_some_and(|s| s.lifecycle == Lifecycle::Exited));
        assert_eq!(binding(&f.home, first), (None, None));
        assert_eq!(binding(&f.home, second).0.is_some(), claimed);
    }
}

#[test]
fn agy_uses_its_open_database_and_reads_the_bound_transcript() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    let root = f.home.join(".gemini/antigravity-cli");
    let database = root.join("conversations/example.db");
    let log = root.join("brain/example/.system_generated/logs/transcript.jsonl");
    fs::create_dir_all(database.parent().unwrap()).unwrap();
    fs::create_dir_all(log.parent().unwrap()).unwrap();
    fs::write(&database, b"fixture").unwrap();
    fs::write(
        &log,
        "{\"type\":\"USER_INPUT\",\"source\":\"USER_EXPLICIT\",\"content\":\"Agy first prompt\"}\n",
    )
    .unwrap();
    script(
        &f.bin.join("agy"),
        r#"
        exec 3< "$HOME/.gemini/antigravity-cli/conversations/example.db"
        IFS= read -r command
    "#,
    );
    f.warm();
    let mut client = f.open();
    let project = client.project(&f.project);
    let uuid = client.launch(&f.project, project, 3);
    client.snapshot(|s| {
        session(s, uuid).is_some_and(|s| s.title.as_deref() == Some("Agy first prompt"))
    });
    let (id, path) = binding(&f.home, uuid);
    assert_eq!(id.as_deref(), Some("example"));
    assert_eq!(
        Path::new(path.as_deref().unwrap()).canonicalize().unwrap(),
        log.canonicalize().unwrap()
    );
}

#[test]
fn codex_exit_checks_for_a_rollout_it_never_held_open() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    set_codex_home(&f);
    let dir = f.project.join("vendor-data/sessions");
    fs::create_dir_all(&dir).unwrap();
    script(
        &f.bin.join("codex"),
        &format!(
            r#"
        printf '{{"type":"session_meta","payload":{{"id":"{VENDOR}","cwd":"%s"}}}}\n' "$PWD" \
            > "$CODEX_HOME/sessions/rollout-fast-{VENDOR}.jsonl"
        exit 0
    "#
        ),
    );
    f.warm();
    let mut client = f.open();
    let project = client.project(&f.project);
    let uuid = client.launch(&f.project, project, 2);
    client.snapshot(|s| session(s, uuid).is_some_and(|s| s.lifecycle == Lifecycle::Exited));
    assert_eq!(binding(&f.home, uuid).0.as_deref(), Some(VENDOR));
}

#[test]
fn known_vendor_ids_backfill_paths_and_keep_manual_names() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    f.warm();
    let mut client = f.open();
    let project = client.project(&f.project);
    for (profile, root, prefix, prompt, manual) in [
        (
            1,
            ".claude/projects",
            "",
            "{\"type\":\"user\",\"message\":{\"content\":\"Claude prompt\"}}\n",
            None,
        ),
        (
            4,
            ".pi/agent/sessions",
            "date_",
            "{\"type\":\"message\",\"message\":{\"role\":\"user\",\"content\":[{\"type\":\"text\",\"text\":\"Pi prompt\"}]}}\n",
            Some("Pinned name"),
        ),
    ] {
        let uuid = client.launch(&f.project, project, profile);
        assert_eq!(
            binding(&f.home, uuid),
            (Some(model::uuid_text(&uuid).into()), None)
        );
        if let Some(title) = manual {
            let request = client.workspace.rename_session(uuid, title.into()).unwrap();
            client.result(request).unwrap();
        }
        let dir = f.home.join(root).join("project");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("{prefix}{}.jsonl", model::uuid_text(&uuid)));
        fs::write(&path, prompt).unwrap();
        eventually(|| binding(&f.home, uuid).1.is_some());
        if manual.is_some() {
            // Wait until any title work following the binding has completed.
            let fence = client.workspace.set_app_active(true).unwrap();
            client.result(fence).unwrap();
        }
        let expected = manual.unwrap_or("Claude prompt");
        let (snapshot, ..) = client.snapshot(|s| {
            (manual.is_none() || s.app_active)
                && session(s, uuid).is_some_and(|s| s.title.as_deref() == Some(expected))
        });
        assert_eq!(
            session(&snapshot, uuid).unwrap().title_is_manual,
            manual.is_some()
        );
        assert_eq!(
            binding(&f.home, uuid).1.as_deref().map(Path::new),
            Some(path.canonicalize().unwrap().as_path())
        );
    }
}

#[test]
fn codex_title_reads_partial_lines_only_at_state_changes_and_keeps_the_first_prompt() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    let path = f
        .home
        .join(format!(".codex/sessions/rollout-title-{VENDOR}.jsonl"));
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let header = format!(
        "{}\n",
        serde_json::json!({"type":"session_meta","payload":{"id":VENDOR,"cwd":f.project}})
    );
    fs::write(&path, &header).unwrap();
    script(
        &f.bin.join("codex"),
        &format!(
            r#"
        exec 3< "$HOME/.codex/sessions/rollout-title-{VENDOR}.jsonl"
        while IFS= read -r state; do
            printf '\033]7501;state=%s:app=codex\007' "$state"
        done
    "#
        ),
    );
    f.warm();
    let mut client = f.open();
    let project = client.project(&f.project);
    let uuid = client.launch(&f.project, project, 2);
    eventually(|| binding(&f.home, uuid).1.is_some());
    let mut transcript = fs::OpenOptions::new().append(true).open(&path).unwrap();
    let mut after = 0;
    let (snapshot, ..) = client.snapshot(|s| session(s, uuid).is_some_and(|s| s.core_id.is_some()));
    let id = session(&snapshot, uuid).unwrap().core_id.unwrap();
    let write_state = |client: &mut Client, input, state, after: &mut i64| {
        client.workspace.runtime().write(id, input).unwrap();
        let (s, ..) = client.snapshot(|s| {
            session(s, uuid).is_some_and(|s| s.lifecycle == state && s.last_active_at > *after)
        });
        let s = session(&s, uuid).unwrap().clone();
        *after = s.last_active_at;
        s
    };
    transcript
        .write_all(
            b"{\"type\":\"event_msg\",\"payload\":{\"type\":\"user_message\",\"message\":\"First",
        )
        .unwrap();
    let running = write_state(&mut client, b"working\n", Lifecycle::Running, &mut after);
    assert!(running.title.is_none());
    let done = write_state(&mut client, b"done\n", Lifecycle::Ready, &mut after);
    assert!(done.title.is_none());
    transcript.write_all(b" prompt\"}}\n").unwrap();
    client.workspace.runtime().write(id, b"idle\n").unwrap();
    let (snapshot, ..) = client
        .snapshot(|s| session(s, uuid).is_some_and(|s| s.title.as_deref() == Some("First prompt")));
    let ready = session(&snapshot, uuid).unwrap();
    assert_eq!(ready.lifecycle, Lifecycle::Ready);
    assert_eq!(ready.last_active_at, after);
    assert_eq!(ready.title.as_deref(), Some("First prompt"));
    fs::write(&path, format!("{header}{{\"type\":\"event_msg\",\"payload\":{{\"type\":\"user_message\",\"message\":\"Second prompt\"}}}}\n")).unwrap();
    let running = write_state(&mut client, b"working\n", Lifecycle::Running, &mut after);
    assert_eq!(running.title.as_deref(), Some("First prompt"));
}

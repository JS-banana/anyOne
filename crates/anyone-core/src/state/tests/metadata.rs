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
                fs::write(f.home.join("open"), b"").unwrap();
                eventually(|| remote_list(&f.home)[0].tail > 0);
                assert_eq!(binding(&f.home, uuid), (None, None));
                client = f.open();
                client.snapshot(|s| session(s, uuid).is_some_and(|s| s.core_id.is_some()));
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
            // A read-only descriptor in a different process is not proof
            // that a rollout already bound to its owner can be claimed again.
            client
                .workspace
                .runtime()
                .write(core(first), b"hold\n")
                .unwrap();
            client
                .snapshot(|s| session(s, first).is_some_and(|s| s.lifecycle == Lifecycle::Running));
            client.wait(|event| matches!(event, Seen::VendorRoundDrained(id) if *id == first));
            assert_eq!(binding(&f.home, first), (None, None));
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
fn codex_fast_exit_without_observed_ownership_keeps_the_binding_empty() {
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
    assert!(dir.join(format!("rollout-fast-{VENDOR}.jsonl")).is_file());
    assert_eq!(binding(&f.home, uuid), (None, None));
}

#[test]
fn codex_exit_cannot_claim_an_external_cli_or_shell_exec_in_the_same_directory() {
    for shell in [false, true] {
        let daemon = Embedded::new();
        let f = Fixture::new(daemon.home.path());
        let dir = f.home.join(".codex/sessions");
        fs::create_dir_all(&dir).unwrap();
        let rollout = dir.join(format!("rollout-other-{VENDOR}.jsonl"));
        script(
            &f.bin.join("codex"),
            &format!(
                r#"
            if [ "$1" != exec ] && [ "$1" != cli ]; then IFS= read -r line; exit 0; fi
            cat > "$HOME/.codex/sessions/rollout-other-{VENDOR}.jsonl" <<EOF
{{"type":"session_meta","payload":{{"source":"$1","id":"{VENDOR}","cwd":"$PWD"}}}}
{{"type":"event_msg","payload":{{"type":"user_message","message":"Another task"}}}}
{{"type":"event_msg","payload":{{"type":"token_count","info":{{"total_token_usage":{{"output_tokens":550}}}}}}}}
EOF
        "#
            ),
        );
        if shell {
            let hydrate = fs::read_to_string(&f.shell).unwrap();
            script(
                &f.shell,
                &format!("if [ \"$1\" = -l ]; then codex exec fixture; exit; fi\n{hydrate}"),
            );
        }
        f.warm();
        let mut client = f.open();
        let project = client.project(&f.project);
        let uuid = client.launch(&f.project, project, 2);
        let (snapshot, ..) =
            client.snapshot(|s| session(s, uuid).is_some_and(|s| s.core_id.is_some()));
        let id = session(&snapshot, uuid).unwrap().core_id.unwrap();
        if shell {
            let other = client.launch(&f.project, project, 5);
            client
                .snapshot(|s| session(s, other).is_some_and(|s| s.lifecycle == Lifecycle::Exited));
        } else {
            assert!(
                Process::new(f.bin.join("codex"))
                    .arg("cli")
                    .env_clear()
                    .env("HOME", &f.home)
                    .current_dir(&f.project)
                    .status()
                    .unwrap()
                    .success()
            );
        }
        assert!(
            fs::read_to_string(&rollout)
                .unwrap()
                .contains("Another task")
        );
        client.workspace.runtime().write(id, b"exit\n").unwrap();
        let (snapshot, ..) =
            client.snapshot(|s| session(s, uuid).is_some_and(|s| s.lifecycle == Lifecycle::Exited));
        let ended = session(&snapshot, uuid).unwrap();
        assert_eq!(binding(&f.home, uuid), (None, None));
        assert_eq!(ended.title, None);
        assert_eq!(ended.tokens_output, 0);
    }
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

#[test]
fn vendor_lookup_uses_dispatch_directory_after_environment_refresh_and_on_reopen() {
    for trigger in ["working", "attach", "exit"] {
        let daemon = Embedded::new();
        let f = Fixture::new(daemon.home.path());
        let a = f.home.join("cached");
        let b = f.home.join("refreshed");
        let gate = f.home.join("refresh");
        let emit = fs::read_to_string(&f.shell).unwrap();
        script(
            &f.shell,
            &format!(
                r#"
            {emit}
            printf 'CODEX_HOME=%s\000' "$TEST_CODEX_HOME"
        "#
            ),
        );
        let hydrate = |directory: &Path, gate: Option<&Path>| {
            let shell = f.shell.clone();
            let mut vars = f.vars(gate);
            vars.push(("TEST_CODEX_HOME".into(), directory.as_os_str().into()));
            Box::new(move |home: &Path, cancelled: &dyn Fn() -> bool| {
                env::refresh_from(home, &shell, vars, None, cancelled)
            }) as Box<Hydrate>
        };
        hydrate(&a, None)(&f.home, &|| false).unwrap();
        script(
            &f.bin.join("codex"),
            &format!(
                r#"
            while [ ! -e "$HOME/go" ]; do /bin/sleep .01; done
            name="$CODEX_HOME/sessions/rollout-test-{VENDOR}.jsonl"
            printf '{{"type":"session_meta","payload":{{"id":"{VENDOR}","cwd":"%s"}}}}\n' "$PWD" > "$name"
            if [ -e "$HOME/exit" ]; then exit 0; fi
            exec 3< "$name"
            printf '\033]7501;state=working:app=codex\007'
            IFS= read -r command
        "#
            ),
        );
        fs::create_dir_all(a.join("sessions")).unwrap();
        fs::create_dir_all(b.join("sessions")).unwrap();
        if trigger == "exit" {
            fs::write(f.home.join("exit"), b"").unwrap();
        }
        let mut client = Client::open(&f.home, hydrate(&b, Some(&gate)));
        let project = client.project(&f.project);
        let uuid = client.launch(&f.project, project, 2);
        let (mut store, _) = store::Store::open_at(&f.home).unwrap();
        let saved = store.load().unwrap().sessions.pop().unwrap();
        assert!(saved.dispatched_at.is_some());
        assert_eq!(saved.vendor_data_dir.as_deref(), Some(a.as_path()));
        fs::write(&gate, b"").unwrap();
        client.snapshot(|s| s.environment_refresh.is_some_and(|(ok, _)| ok));
        if trigger == "attach" {
            drop(client);
            fs::write(f.home.join("go"), b"").unwrap();
            eventually(|| remote_list(&f.home)[0].tail > 0);
            client = Client::open_inner(&f.home, None, None);
            client.snapshot(|s| session(s, uuid).is_some_and(|s| s.core_id.is_some()));
        } else {
            if trigger == "working" {
                client.wait(|event| matches!(event, Seen::VendorRoundDrained(id) if *id == uuid));
            }
            fs::write(f.home.join("go"), b"").unwrap();
            if trigger == "exit" {
                client.snapshot(|s| {
                    session(s, uuid).is_some_and(|s| s.lifecycle == Lifecycle::Exited)
                });
                assert_eq!(binding(&f.home, uuid), (None, None));
                assert!(
                    a.join(format!("sessions/rollout-test-{VENDOR}.jsonl"))
                        .exists()
                );
                assert_eq!(fs::read_dir(b.join("sessions")).unwrap().count(), 0);
                continue;
            }
        }
        eventually(|| binding(&f.home, uuid).0.as_deref() == Some(VENDOR));
        let path = a
            .join(format!("sessions/rollout-test-{VENDOR}.jsonl"))
            .canonicalize()
            .unwrap();
        assert_eq!(
            binding(&f.home, uuid).1.as_deref().map(Path::new),
            Some(path.as_path())
        );
        assert_eq!(fs::read_dir(b.join("sessions")).unwrap().count(), 0);
    }
}

#[test]
fn exit_scan_cannot_claim_a_rollout_written_while_the_session_was_dormant() {
    for recorded in [false, true] {
        let daemon = Embedded::new();
        let f = Fixture::new(daemon.home.path());
        let (mut store, _) = store::Store::open_at(&f.home).unwrap();
        let project =
            crate::test_support::project(&mut store, &f.project, "prior-rollout", "Prior rollout");
        let uuid = crate::test_support::uuid();
        let saved = crate::state::commands::insert_session(
            &mut store,
            uuid,
            project,
            &f.project,
            store::SessionLaunch::Profile(2),
            Lifecycle::Dormant,
            None,
        )
        .unwrap();
        let directory = f.home.join("vendor");
        let path = directory.join(format!("sessions/rollout-unrelated-{VENDOR}.jsonl"));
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
        let created = fs::metadata(&path)
            .unwrap()
            .created()
            .unwrap()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_micros() as i64;
        if recorded {
            store
                .record_dispatch(&saved.id, created + 1, Some(&directory))
                .unwrap();
        }
        drop(store);
        let (mut store, _) = store::Store::open_at(&f.home).unwrap();
        let rows = store.load().unwrap();
        let mut state = State::new(
            store,
            rows,
            Arc::new(daemon.runtime(Box::new(|_, _| {}))),
            Arc::default(),
            f.home.clone(),
            Arc::new(|_| {}),
        );
        state.listed(Ok(vec![Remote {
            uuid,
            pid: std::process::id() as i32,
            size: SIZE,
            head: 0,
            tail: 0,
            exit: Some(Exit::Code(0)),
            group_alive: false,
        }]));
        assert_eq!(binding(&f.home, uuid), (None, None));
        assert_eq!(row(&f.home, uuid).state, "Exited");
    }
}

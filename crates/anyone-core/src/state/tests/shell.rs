//! Real PTY and job control with a local, inert status reporter. No vendor
//! executable or login is required for these tests.
use super::*;

#[test]
fn login_shell_keeps_tty_directory_and_variables_across_client_restart() {
    let daemon = Embedded::new();
    let mut f = Fixture::new(&daemon.home.path().canonicalize().unwrap());
    f.shell = "/bin/zsh".into();
    fs::create_dir(f.project.join("中文 空格")).unwrap();
    // HOME and the environment passed to zsh are private to the fixture.
    fs::write(
        f.home.join(".zshrc"),
        r#"
        HISTFILE=/dev/null
        [[ -o login && -o interactive && -t 0 && -t 1 && -t 2 ]] || exit 8
        print -r -- "$$ $TTY $TERM $COLORTERM $TERM_PROGRAM $ANYONE_SESSION_ID" >> "$HOME/started"
        "#,
    )
    .unwrap();
    f.warm();
    let mut client = f.open();
    let launch = client
        .workspace
        .queue_terminal(0, f.project.clone())
        .unwrap();
    let Outcome::Session(uuid) = client.result(launch).unwrap() else {
        panic!("expected a terminal")
    };
    let live = |s: &WorkspaceSnapshot| {
        session(s, uuid).is_some_and(|s| s.core_id.is_some() && s.lifecycle == Lifecycle::Ready)
    };
    let (first, ..) = client.snapshot(live);
    let original = session(&first, uuid).unwrap();
    let pid = original.pid.unwrap();
    assert_eq!(original.agent_kind, "shell");
    let started = f.home.join("started");
    eventually(|| fs::read_to_string(&started).is_ok_and(|contents| contents.ends_with('\n')));
    let greeting = fs::read_to_string(&started).unwrap();
    assert_eq!(greeting.lines().count(), 1);
    assert!(greeting.starts_with(&format!("{pid} /dev/tty")));
    assert!(greeting.ends_with(&format!(
        " xterm-256color truecolor anyOne {}\n",
        model::uuid_text(&uuid)
    )));
    let shell_line = r#"print -r -- "$$ $TTY $PWD $kept""#;
    client
        .workspace
        .runtime()
        .write(
            original.core_id.unwrap(),
            format!(
                "cd '中文 空格' && export kept=第一项 && {shell_line} | /usr/bin/tee ~/before\n"
            )
            .as_bytes(),
        )
        .unwrap();
    let expected = format!(
        "{} {} {} 第一项\n",
        pid,
        greeting.split_whitespace().nth(1).unwrap(),
        f.project.join("中文 空格").display()
    );
    let proof =
        |file: &str| fs::read_to_string(f.home.join(file)).is_ok_and(|line| line == expected);
    eventually(|| proof("before"));
    drop(client);
    let mut reopened = f.open();
    let (after, ..) = reopened.snapshot(live);
    let restored = session(&after, uuid).unwrap();
    assert_eq!(
        (restored.pid, restored.run_us),
        (Some(pid), original.run_us)
    );
    assert_eq!(after.sessions.len(), 1);
    reopened
        .workspace
        .runtime()
        .write(
            restored.core_id.unwrap(),
            format!("{shell_line} > ~/after\n").as_bytes(),
        )
        .unwrap();
    eventually(|| proof("after"));
    assert_eq!(fs::read_to_string(started).unwrap(), greeting);
    let close = reopened.workspace.close_session(uuid).unwrap();
    reopened.result(close).unwrap();
    eventually(|| row(&f.home, uuid).archived.is_some() && remote_list(&f.home).is_empty());
}

fn launch(f: &Fixture) -> (Client, Uuid, u64) {
    let hydrate = fs::read_to_string(&f.shell).unwrap();
    script(
        &f.shell,
        &format!(
            r#"
if [ "$1" = "-l" ];then
    exec /bin/zsh -f -i
fi
{hydrate}"#
        ),
    );
    static REPORTER: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    let image = REPORTER.get_or_init(|| {
        let build = temp();
        let source = build.path().join("reporter.c");
        let exe = build.path().join("reporter");
        fs::write(&source, include_str!("reporter.c")).unwrap();
        assert!(
            Process::new("/usr/bin/cc")
                .arg(source)
                .arg("-o")
                .arg(&exe)
                .status()
                .unwrap()
                .success()
        );
        fs::read(exe).unwrap()
    });
    for name in ["codex", "claude", "vim"] {
        let path = f.bin.join(name);
        fs::write(&path, image).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }
    f.warm();
    let mut client = f.open();
    let project = client.project(&f.project);
    let profile = client
        .snapshot(|s| !s.profiles.is_empty())
        .0
        .profiles
        .into_iter()
        .find(|p| p.agent_kind == "shell")
        .unwrap()
        .id;
    let owner = client.launch(&f.project, project, profile);
    let snap = client
        .snapshot(|s| session(s, owner).is_some_and(|s| s.core_id.is_some()))
        .0;
    let id = session(&snap, owner).unwrap().core_id.unwrap();
    (client, owner, id)
}

#[test]
fn foreground_reports_drive_only_a_temporary_identity_and_its_own_calls() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    let (mut client, owner, id) = launch(&f);
    let io = client.workspace.runtime();
    let send = |line: &[u8]| io.write(id, line).unwrap();
    send(b"codex --model gpt-6.2-sol -c model_reasoning_effort=high\n");
    let active = client
        .snapshot(|s| session(s, owner).is_some_and(|r| r.shell_status == Some(Lifecycle::Running)))
        .0;
    let shell = session(&active, owner).unwrap();
    assert_eq!(shell.agent_kind, "shell");
    assert_eq!(shell.lifecycle, Lifecycle::Ready);
    assert_eq!(shell.shell_agent, Some("codex"));
    assert_eq!(shell.observed_model.as_deref(), Some("gpt-6.2-sol"));
    assert_eq!(shell.observed_effort.as_deref(), Some("high"));
    assert_eq!(active.running_count, 1);
    assert!(!active.prevent_sleep && !shell.unread);
    send(b"p\n");
    let blocked = client
        .snapshot(|s| {
            session(s, owner).is_some_and(|r| {
                r.shell_status == Some(Lifecycle::WaitingInput(WaitingKind::Permission))
            })
        })
        .0;
    assert!(!session(&blocked, owner).unwrap().unread);
    send(b"w\na\n");
    let (snapshot, ..) = client.snapshot(|s| {
        s.subcalls
            .iter()
            .any(|c| c.session == owner && c.ended_at_ms == 0)
    });
    assert_eq!(snapshot.subcalls.len(), 1);
    assert_eq!(
        snapshot.subcalls[0].agent_kind,
        crate::agents::AgentKind::Codex
    );
    send(b"d\n");
    client
        .snapshot(|s| session(s, owner).is_some_and(|r| r.shell_status == Some(Lifecycle::Ready)));
    assert!(
        !client
            .queued
            .iter()
            .any(|e| matches!(e, Seen::Notification(..)))
    );
    client.queued.clear();
    send(b"q\n");
    let returned = client
        .snapshot(|s| session(s, owner).is_some_and(|r| r.shell_agent.is_none()))
        .0;
    let shell = session(&returned, owner).unwrap();
    assert_eq!(shell.lifecycle, Lifecycle::Ready);
    assert!(
        shell.shell_status.is_none()
            && shell.observed_model.is_none()
            && shell.observed_effort.is_none()
    );
    assert_eq!(returned.running_count, 0);
    send(b"claude --model sonnet\n");
    let again = client
        .snapshot(|s| session(s, owner).is_some_and(|r| r.shell_agent == Some("claude")))
        .0;
    assert_eq!(
        session(&again, owner).unwrap().observed_model.as_deref(),
        Some("sonnet")
    );
    assert!(
        !client
            .queued
            .iter()
            .any(|e| matches!(e, Seen::Notification(..)))
    );
    let close = client.workspace.close_session(owner).unwrap();
    client.result(close).unwrap();
}

#[test]
fn shell_observes_a_child_that_execs_after_a_foreground_group_change() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    let (mut client, owner, id) = launch(&f);
    let io = client.workspace.runtime();
    io.write(id, b"codex\n").unwrap();
    client.snapshot(|s| session(s, owner).is_some_and(|r| r.shell_agent == Some("codex")));
    io.write(id, b"p\n").unwrap();
    client.snapshot(|s| {
        session(s, owner).is_some_and(|r| {
            r.shell_status == Some(Lifecycle::WaitingInput(WaitingKind::Permission))
        })
    });
    io.write(id, b"f\n").unwrap();
    let snapshot = client
        .snapshot(|s| {
            s.subcalls
                .iter()
                .any(|c| c.session == owner && c.ended_at_ms == 0)
        })
        .0;
    assert_eq!(snapshot.subcalls.len(), 1);
    assert_eq!(
        snapshot.subcalls[0].agent_kind,
        crate::agents::AgentKind::Codex
    );
    // New evidence can identify the foreground again. Discovery alone
    // must not replay the old permission request.
    assert_ne!(
        session(&snapshot, owner).unwrap().shell_status,
        Some(Lifecycle::WaitingInput(WaitingKind::Permission))
    );
    io.write(id, b"d\n").unwrap();
    client.snapshot(|s| {
        session(s, owner).is_some_and(|r| {
            r.shell_agent == Some("codex") && r.shell_status == Some(Lifecycle::Ready)
        })
    });
    let close = client.workspace.close_session(owner).unwrap();
    client.result(close).unwrap();
}

#[test]
fn an_agent_title_does_not_replace_the_shell_prompt_on_return() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    let (mut client, owner, id) = launch(&f);
    let io = client.workspace.runtime();
    let send = |line: &[u8]| io.write(id, line).unwrap();
    send(b"printf '\\033]2;before\\007'\n");
    client.snapshot(|s| session(s, owner).is_some_and(|r| r.title.as_deref() == Some("before")));

    // Accept a title before or after the status that identifies the
    // foreground job. Returning to zsh works with or without a clear.
    for (start, finish) in [("codex\n", "c\n"), ("codex early\n", "q\n")] {
        send(start.as_bytes());
        client.snapshot(|s| session(s, owner).is_some_and(|r| r.shell_agent == Some("codex")));
        send(b"t\n");
        client.snapshot(|s| {
            session(s, owner).is_some_and(|r| r.shell_status == Some(Lifecycle::Ready))
        });
        client.queued.clear();
        send(finish.as_bytes());
        let returned = client
            .snapshot(|s| session(s, owner).is_some_and(|r| r.shell_agent.is_none()))
            .0;
        assert_eq!(
            session(&returned, owner).unwrap().title.as_deref(),
            Some("before")
        );
    }

    // Bells still carry the most recent title in the summary.
    client.queued.clear();
    send(b"printf '\\007'\n");
    client.wait(|e| matches!(e, Seen::ProgramReport {id: core, ..} if *core==id));
    let request = client.workspace.set_app_active(true).unwrap();
    client.result(request).unwrap();
    let refreshed = client.snapshot(|s| s.app_active).0;
    assert_eq!(
        session(&refreshed, owner).unwrap().title.as_deref(),
        Some("before")
    );
    send(b"printf '\\033]2;after\\007'\n");
    client.snapshot(|s| session(s, owner).is_some_and(|r| r.title.as_deref() == Some("after")));
    let request = client
        .workspace
        .rename_session(owner, "Manual".into())
        .unwrap();
    client.result(request).unwrap();
    client.queued.clear();
    send(b"printf '\\033]2;ignored\\007'\n");
    client.wait(|e| matches!(e, Seen::ProgramReport {id: core, ..} if *core==id));
    let request = client.workspace.set_app_active(false).unwrap();
    client.result(request).unwrap();
    let renamed = client.snapshot(|s| !s.app_active).0;
    assert_eq!(
        session(&renamed, owner).unwrap().title.as_deref(),
        Some("Manual")
    );
    let close = client.workspace.close_session(owner).unwrap();
    client.result(close).unwrap();
}

#[test]
fn a_foreground_group_and_matching_app_are_both_required() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    let (mut client, owner, id) = launch(&f);
    for (line, title) in [
        ("codex held background &", "background"),
        ("codex held pipeline | /bin/cat", "pipeline"),
        ("codex wrong mismatch", "mismatch"),
        ("vim held unknown", "unknown"),
    ] {
        client
            .workspace
            .runtime()
            .write(id, format!("{line}\n").as_bytes())
            .unwrap();
        let snap = client
            .snapshot(|s| session(s, owner).is_some_and(|r| r.title.as_deref() == Some(title)))
            .0;
        assert!(
            session(&snap, owner).unwrap().shell_agent.is_none(),
            "{title}"
        );
        assert_eq!(snap.running_count, 0);
    }
    let close = client.workspace.close_session(owner).unwrap();
    client.result(close).unwrap();
}

#[test]
fn suspension_resume_and_exec_replacement_keep_the_shell_owner() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    let (mut client, owner, id) = launch(&f);
    let io = client.workspace.runtime();
    let send = |line: &[u8]| io.write(id, line).unwrap();
    let observed = |client: &mut Client, agent: Option<&str>| {
        let snap = client
            .snapshot(|s| session(s, owner).is_some_and(|r| r.shell_agent == agent))
            .0;
        let shell = session(&snap, owner).unwrap();
        assert_eq!(shell.core_id, Some(id));
        assert_eq!(shell.agent_kind, "shell");
        assert!(!shell.unread && !snap.prevent_sleep);
    };
    send(b"codex --model gpt-6.2-sol\n");
    observed(&mut client, Some("codex"));
    client.queued.clear();
    send(b"s\n");
    observed(&mut client, None);
    send(b"fg\n");
    observed(&mut client, Some("codex"));
    client.queued.clear();
    send(b"q\n");
    observed(&mut client, None);
    send(b"exec claude --model sonnet\n");
    observed(&mut client, Some("claude"));
    send(b"q\n");
    let exited = client
        .snapshot(|s| session(s, owner).is_some_and(|r| r.lifecycle == Lifecycle::Exited))
        .0;
    assert!(session(&exited, owner).unwrap().shell_agent.is_none());
}

#[test]
fn replayed_agent_title_is_not_a_shell_title_after_live_exit() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    let (mut client, owner, id) = launch(&f);
    client
        .workspace
        .runtime()
        .write(id, b"printf '\\033]2;before\\007'\n")
        .unwrap();
    client.snapshot(|s| session(s, owner).is_some_and(|r| r.title.as_deref() == Some("before")));
    drop(client);

    // A plain shell with no Agent reports still restores its title.
    let mut client = f.open();
    let restored = client
        .snapshot(|s| {
            session(s, owner)
                .is_some_and(|r| r.title.as_deref() == Some("before") && r.core_id.is_some())
        })
        .0;
    let id = session(&restored, owner).unwrap().core_id.unwrap();
    client.workspace.runtime().write(id, b"codex\n").unwrap();
    client.snapshot(|s| session(s, owner).is_some_and(|r| r.shell_agent == Some("codex")));
    client.workspace.runtime().write(id, b"t\n").unwrap();
    client
        .snapshot(|s| session(s, owner).is_some_and(|r| r.shell_status == Some(Lifecycle::Ready)));
    drop(client);

    // Reconnect while the Agent's title is the last one in the replay.
    let mut client = f.open();
    let attached = client
        .snapshot(|s| session(s, owner).is_some_and(|r| r.core_id.is_some()))
        .0;
    let id = session(&attached, owner).unwrap().core_id.unwrap();
    client.wait(|event| matches!(event, Seen::ProgramReport{id: core,replay:true,..} if *core==id));
    client.workspace.runtime().write(id, b"w\n").unwrap();
    client.snapshot(|s| session(s, owner).is_some_and(|r| r.shell_agent == Some("codex")));
    client.queued.clear();
    client.workspace.runtime().write(id, b"c\n").unwrap();
    let snapshot = client
        .snapshot(|s| session(s, owner).is_some_and(|r| r.shell_agent.is_none()))
        .0;
    assert_eq!(session(&snapshot, owner).unwrap().title.as_deref(), None);
    client
        .workspace
        .runtime()
        .write(id, b"printf '\\033]2;fresh\\007'\n")
        .unwrap();
    client.snapshot(|s| session(s, owner).is_some_and(|r| r.title.as_deref() == Some("fresh")));
    let close = client.workspace.close_session(owner).unwrap();
    client.result(close).unwrap();
}

#[test]
fn replay_cannot_relabel_a_shell_until_a_new_matching_report_arrives() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    let (mut client, owner, id) = launch(&f);
    client
        .workspace
        .runtime()
        .write(id, b"codex --model gpt-6.2-sol\n")
        .unwrap();
    client.snapshot(|s| session(s, owner).is_some_and(|r| r.shell_agent == Some("codex")));
    let rename = client
        .workspace
        .rename_session(owner, "Manual".into())
        .unwrap();
    client.result(rename).unwrap();
    drop(client);
    let mut client = f.open();
    let ready = client
        .snapshot(|s| session(s, owner).is_some_and(|r| r.core_id.is_some()))
        .0;
    let row = session(&ready, owner).unwrap();
    assert_eq!(row.shell_agent, None);
    assert_eq!(row.observed_model, None);
    assert_eq!(row.title.as_deref(), Some("Manual"));
    let core = row.core_id.unwrap();
    client.wait(|event|matches!(event, Seen::ProgramReport{id,state:Some((1,_)),replay:true,..} if *id==core));
    // Even a repeated state is a new live report after a replay.
    client.workspace.runtime().write(core, b"w\n").unwrap();
    let current = client
        .snapshot(|s| session(s, owner).is_some_and(|r| r.shell_agent == Some("codex")))
        .0;
    let active = session(&current, owner).unwrap();
    assert_eq!(active.title.as_deref(), Some("Manual"));
    assert!(active.title_is_manual && !active.unread && !current.prevent_sleep);
    let close = client.workspace.close_session(owner).unwrap();
    client.result(close).unwrap();
}

#[test]
fn same_batch_uses_the_foreground_apps_report_before_an_unrelated_clear() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    let (mut client, owner, id) = launch(&f);
    let io = client.workspace.runtime();
    io.write(id, b"codex\n").unwrap();
    client.snapshot(|s| session(s, owner).is_some_and(|r| r.shell_agent == Some("codex")));
    io.write(id, b"d\n").unwrap();
    client
        .snapshot(|s| session(s, owner).is_some_and(|r| r.shell_status == Some(Lifecycle::Ready)));
    client.queued.clear();
    io.write(id, b"m\n").unwrap();
    client.snapshot(|s| {
        session(s, owner).is_some_and(|r| r.shell_status == Some(Lifecycle::Running))
    });
    let close = client.workspace.close_session(owner).unwrap();
    client.result(close).unwrap();
}

#[test]
fn shell_exec_with_the_same_pid_cannot_reuse_an_old_image_report() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    let (mut client, owner, id) = launch(&f);
    let io = client.workspace.runtime();
    io.write(id, b"codex -m gpt-6.2-sol\n").unwrap();
    client.snapshot(|s| session(s, owner).is_some_and(|r| r.shell_agent == Some("codex")));
    client.queued.clear();
    io.write(id, b"e\n").unwrap();
    client.snapshot(|s| {
        session(s, owner)
            .is_some_and(|r| r.title.as_deref() == Some("replaced") && r.shell_agent.is_none())
    });
    io.write(id, b"w\n").unwrap();
    client.snapshot(|s| {
        session(s, owner).is_some_and(|r| {
            r.shell_agent == Some("codex") && r.observed_model.as_deref() == Some("gpt-6.2-astra")
        })
    });
    let close = client.workspace.close_session(owner).unwrap();
    client.result(close).unwrap();
}

#[test]
fn shell_rejected_status_does_not_mute_an_ordinary_notification() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    let (mut client, owner, id) = launch(&f);
    let io = client.workspace.runtime();
    io.write(id, b"printf '\\033]2;armed\\007'\n").unwrap();
    client.snapshot(|s| session(s, owner).is_some_and(|r| r.title.as_deref() == Some("armed")));
    io.write(id,b"printf '\\033]7501;state=working:app=codex\\007\\033]777;notify;terminal;ordinary\\007'\n").unwrap();
    client.wait(
        |e| matches!(e, Seen::Notification(who,note) if *who==owner && note.body=="终端 · 有新通知" && note.title=="会话提醒"),
    );
    let close = client.workspace.close_session(owner).unwrap();
    client.result(close).unwrap();
}

#[test]
fn nested_interactive_shell_can_wait_outside_the_foreground_group() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    let (mut client, owner, id) = launch(&f);
    let io = client.workspace.runtime();
    io.write(id, b"/bin/zsh -f -i\n").unwrap();
    io.write(id, b"codex --model gpt-6.2-sol\n").unwrap();
    client.snapshot(|s| session(s, owner).is_some_and(|r| r.shell_agent == Some("codex")));
    client.queued.clear();
    io.write(id, b"s\n").unwrap();
    client.snapshot(|s| session(s, owner).is_some_and(|r| r.shell_agent.is_none()));
    io.write(id, b"fg\n").unwrap();
    client.snapshot(|s| session(s, owner).is_some_and(|r| r.shell_agent == Some("codex")));
    client.queued.clear();
    io.write(id, b"q\n").unwrap();
    client.snapshot(|s| session(s, owner).is_some_and(|r| r.shell_agent.is_none()));
    let close = client.workspace.close_session(owner).unwrap();
    client.result(close).unwrap();
}

#[test]
fn plain_shell_submission_discovers_an_exec_without_an_osc_report() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    let (mut client, owner, id) = launch(&f);
    client
        .workspace
        .runtime()
        .write(id, b"codex exec direct > one.out\n")
        .unwrap();
    let observed = client
        .snapshot(|s| {
            s.subcalls
                .iter()
                .any(|c| c.session == owner && c.ended_at_ms == 0)
        })
        .0;
    let row = session(&observed, owner).unwrap();
    assert!(row.shell_agent.is_none());
    assert_eq!(row.agent_kind, "shell");
    assert_eq!(observed.subcalls.len(), 1);
    let close = client.workspace.close_session(owner).unwrap();
    client.result(close).unwrap();
}

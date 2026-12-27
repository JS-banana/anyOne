use super::*;

fn select(client: &mut Client, uuid: Uuid) -> u64 {
    let focus = client.workspace.focus(uuid).unwrap();
    assert_eq!(client.result(focus).unwrap(), Outcome::Done);
    client
        .snapshot(|s| {
            s.focused == Some(uuid) && session(s, uuid).is_some_and(|s| s.core_id.is_some())
        })
        .0
        .sessions
        .iter()
        .find(|s| s.uuid == uuid)
        .unwrap()
        .core_id
        .unwrap()
}

fn app_active(client: &mut Client, active: bool) {
    let command = client.workspace.set_app_active(active).unwrap();
    assert_eq!(client.result(command).unwrap(), Outcome::Done);
}

fn receipt(s: &SessionSnapshot) -> Reading {
    Reading {
        uuid: s.uuid,
        core_id: s.core_id,
        run_us: s.run_us,
        version: s.read_version,
    }
}

fn present(client: &mut Client, target: Reading) -> Result<Outcome, Error> {
    let request = client
        .workspace
        .set_reader_at(Some(target), Instant::now())
        .unwrap();
    client.result(request)
}

fn show_test_frame(state: &mut State, uuid: Uuid, at: Instant) {
    // These event-clock tests drive the state thread directly.
    state.system.set_visible(true, at);
    state.set_reading_window(true, at);
    let index = state.index(uuid).unwrap();
    let s = &mut state.sessions[index];
    s.core_id = Some(1);
    s.visible = true;
    let target = Reading {
        uuid,
        core_id: s.core_id,
        run_us: s.run_us(),
        version: s.read_version,
    };
    state.set_reader(Some(target), at).unwrap();
}

fn status_after(
    client: &mut Client,
    uuid: Uuid,
    after: i64,
    expected: Lifecycle,
) -> (WorkspaceSnapshot, SessionSnapshot) {
    let (snapshot, ..) = client.snapshot(|s| {
        session(s, uuid).is_some_and(|s| s.lifecycle == expected && s.last_active_at > after)
    });
    let session = session(&snapshot, uuid).unwrap().clone();
    (snapshot, session)
}

fn notice(client: &mut Client, uuid: Uuid, body: &str) -> Notification {
    let Seen::Notification(id, note) = client.wait(|event| matches!(event, Seen::Notification(..)))
    else {
        unreachable!();
    };
    assert_eq!(id, uuid);
    assert_eq!(note.body, body);
    note
}

fn assert_no_notices(client: &mut Client) {
    client.queued.extend(client.events.try_iter());
    assert!(
        !client
            .queued
            .iter()
            .any(|e| matches!(e, Seen::Notification(..)))
    );
}

#[test]
fn running_round_and_exit_refresh_git_without_idle_polls() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    assert!(
        Process::new("/usr/bin/git")
            .current_dir(&f.project)
            .env_clear()
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .args([
                "--no-optional-locks",
                "init",
                "-q",
                "--template=",
                "-b",
                "topic"
            ])
            .status()
            .unwrap()
            .success()
    );
    script(
        &f.bin.join("git"),
        r#"
        for flag in "$@"; do
            if [ "$flag" = --porcelain=v2 ]; then printf 'probe\n' >> "$HOME/git-probes"; fi
        done
        exec /usr/bin/git "$@"
    "#,
    );
    script(
        &f.bin.join("codex"),
        r#"
        report() { printf '\033]7501;state=%s:app=codex\007' "$1"; }
        report idle
        while IFS= read -r command; do
            case "$command" in
                working|idle) report "$command" ;;
                exit) exit 0 ;;
            esac
        done
    "#,
    );
    f.warm();
    let mut client = f.open();
    let project = client.project(&f.project);
    let uuid = client.launch(&f.project, project, 2);
    let id = select(&mut client, uuid);
    let probes = f.home.join("git-probes");
    let ready = client
        .snapshot(|s| session(s, uuid).is_some_and(|s| s.lifecycle == Lifecycle::Ready))
        .0;
    assert!(!probes.exists());
    let send = |client: &Client, input: &[u8]| client.workspace.runtime().write(id, input).unwrap();
    send(&client, b"working\n");
    let (_, running) = status_after(
        &mut client,
        uuid,
        session(&ready, uuid).unwrap().last_active_at,
        Lifecycle::Running,
    );
    assert!(!probes.exists());
    fs::write(f.project.join("from-round"), b"").unwrap();
    send(&client, b"idle\n");
    client.snapshot(|s| {
        session(s, uuid).is_some_and(|s| {
            s.last_active_at > running.last_active_at && s.lifecycle == Lifecycle::Ready
        }) && matches!(
            s.projects[0].git,
            ProjectGitSnapshot::Ready {
                changed_files: 1,
                ..
            }
        )
    });
    assert_eq!(fs::read_to_string(&probes).unwrap().lines().count(), 1);

    fs::write(f.project.join("from-exit"), b"").unwrap();
    send(&client, b"exit\n");
    client.snapshot(|s| {
        session(s, uuid).is_some_and(|s| s.lifecycle == Lifecycle::Exited)
            && matches!(
                s.projects[0].git,
                ProjectGitSnapshot::Ready {
                    changed_files: 2,
                    ..
                }
            )
    });
    assert_eq!(fs::read_to_string(probes).unwrap().lines().count(), 2);
}

#[test]
fn codex_reports_drive_lifecycle_unread_notifications_and_sleep() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    script(
        &f.bin.join("codex"),
        r#"
        report() { printf '\033]7501;state=%s:app=codex%s\007' "$1" "$2"; }
        report idle
        report working
        report idle
        printf '\033]2;  Terminal   prompt  \007'
        while IFS= read -r command; do
            case "$command" in
                working|idle) report "$command" ;;
                round)
                    report working
                    report done
                    report done
                    printf '\033]9;raw notification\007\033]777;notify;raw;duplicate\007'
                    ;;
                permission|question|auth) report blocked ":kind=$command" ;;
                clear)
                    report clear
                    printf '\033]2;Clear marker\007'
                    ;;
                error) report error ':msg=b3VjaA==' ;;
                exit) exit 0 ;;
            esac
        done
    "#,
    );
    f.warm();
    let mut client = f.open();
    let project = client.project(&f.project);
    let uuid = client.launch(&f.project, project, 2);
    let (startup, ..) = client.snapshot(|s| {
        session(s, uuid).is_some_and(|s| {
            s.lifecycle == Lifecycle::Ready && s.title.as_deref() == Some("Terminal prompt")
        })
    });
    let ready = session(&startup, uuid).unwrap();
    assert!(!ready.unread && !startup.prevent_sleep);
    assert_no_notices(&mut client);
    let id = ready.core_id.unwrap();
    let stored_unread = || {
        db(&f.home)
            .query_row(
                "SELECT unread FROM sessions WHERE id = ?",
                [model::uuid_text(&uuid)],
                |r| r.get::<_, bool>(0),
            )
            .unwrap()
    };
    let send = |client: &Client, bytes: &[u8]| client.workspace.runtime().write(id, bytes).unwrap();
    client
        .workspace
        .runtime()
        .text(id, "working".into())
        .unwrap();
    send(&client, b"\n");
    let (snapshot, running) =
        status_after(&mut client, uuid, ready.last_active_at, Lifecycle::Running);
    assert!(snapshot.prevent_sleep && snapshot.running_count == 1);
    send(&client, b"idle\n");
    let (snapshot, ready) =
        status_after(&mut client, uuid, running.last_active_at, Lifecycle::Ready);
    assert!(ready.unread && !snapshot.prevent_sleep && snapshot.running_count == 0);
    assert!(stored_unread());
    assert_eq!(
        notice(&mut client, uuid, "codex · 已完成").title,
        "会话提醒"
    );
    send(&client, b"round\n");
    let (_, ready) = status_after(&mut client, uuid, ready.last_active_at, Lifecycle::Ready);
    assert!(ready.unread);
    notice(&mut client, uuid, "codex · 已完成");
    assert_no_notices(&mut client);

    let mut last = ready.last_active_at;
    for (command, kind, body) in [
        (
            b"permission\n".as_slice(),
            WaitingKind::Permission,
            "等你确认权限",
        ),
        (
            b"question\n".as_slice(),
            WaitingKind::Question,
            "等你回答提问",
        ),
        (b"auth\n".as_slice(), WaitingKind::Auth, "等你登录"),
    ] {
        send(&client, command);
        let (snapshot, s) = status_after(&mut client, uuid, last, Lifecycle::WaitingInput(kind));
        assert!(s.unread && !snapshot.prevent_sleep);
        notice(&mut client, uuid, &format!("codex · {body}"));
        last = s.last_active_at;
    }
    send(&client, b"clear\n");
    let (snapshot, ..) = client
        .snapshot(|s| session(s, uuid).is_some_and(|s| s.title.as_deref() == Some("Clear marker")));
    let cleared = session(&snapshot, uuid).unwrap();
    assert_eq!(
        cleared.lifecycle,
        Lifecycle::WaitingInput(WaitingKind::Auth)
    );
    assert_eq!(cleared.last_active_at, last);
    assert_no_notices(&mut client);
    send(&client, b"error\n");
    let (_, s) = status_after(&mut client, uuid, last, Lifecycle::Error);
    assert_eq!(s.last_error.as_deref(), Some("ouch"));
    send(&client, b"working\n");
    let (_, s) = status_after(&mut client, uuid, s.last_active_at, Lifecycle::Running);
    assert!(s.last_error.is_none());

    select(&mut client, uuid);
    assert!(
        stored_unread(),
        "selection alone does not render the terminal"
    );
    app_active(&mut client, true);
    assert!(stored_unread(), "Settings can be the key window");
    let show = client.workspace.set_visible(uuid, true).unwrap();
    client.result(show).unwrap();
    let (snapshot, ..) = client.snapshot(|snap| {
        snap.app_active
            && snap.focused == Some(uuid)
            && session(snap, uuid).is_some_and(|s| s.visible && s.read_version != 0)
    });
    let old = receipt(session(&snapshot, uuid).unwrap());
    assert!(
        present(&mut client, old).is_err(),
        "an occluded window has no reader"
    );
    let show = client.workspace.set_window_visible(true).unwrap();
    client.result(show).unwrap();
    assert_eq!(present(&mut client, old).unwrap(), Outcome::Done);
    assert!(!stored_unread());
    send(&client, b"idle\n");
    let (_, s) = status_after(&mut client, uuid, s.last_active_at, Lifecycle::Ready);
    assert!(s.unread);
    assert!(present(&mut client, old).is_err());
    assert!(
        present(
            &mut client,
            Reading {
                run_us: 0,
                ..receipt(&s)
            }
        )
        .is_err()
    );
    assert!(
        present(
            &mut client,
            Reading {
                core_id: None,
                ..receipt(&s)
            }
        )
        .is_err()
    );
    assert!(stored_unread());
    assert_eq!(present(&mut client, receipt(&s)).unwrap(), Outcome::Done);
    assert!(!stored_unread());
    assert_no_notices(&mut client);
    app_active(&mut client, false);
    send(&client, b"round\n");
    let (_, s) = status_after(&mut client, uuid, s.last_active_at, Lifecycle::Ready);
    assert!(s.unread);
    notice(&mut client, uuid, "codex · 已完成");
    let last_active_at = s.last_active_at;
    app_active(&mut client, true);
    assert!(stored_unread());
    assert_eq!(present(&mut client, receipt(&s)).unwrap(), Outcome::Done);
    let (snapshot, ..) = client.snapshot(|s| {
        s.app_active
            && s.focused == Some(uuid)
            && session(s, uuid).is_some_and(|s| !s.unread && s.last_active_at == last_active_at)
    });
    assert!(!session(&snapshot, uuid).unwrap().unread);
    assert!(!stored_unread());
    assert_no_notices(&mut client);
    send(&client, b"exit\n");
    let (_, s) = status_after(&mut client, uuid, s.last_active_at, Lifecycle::Exited);
    assert_eq!(s.last_exit_code, Some(0));
    assert!(s.last_error.is_none());
}

#[test]
fn agy_first_auth_report_is_exempt_until_the_first_idle() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    script(
        &f.bin.join("agy"),
        r#"
        auth() { printf '\033]7501;state=blocked:app=agy:kind=auth\007'; }
        auth
        IFS= read -r next
        printf '\033]7501;state=idle:app=agy\007'
        IFS= read -r next
        auth
        exec /bin/sleep 60
    "#,
    );
    f.warm();
    // Let the normal PTY produce each report. Drive the state synchronously
    // so a delayed test reader can't turn "before idle" into the timeout case.
    let (send, reports) = mpsc::channel();
    let runtime = daemon.runtime(Box::new(move |id, event| {
        if let IoEvent::Summary(summary) = event
            && !summary.status_changes.is_empty()
        {
            let _ = send.send((id, summary.clone()));
        }
    }));
    let (mut store, _) = store::Store::open_at(&f.home).unwrap();
    let saved = store.load().unwrap();
    let (notify, notices) = mpsc::channel();
    let mut state = State::new(
        store,
        saved,
        Arc::new(runtime),
        Arc::default(),
        f.home.clone(),
        Arc::new(move |event| {
            if let Event::Notification {
                uuid, run_us, note, ..
            } = event
            {
                notify.send((uuid, run_us, note.body.clone())).unwrap();
            }
        }),
    );
    let project = state
        .insert_project(git::discover_project(&f.project, &f.vars(None)).unwrap())
        .unwrap();
    let uuid = crate::test_support::uuid();
    state.command(
        1,
        Action::CreateSession(
            Some(uuid),
            project,
            f.project.clone(),
            crate::state::commands::SessionProfile::Id(3),
        ),
    );
    let before_launch = Instant::now();
    finish_test_launch(&mut state);
    let launch_window = before_launch..=Instant::now();
    let index = state.index(uuid).unwrap();
    let id = state.sessions[index].core_id.unwrap();
    let started = state.sessions[index].agy_auth_grace.unwrap() - Duration::from_secs(1);
    assert!(launch_window.contains(&started));
    let apply = |state: &mut State, elapsed| {
        let (core, mut summary) = reports.recv_timeout(WAIT).unwrap();
        assert_eq!(core, id);
        assert!(!summary.replay_baseline);
        assert_eq!(summary.status_changes.len(), 1);
        summary.status_changes[0].at = started + Duration::from_millis(elapsed);
        state.apply_statuses(index, &summary).unwrap();
    };

    apply(&mut state, 100);
    let (first, _) = state.sessions[index].pending_auth.as_ref().unwrap();
    assert!(!first.has_user_input);
    assert_eq!(row(&f.home, uuid).state, "Starting");
    state.runtime.write(id, b"\n").unwrap();
    apply(&mut state, 300);
    assert_eq!(row(&f.home, uuid).state, "Ready");
    assert!(state.sessions[index].row.unread);
    assert!(state.sessions[index].pending_auth.is_none());
    assert!(notices.try_recv().is_err());

    // Still within the original second, but the first idle ended the grace.
    state.runtime.write(id, b"\n").unwrap();
    apply(&mut state, 500);
    assert_eq!(row(&f.home, uuid).state, "WaitingAuth");
    assert_eq!(
        notices.try_recv().unwrap(),
        (
            uuid,
            state.sessions[index].run_us(),
            "agy · 等你登录".into()
        )
    );
    assert!(notices.try_recv().is_err());
}

#[test]
fn agy_single_auth_report_becomes_waiting_when_grace_expires() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    script(
        &f.bin.join("agy"),
        r#"
        printf '\033]7501;state=blocked:app=agy:kind=auth\007'
        exec /bin/sleep 60
    "#,
    );
    f.warm();
    let mut client = f.open();
    let project = client.project(&f.project);
    let start = Instant::now();
    let uuid = client.launch(&f.project, project, 3);
    let (_, auth) = status_after(
        &mut client,
        uuid,
        0,
        Lifecycle::WaitingInput(WaitingKind::Auth),
    );
    assert!(start.elapsed() >= Duration::from_secs(1));
    assert!(!auth.unread);
    assert_no_notices(&mut client);
}

#[test]
fn terminal_notifications_fall_back_only_until_a_root_program_report() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    script(
        &f.bin.join("codex"),
        r#"
        printf '\033]777;notify;Terminal;before input\007\033]2;boot\007'
        while IFS= read -r cmd; do
            case "$cmd" in
                nine) printf '\033]9;fallback nine\007\033]2;nine\007' ;;
                seven) printf '\033]777;notify;Terminal;fallback 777\007\033]2;seven\007' ;;
                root) printf '\033]7501;state=clear:app=codex\007\033]777;notify;Terminal;after report\007\033]2;root\007' ;;
            esac
        done
    "#,
    );
    f.warm();
    let mut client = f.open();
    let project = client.project(&f.project);
    let uuid = client.launch(&f.project, project, 2);
    let (s, ..) =
        client.snapshot(|s| session(s, uuid).is_some_and(|s| s.title.as_deref() == Some("boot")));
    let id = session(&s, uuid).unwrap().core_id.unwrap();
    assert_no_notices(&mut client);
    let send = |client: &mut Client, command: &str| {
        client
            .workspace
            .runtime()
            .write(id, format!("{command}\n").as_bytes())
            .unwrap();
        client.snapshot(|s| session(s, uuid).is_some_and(|s| s.title.as_deref() == Some(command)));
    };
    send(&mut client, "nine");
    assert_eq!(
        notice(&mut client, uuid, "codex · 有新通知").title,
        "会话提醒"
    );
    send(&mut client, "seven");
    assert_eq!(
        notice(&mut client, uuid, "codex · 有新通知").title,
        "会话提醒"
    );
    send(&mut client, "root");
    assert_no_notices(&mut client);
    let seen = db(&f.home)
        .query_row(
            "SELECT seen_program_status FROM sessions WHERE id = ?",
            [model::uuid_text(&uuid)],
            |r| r.get::<_, bool>(0),
        )
        .unwrap();
    assert!(seen);
}

#[test]
fn delayed_focus_commands_use_the_event_clock_between_frames() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    let uuid = super::reconciliation::insert_missing(&f.home, &f.project, "Starting");
    let other = super::reconciliation::insert_missing(&f.home, &f.project, "Starting");
    let (mut store, _) = store::Store::open_at(&f.home).unwrap();
    let model = store.load().unwrap();
    let notifications = Arc::new(Mutex::new(Vec::new()));
    let observed = Arc::clone(&notifications);
    let mut state = State::new(
        store,
        model,
        Arc::new(daemon.runtime(Box::new(|_, _| {}))),
        Arc::default(),
        f.home.clone(),
        Arc::new(move |event| {
            if let Event::Notification {
                uuid,
                run_us,
                note,
                subcall: None,
            } = event
            {
                observed
                    .lock()
                    .unwrap()
                    .push((uuid, run_us, note.body.clone()));
            }
        }),
    );
    let start = Instant::now() - Duration::from_secs(1);
    let at = |ms| start + Duration::from_millis(ms);
    // These interface events all predate consumption of the commands and
    // the combined summary. B became focused between the two report pairs.
    state.command(1, Action::SetAppActive(true, at(0)));
    state.command(2, Action::Focus(uuid, at(1)));
    show_test_frame(&mut state, uuid, at(2));
    state.command(3, Action::Focus(other, at(20)));
    let report = |state, kind, ms| io::StatusChange {
        status: ProgramStatus {
            state,
            kind,
            app: "claude".into(),
            message: String::new(),
            progress: -1,
        },
        at: at(ms),
        has_user_input: true,
    };
    state
        .apply_statuses(
            state.index(uuid).unwrap(),
            &Summary {
                status_changes: vec![
                    report(1, 0, 5),
                    report(2, 0, 10),
                    report(1, 0, 25),
                    report(3, 1, 30),
                ],
                ..Summary::default()
            },
        )
        .unwrap();
    let index = state.index(uuid).unwrap();
    assert!(state.sessions[index].row.unread);
    let first = state.sessions[index].run_us();
    // The same conversation can be dispatched again before the UI handles either event.
    state.sessions[index].row.dispatched_at = Some(first + 1);
    state
        .apply_statuses(
            index,
            &Summary {
                status_changes: vec![report(1, 0, 35), report(3, 1, 40)],
                ..Summary::default()
            },
        )
        .unwrap();
    assert_eq!(
        &*notifications.lock().unwrap(),
        &[
            (uuid, first, "claude · 等你确认权限".into()),
            (uuid, first + 1, "claude · 等你确认权限".into()),
        ]
    );
}

#[test]
fn close_with_nonzero_trap_exit_preserves_code_without_error() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    script(
        &f.bin.join("claude"),
        r#"
        trap 'exit 1' HUP
        printf '\033]7501;state=working:app=claude\007'
        while :; do /bin/sleep .1; done
    "#,
    );
    f.warm();
    let mut client = f.open();
    let project = client.project(&f.project);
    let uuid = client.launch(&f.project, project, 1);
    status_after(&mut client, uuid, 0, Lifecycle::Running);
    let close = client.workspace.close_session(uuid).unwrap();
    assert_eq!(client.result(close).unwrap(), Outcome::Done);
    client.snapshot(|s| {
        session(s, uuid).is_none()
            && s.running_count == 0
            && s.focused.is_none()
            && row(&f.home, uuid).archived.is_some()
    });
    let code = db(&f.home)
        .query_row(
            "SELECT last_exit_code FROM sessions WHERE id = ?",
            [model::uuid_text(&uuid)],
            |r| r.get::<_, i32>(0),
        )
        .unwrap();
    assert_eq!(code, 1);
    let archived = row(&f.home, uuid);
    assert_eq!(archived.state, "Exited");
    assert!(archived.error.is_none());
}

#[test]
fn project_removal_distinguishes_live_osc_error_from_process_exit() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    script(
        &f.bin.join("claude"),
        r#"
        printf '\033]7501;state=error:app=claude\007'
        IFS= read -r done
        exit 7
    "#,
    );
    f.warm();
    let mut client = f.open();
    let project = client.project(&f.project);
    let uuid = client.launch(&f.project, project, 1);
    let (_, error) = status_after(&mut client, uuid, 0, Lifecycle::Error);
    let remove = client.workspace.remove_project(project).unwrap();
    assert!(matches!(client.result(remove), Err(Error::ProjectInUse)));
    client
        .workspace
        .runtime()
        .write(error.core_id.unwrap(), b"\n")
        .unwrap();
    client.snapshot(|s| session(s, uuid).is_some_and(|s| s.last_exit_code == Some(7)));
    let remove = client.workspace.remove_project(project).unwrap();
    assert_eq!(client.result(remove).unwrap(), Outcome::Done);
}

#[test]
fn keys_text_and_paste_each_mark_user_input() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    script(
        &f.bin.join("codex"),
        r#"
        /bin/stty -echo -icanon min 1 time 0
        printf '\033]7501;state=idle:app=codex\007'
        /bin/dd bs=1 count=1 >/dev/null 2>&1
        printf '\033]7501;state=working:app=codex\007\033]7501;state=done:app=codex\007'
        exec /bin/sleep 60
    "#,
    );
    f.warm();
    let mut client = f.open();
    let project = client.project(&f.project);
    for kind in ["key", "text", "paste"] {
        let uuid = client.launch(&f.project, project, 2);
        let (_, ready) = status_after(&mut client, uuid, 0, Lifecycle::Ready);
        let id = ready.core_id.unwrap();
        let runtime = client.workspace.runtime();
        match kind {
            "key" => runtime.key(
                id,
                KeyEvent {
                    action: 1,
                    key_code: 0,
                    modifiers: 0,
                    text: "a".into(),
                    unmodified: "a".into(),
                    composing: false,
                },
            ),
            "text" => runtime.text(id, "a".into()),
            _ => runtime.paste(id, "a".into(), false),
        }
        .unwrap();
        let (_, finished) = status_after(&mut client, uuid, ready.last_active_at, Lifecycle::Ready);
        assert!(finished.unread, "{kind}");
        notice(&mut client, uuid, "codex · 已完成");
    }
}

#[test]
fn hot_attach_reports_only_actual_ring_loss_and_keeps_the_original_pty() {
    for lost in [0, 1] {
        let daemon = Embedded::new();
        let f = Fixture::new(daemon.home.path());
        let tail = b"\x1b]777;notify;history;ignored\x07attached";
        fs::write(f.home.join("tail"), tail).unwrap();
        let total = anyoned::ring::CAPACITY + lost;
        script(
            &f.bin.join("codex"),
            &format!(
                r#"
                /bin/stty raw -echo
                while [ ! -e "$HOME/go" ]; do /bin/sleep .01; done
                /bin/dd if=/dev/zero bs={} count=1 2>/dev/null
                /bin/cat "$HOME/tail"
                exec /bin/cat > "$HOME/input"
            "#,
                total - tail.len()
            ),
        );
        f.warm();
        let mut client = f.open();
        let project = client.project(&f.project);
        let uuid = client.launch(&f.project, project, 2);
        let (fresh, ..) =
            client.snapshot(|s| session(s, uuid).is_some_and(|s| s.core_id.is_some()));
        assert_eq!(session(&fresh, uuid).unwrap().replay_truncated, None);
        let pid = row(&f.home, uuid).pid.unwrap();
        drop(client);
        fs::write(f.home.join("go"), []).unwrap();
        eventually(|| remote_list(&f.home)[0].tail == total as u64);
        assert_eq!(remote_list(&f.home)[0].head, lost as u64);

        let mut client = f.open();
        let (reopened, ..) =
            client.snapshot(|s| session(s, uuid).is_some_and(|s| s.replay_truncated.is_some()));
        let attached = session(&reopened, uuid).unwrap();
        assert_eq!(attached.pid, Some(pid));
        assert_eq!(attached.replay_truncated, Some(lost != 0));
        assert!(!attached.unread);
        let id = select(&mut client, uuid);
        client.workspace.runtime().write(id, b"after").unwrap();
        eventually(|| fs::read(f.home.join("input")).is_ok_and(|v| v == b"after"));
        assert_no_notices(&mut client);
    }
}

#[test]
fn reopening_observes_unselected_completion_and_releases_prevent_sleep() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    script(
        &f.bin.join("codex"),
        r#"
        printf '\033]7501;state=working:app=codex\007'
        while [ ! -e "$HOME/history" ]; do /bin/sleep .01; done
        printf '\033]7501;state=done:app=codex\007\033]777;notify;history;ignored\007'
        while [ ! -e "$HOME/live" ]; do /bin/sleep .01; done
        printf '\033]7501;state=working:app=codex\007'
        while [ ! -e "$HOME/done" ]; do /bin/sleep .01; done
        printf '\033]7501;state=done:app=codex\007'
        exec /bin/sleep 60
    "#,
    );
    f.warm();
    let mut client = f.open();
    let project = client.project(&f.project);
    let uuid = client.launch(&f.project, project, 2);
    status_after(&mut client, uuid, 0, Lifecycle::Running);
    drop(client);
    let tail = remote_list(&f.home)[0].tail;
    fs::write(f.home.join("history"), b"").unwrap();
    eventually(|| remote_list(&f.home)[0].tail > tail);
    let mut client = f.open();
    let (snapshot, ready) = status_after(&mut client, uuid, 0, Lifecycle::Ready);
    let id = session(&snapshot, uuid).unwrap().core_id.unwrap();
    client.wait(|event| {
        matches!(event, Seen::ProgramReport {
        id: core, state: Some((2, _)), replay: true, had_input: true
    } if *core == id)
    });
    assert!(!ready.unread);
    assert_no_notices(&mut client);
    fs::write(f.home.join("live"), b"").unwrap();
    let (active, running) =
        status_after(&mut client, uuid, ready.last_active_at, Lifecycle::Running);
    assert!(active.prevent_sleep);
    assert!(active.focused.is_none() && !running.visible);
    fs::write(f.home.join("done"), b"").unwrap();
    notice(&mut client, uuid, "codex · 已完成");
    let (finished, live) =
        status_after(&mut client, uuid, running.last_active_at, Lifecycle::Ready);
    assert!(live.unread);
    assert!(!finished.prevent_sleep && finished.running_count == 0);
    assert_no_notices(&mut client);
}

#[test]
fn shell_is_ready_and_process_exit_errors_retain_the_cause() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    let hydrate = fs::read_to_string(&f.shell).unwrap();
    script(
        &f.shell,
        &format!(
            r#"
        if [ "$1" = "-l" ]; then
            printf '\033]7501;state=working:app=codex\007\033]2;  Build   terminal  \007'
            IFS= read -r cmd
            if [ "$cmd" = "signal" ]; then kill -TERM "$$"; fi
            exit 7
        fi
        {hydrate}
    "#
        ),
    );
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
    for (input, code, signal, reason) in [
        (b"exit\n".as_slice(), Some(7), None, "退出码 7".to_owned()),
        (
            b"signal\n".as_slice(),
            None,
            Some(libc::SIGTERM),
            format!("信号 {}", libc::SIGTERM),
        ),
    ] {
        let uuid = client.launch(&f.project, project, profile);
        let (snapshot, ..) = client.snapshot(|s| {
            session(s, uuid).is_some_and(|s| s.title.as_deref() == Some("Build terminal"))
        });
        let shell = session(&snapshot, uuid).unwrap();
        assert_eq!(shell.lifecycle, Lifecycle::Ready);
        assert!(!shell.unread && !snapshot.prevent_sleep && snapshot.running_count == 0);
        client
            .workspace
            .runtime()
            .write(shell.core_id.unwrap(), input)
            .unwrap();
        let (_, error) = status_after(&mut client, uuid, shell.last_active_at, Lifecycle::Error);
        assert_eq!(
            (error.last_exit_code, error.last_exit_signal),
            (code, signal)
        );
        assert_eq!(error.last_error.as_deref(), Some(reason.as_str()));
        assert!(
            error.unread,
            "a new exit error needs attention until viewed"
        );
    }
}

#[test]
fn opening_an_old_failed_exit_uses_error_even_without_a_daemon_ring() {
    let home = temp();
    let f = Fixture::new(home.path());
    let uuid = super::reconciliation::insert_missing(&f.home, &f.project, "Exited");
    {
        let (mut store, _) = store::Store::open_at(&f.home).unwrap();
        store
            .record_exit(
                model::uuid_text(&uuid),
                store::SessionStatus {
                    state: "Exited",
                    unread: false,
                    last_active_at: 1,
                },
                Some(7),
                None,
                None,
            )
            .unwrap();
    }
    let mut client = f.open();
    let (snapshot, ..) = client.snapshot(|s| session(s, uuid).is_some());
    let s = session(&snapshot, uuid).unwrap();
    assert_eq!(s.lifecycle, Lifecycle::Error);
    assert_eq!(s.last_exit_code, Some(7));
    assert_eq!(s.last_active_at, 1);
}

#[test]
fn activity_watermark_preserves_delayed_auth_and_checks_each_terminal_notification() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    let uuid = super::reconciliation::insert_missing(&f.home, &f.project, "Starting");
    let (mut store, _) = store::Store::open_at(&f.home).unwrap();
    let saved = store.load().unwrap();
    let notices = Arc::new(Mutex::new(Vec::new()));
    let captured = notices.clone();
    let mut state = State::new(
        store,
        saved,
        Arc::new(daemon.runtime(Box::new(|_, _| {}))),
        Arc::default(),
        f.home.clone(),
        Arc::new(move |event| {
            if let Event::Notification {
                run_us,
                note,
                subcall: None,
                ..
            } = event
            {
                captured.lock().unwrap().push((run_us, note.body.clone()));
            }
        }),
    );
    let base = Instant::now() - Duration::from_secs(1);
    let at = |ms| base + Duration::from_millis(ms);
    state.command(1, Action::Focus(uuid, at(0)));
    state.command(2, Action::SetAppActive(true, at(1)));
    show_test_frame(&mut state, uuid, at(2));
    state.command(3, Action::SetAppActive(false, at(10)));
    state.command(4, Action::SetAppActive(true, at(20)));
    show_test_frame(&mut state, uuid, at(20));
    // Rejecting a stale frame doesn't revoke the last real reader. A
    // subsequent loss of focus still needs to send an explicit revocation.
    let stale = state.reader.unwrap();
    state.sessions[0].read_version += 1;
    assert!(state.set_reader(Some(stale), at(24)).is_err());
    assert_eq!(state.reader, Some(stale));
    // During List the sampling preference at t=32 jumps ahead of the
    // earlier loss of key focus at t=30 and the t=31 terminal notification.
    state.command(5, Action::SetWindowVisible(false, at(32)));
    assert!(!state.system.window_visible);
    assert!(state.reader.is_some());
    state.command(6, Action::SetReader(None, at(30)));
    state.set_reading_window(false, at(32));
    state.sessions[0].pending_auth = Some((
        io::StatusChange {
            status: ProgramStatus {
                state: 3,
                kind: 3,
                app: "agy".into(),
                message: String::new(),
                progress: -1,
            },
            at: at(14),
            has_user_input: false,
        },
        false,
    ));
    state.trim_foreground(at(35));
    assert_eq!(
        state
            .foreground
            .iter()
            .map(|&(at, _)| at)
            .collect::<Vec<_>>(),
        [at(10), at(20), at(30)]
    );
    let terminal_note = |ms, has_user_input, body: &str| io::TerminalNotification {
        at: at(ms),
        has_user_input,
        note: Notification {
            title: "TUI".into(),
            body: body.into(),
        },
    };
    state
        .apply_terminal_notification(
            0,
            &Summary {
                notifications: vec![
                    terminal_note(11, false, "before input"),
                    terminal_note(12, true, "background"),
                    terminal_note(23, true, "foreground"),
                    terminal_note(31, true, "background again"),
                ],
                ..Summary::default()
            },
        )
        .unwrap();
    let expected = (state.sessions[0].run_us(), "claude · 有新通知".into());
    assert_eq!(&*notices.lock().unwrap(), &[expected.clone(), expected]);
    state.sessions[0].pending_auth = None;
    state.trim_foreground(at(35));
    assert_eq!(state.foreground, [(at(30), None)]);
}

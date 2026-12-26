use super::*;

pub(super) fn insert_missing(home: &Path, cwd: &Path, state: &str) -> Uuid {
    let (mut store, _) = store::Store::open_at(home).unwrap();
    let uuid = crate::test_support::uuid();
    let project = store
        .insert_project(&store::ProjectFields {
            key: format!("missing-{}", model::uuid_text(&uuid)),
            name: "Missing".into(),
            // Registration stores the canonical project root. The separate
            // launch path below keeps the spelling selected by the user.
            root_path: cwd.canonicalize().unwrap().to_str().unwrap().into(),
            git_common_dir: None,
            sort_order: 99,
            created_at: 1,
        })
        .unwrap();
    crate::state::commands::insert_session(
        &mut store,
        uuid,
        project,
        cwd,
        store::SessionLaunch::Profile(1),
        Lifecycle::Starting,
        None,
    )
    .unwrap();
    store
        .update_session_status(
            model::uuid_text(&uuid),
            store::SessionStatus {
                state,
                unread: false,
                last_active_at: 1,
            },
        )
        .unwrap();
    uuid
}

#[test]
fn background_attaches_wait_for_the_previous_replay_end() {
    let home = temp();
    let f = Fixture::new(home.path());
    let a = insert_missing(&f.home, &f.project, "Starting");
    let b = insert_missing(&f.home, &f.project, "Starting");
    let listener = bind(&f.home);
    let (advance, first_replayed) = mpsc::channel();
    let wire = thread::spawn(move || {
        let mut connection = accepted(listener, protocol::VERSION, 2);
        let pid = std::process::id() as i32;
        let remote = |uuid| Remote {
            uuid,
            pid,
            size: SIZE,
            head: 0,
            tail: 1,
            exit: None,
            group_alive: true,
        };
        list(&mut connection, vec![remote(a), remote(b)]);
        let mut attached = Vec::new();
        for _ in 0..2 {
            let (uuid, request_id) = loop {
                match request(&mut connection).unwrap() {
                    Request::Attach {
                        uuid, request_id, ..
                    } => break (uuid, request_id),
                    Request::Restore { .. } => (),
                    other => panic!("unexpected request {other:?}"),
                }
            };
            attached.push(uuid);
            reply(
                &mut connection,
                Wire::Attached {
                    uuid,
                    request_id,
                    pid,
                    size: SIZE,
                    start: 0,
                    end: 1,
                    truncated: false,
                    restore: Vec::new(),
                    exit: None,
                },
            );
            if attached.len() == 1 {
                first_replayed.recv_timeout(WAIT).unwrap();
                connection.set_nonblocking(true).unwrap();
                assert_eq!(
                    connection.read(&mut [0]).unwrap_err().kind(),
                    std::io::ErrorKind::WouldBlock
                );
                connection.set_nonblocking(false).unwrap();
            }
            reply(
                &mut connection,
                Wire::Output {
                    uuid,
                    offset: 0,
                    bytes: b"x".to_vec(),
                },
            );
        }
        assert!(attached.contains(&a) && attached.contains(&b));
        while let Some(request) = request(&mut connection) {
            assert!(matches!(request, Request::Restore { .. }));
        }
    });
    let mut client = f.open();
    let count = |s: &WorkspaceSnapshot| s.sessions.iter().filter(|s| s.core_id.is_some()).count();
    client.snapshot(|s| count(s) == 1);
    let fence = client.workspace.set_app_active(true).unwrap();
    assert_eq!(client.result(fence).unwrap(), Outcome::Done);
    advance.send(()).unwrap();
    client.snapshot(|s| count(s) == 2);
    for _ in 0..2 {
        client.wait(|event| matches!(event, Seen::ProgramReport { replay: true, .. }));
    }
    drop(client);
    wire.join().unwrap();
}

fn seed_full_rings(f: &Fixture, executable: &Path) {
    script(
        &f.bin.join("codex"),
        r#"
        /usr/bin/awk 'BEGIN { for (i = 0; i < 8192; i++) printf "%127s\n", "history" }'
        printf '\033]7501;state=idle:app=codex\007'
        exec /bin/sleep 60
    "#,
    );
    f.warm();
    let mut initial = Client::open_inner(&f.home, None, Some(executable.into()));
    let project = initial.project(&f.project);
    for _ in 0..10 {
        initial.launch(&f.project, project, 2);
    }
    eventually(|| {
        let remotes = remote_list(&f.home);
        remotes.len() == 10
            && remotes
                .iter()
                .all(|s| s.head > 0 && s.tail - s.head == anyoned::ring::CAPACITY as u64)
    });
    initial.snapshot(|s| s.sessions.iter().all(|s| s.lifecycle == Lifecycle::Ready));
}

fn usage(pid: i32) -> libc::rusage_info_v4 {
    let mut usage = MaybeUninit::<libc::rusage_info_v4>::uninit();
    // SAFETY: RUSAGE_INFO_V4 writes the matching structure for the selected PID.
    let result =
        unsafe { libc::proc_pid_rusage(pid, libc::RUSAGE_INFO_V4, usage.as_mut_ptr().cast()) };
    assert_eq!(result, 0);
    // SAFETY: success initialized the resource record.
    unsafe { usage.assume_init() }
}

#[test]
fn reopening_ten_full_rings_finishes_invisibly_before_the_io_barrier() {
    let daemon = crate::test_support::RealDaemon::new();
    let f = Fixture::new(daemon.home());
    seed_full_rings(&f, daemon.executable());
    let pid = std::process::id() as i32;
    let before = usage(pid).ri_phys_footprint;
    let start = Instant::now();
    let mut reopened = Client::open_inner(&f.home, None, Some(daemon.executable().into()));
    let mut ids = std::collections::HashSet::new();
    let mut peak = before;
    for _ in 0..10 {
        let Seen::ProgramReport { id, .. } = reopened.wait(|event| {
            matches!(
                event,
                Seen::ProgramReport {
                    replay: true,
                    state: Some((0, _)),
                    ..
                }
            )
        }) else {
            unreachable!()
        };
        assert!(ids.insert(id));
        peak = peak.max(usage(pid).ri_phys_footprint);
    }
    reopened.workspace.runtime().io_barrier().unwrap();
    let replay_elapsed = start.elapsed();
    let (s, ..) =
        reopened.snapshot(|s| s.sessions.iter().filter(|s| s.core_id.is_some()).count() == 10);
    assert!(
        s.sessions
            .iter()
            .all(|s| !s.visible && s.lifecycle == Lifecycle::Ready)
    );
    reopened.queued.extend(reopened.events.try_iter());
    assert!(!reopened.queued.iter().any(|e| matches!(e, Seen::Dirty(..))));
    eprintln!(
        "ten invisible 1 MiB replays through IO barrier: {replay_elapsed:?}, footprint {:.2} -> {:.2} MiB (delta {:.2} MiB)",
        before as f64 / 1048576.0,
        peak as f64 / 1048576.0,
        peak.saturating_sub(before) as f64 / 1048576.0
    );
}

#[test]
#[ignore = "requires the bundled App and an AppKit session; run alone with ANYONE_BENCH_APP"]
fn bundled_app_and_daemon_idle_after_ten_full_rings() {
    struct App(std::process::Child);
    impl Drop for App {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    let executable =
        std::env::var_os("ANYONE_BENCH_APP").expect("absolute bundled executable path");
    let daemon = crate::test_support::RealDaemon::new();
    let f = Fixture::new(daemon.home());
    seed_full_rings(&f, daemon.executable());
    let (mut store, _) = store::Store::open_at(&f.home).unwrap();
    for row in store.load().unwrap().sessions {
        store
            .update_session_status(
                &row.id,
                store::SessionStatus {
                    state: "Starting",
                    unread: false,
                    last_active_at: row.last_active_at,
                },
            )
            .unwrap();
    }
    drop(store);
    let database = db(&f.home);
    let started = Instant::now();
    let mut app = App(Process::new(executable)
        .env_clear()
        .envs(f.vars(None))
        .env("ANYONE_HOME", &f.home)
        .env("CFFIXED_USER_HOME", &f.home)
        .spawn()
        .unwrap());
    let pid = app.0.id() as i32;
    let daemon_pid = daemon.pid();
    eventually(|| {
        assert!(
            app.0.try_wait().unwrap().is_none(),
            "fixture App exited before reattachment"
        );
        database
            .query_row(
                "SELECT count(*) FROM sessions WHERE state = 'Ready'",
                [],
                |row| row.get::<_, u32>(0),
            )
            .unwrap()
            == 10
    });
    let replay_elapsed = started.elapsed();
    // Let the last deferred restore/state publication and App startup finish.
    thread::sleep(Duration::from_secs(1));
    let app_usage = usage(pid);
    let daemon_usage = usage(daemon_pid);
    let sample = Process::new("/usr/bin/top")
        .env_clear()
        .args([
            "-l",
            "4",
            "-s",
            "2",
            "-pid",
            &pid.to_string(),
            "-pid",
            &daemon_pid.to_string(),
            "-stats",
            "pid,command,cpu,mem",
        ])
        .output()
        .unwrap();
    assert!(sample.status.success());
    let output = String::from_utf8_lossy(&sample.stdout);
    assert!(
        output
            .lines()
            .any(|line| line.contains(&pid.to_string()) && line.contains("anyOne"))
    );
    assert!(
        output
            .lines()
            .any(|line| line.contains(&daemon_pid.to_string()) && line.contains("anyoned"))
    );
    eprintln!(
        "App ready after ten full rings in {replay_elapsed:?}, lifetime peak footprint App {:.2} MiB daemon {:.2} MiB\n{output}",
        app_usage.ri_lifetime_max_phys_footprint as f64 / 1048576.0,
        daemon_usage.ri_lifetime_max_phys_footprint as f64 / 1048576.0,
    );
}

#[test]
fn startup_binds_fingerprint_for_a_spawned_but_uncommitted_start() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    let uuid = insert_missing(&f.home, &f.project, "Starting");
    let rt = daemon.runtime(Box::new(|_, _| {}));
    let spawned = rt
        .spawn_resolved(
            uuid,
            crate::agents::LaunchSpec {
                argv: vec!["/bin/sleep".into(), "60".into()],
                cwd: f.project.clone(),
                env: Vec::new(),
                ignored_env: Vec::new(),
            },
            SIZE,
            Default::default(),
        )
        .unwrap();
    let started = crate::observe::start_time(spawned.pid).unwrap().unwrap();
    assert_eq!(row(&f.home, uuid).state, "Starting");
    assert!(row(&f.home, uuid).pid.is_none());
    drop(rt);

    let mut client = f.open();
    let (snapshot, ..) = client.snapshot(|s| {
        session(s, uuid).is_some_and(|s| {
            s.lifecycle == Lifecycle::Starting && s.pid.is_some() && s.core_id.is_some()
        })
    });
    assert!(!session(&snapshot, uuid).unwrap().visible);
    let bound = row(&f.home, uuid);
    assert_eq!(bound.pid, Some(spawned.pid as u32));
    assert_eq!(bound.started, Some(started));
}

fn raw_spawn(daemon: &Embedded, cwd: &Path, argv: &[&str]) -> Uuid {
    let runtime = daemon.runtime(Box::new(|_, _| {}));
    let spawned = runtime
        .spawn(io::Spawn {
            argv: argv.iter().map(OsString::from).collect(),
            cwd: cwd.into(),
            size: SIZE,
        })
        .unwrap();
    Uuid::new(spawned.uuid).unwrap()
}

#[test]
fn startup_repairs_closing_marks_absent_live_dormant_and_keeps_exited_rings() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    for (kind, gate, code) in [("agy", "pre-exit", 23), ("codex", "post-exit", 24)] {
        script(
            &f.bin.join(kind),
            &format!(
                r#"
            printf 'retained fixture output\n'
            while [ ! -e "$HOME/{gate}" ]; do /bin/sleep .01; done
            exit {code}
        "#
            ),
        );
    }
    f.warm();
    let missing = insert_missing(&f.home, &f.project, "Live");
    let mut old = f.open();
    let project = old.project(&f.project);
    let closing = old.launch(&f.project, project, 1);
    let exited = old.launch(&f.project, project, 3);
    let passive = old.launch(&f.project, project, 2);
    drop(old);
    fs::write(f.home.join("pre-exit"), b"").unwrap();
    let orphan_exit = raw_spawn(&daemon, &f.project, &["/usr/bin/false"]);
    eventually(|| {
        let list = remote_list(&f.home);
        list.iter()
            .any(|r| r.uuid == exited && r.exit == Some(Exit::Code(23)))
            && list
                .iter()
                .any(|r| r.uuid == orphan_exit && r.exit.is_some())
    });
    {
        // Simulate the App stopping after the persisted intent, before Close.
        let (mut store, _) = store::Store::open_at(&f.home).unwrap();
        store
            .set_session_closing(model::uuid_text(&closing), true)
            .unwrap();
    }

    let mut reopened = f.open();
    let (snapshot, _, _) =
        reopened.snapshot(|s| session(s, exited).is_some_and(|s| s.last_exit_code == Some(23)));
    assert!(session(&snapshot, exited).unwrap().core_id.is_none());
    assert!(!session(&snapshot, passive).unwrap().visible);
    assert_eq!(
        session(&snapshot, missing).unwrap().lifecycle,
        Lifecycle::Dormant
    );
    assert!(session(&snapshot, orphan_exit).is_none());
    reopened.snapshot(|s| session(s, closing).is_none());
    assert!(row(&f.home, closing).archived.is_some());
    eventually(|| {
        let sessions = remote_list(&f.home);
        !sessions
            .iter()
            .any(|r| r.uuid == closing || r.uuid == orphan_exit)
    });
    assert!(remote_list(&f.home).iter().any(|r| r.uuid == exited));
    let attach_exit = reopened.workspace.focus(exited).unwrap();
    reopened.result(attach_exit).unwrap();
    let (snapshot, _, _) = reopened.snapshot(|s| {
        s.focused == Some(exited) && session(s, exited).is_some_and(|s| s.core_id.is_some())
    });
    let id = session(&snapshot, exited).unwrap().core_id.unwrap();
    eventually(|| {
        reopened
            .workspace
            .runtime()
            .screen_text(id)
            .is_ok_and(|s| s.contains("retained fixture output"))
    });

    fs::write(f.home.join("post-exit"), b"").unwrap();
    let (snapshot, _, _) =
        reopened.snapshot(|s| session(s, passive).is_some_and(|s| s.last_exit_code == Some(24)));
    assert!(session(&snapshot, passive).unwrap().core_id.is_some());
    assert!(remote_list(&f.home).iter().any(|r| r.uuid == passive));
    let close_exit = reopened.workspace.close_session(passive).unwrap();
    reopened.result(close_exit).unwrap();
    reopened.snapshot(|s| session(s, passive).is_none());
    assert!(row(&f.home, passive).archived.is_some());
    eventually(|| !remote_list(&f.home).iter().any(|r| r.uuid == passive));
}

fn repo_git(f: &Fixture, dir: &Path, args: &[&str]) {
    let selected = Process::new("/usr/bin/xcode-select")
        .arg("-p")
        .output()
        .unwrap();
    assert!(selected.status.success());
    let developer = String::from_utf8(selected.stdout).unwrap();
    let binary = Path::new(developer.trim_end()).join("usr/bin/git");
    let output = Process::new(&binary)
        .env_clear()
        .envs(f.vars(None))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .args([
            "--no-optional-locks",
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "-c",
            "core.hooksPath=/dev/null",
            "-C",
        ])
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn make_worktree(f: &Fixture) -> PathBuf {
    let linked = f.home.join("linked");
    let git = |args: &[&str]| repo_git(f, &f.project, args);
    git(&["init", "--template=", "-b", "trunk"]);
    git(&["commit", "--allow-empty", "-m", "fixture"]);
    git(&["worktree", "add", "-b", "topic", linked.to_str().unwrap()]);
    linked
}

#[test]
fn git_results_follow_the_selected_launch_folder_across_sibling_worktrees() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    let linked = make_worktree(&f);
    let child = linked.join("src");
    fs::create_dir(&child).unwrap();
    fs::write(child.join("only-in-topic"), b"pending\n").unwrap();
    f.warm();
    let mut client = f.open();
    let project = client.project(&f.project);
    let primary = client.launch(&f.project, project, 1);
    let other = client.launch(&child, project, 4);
    for (selected, expected, count) in [(primary, "trunk", 0), (other, "topic", 1)] {
        let focus = client.workspace.focus(selected).unwrap();
        client.result(focus).unwrap();
        let refresh = client.workspace.refresh_git(vec![project]).unwrap();
        client.result(refresh).unwrap();
        let (snapshot, ..) = client.snapshot(|s| {
            s.focused == Some(selected)
                && matches!(s.projects[0].git, ProjectGitSnapshot::Ready { .. })
        });
        let ProjectGitSnapshot::Ready {
            branch,
            changed_files,
            ..
        } = &snapshot.projects[0].git
        else {
            unreachable!()
        };
        assert_eq!((branch.as_str(), *changed_files), (expected, count));
        assert_eq!(snapshot.projects.len(), 1);
    }
}

#[test]
fn launches_in_the_requested_worktree_but_rejects_a_different_repository() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    let linked = make_worktree(&f);
    let nested = linked.join("src");
    fs::create_dir_all(&nested).unwrap();
    let alias = f.home.join("alias");
    std::os::unix::fs::symlink(&nested, &alias).unwrap();
    let other = f.project.join("other");
    fs::create_dir(&other).unwrap();
    repo_git(
        &f,
        &other,
        &["init", "--quiet", "--template=", "-b", "other"],
    );
    f.warm();
    let mut client = f.open();
    let project = client.project(&f.project);
    let check = client
        .workspace
        .validate_directory(project, alias.clone())
        .unwrap();
    assert_eq!(
        client.result(check).unwrap(),
        Outcome::Directory {
            worktree: Some(linked.canonicalize().unwrap().to_str().unwrap().into()),
            branch: Some("topic".into()),
        }
    );
    let (invalid, wrong) = client
        .workspace
        .create_session(project, other.clone(), 4)
        .unwrap();
    assert!(
        client.result(invalid).is_err(),
        "the other repository must never be launched under the first"
    );
    assert!(remote_list(&f.home).is_empty());
    let (mut store, _) = store::Store::open_at(&f.home).unwrap();
    let saved = store.load().unwrap();
    assert_eq!(saved.projects.len(), 1);
    assert!(
        saved
            .sessions
            .iter()
            .all(|s| s.id != model::uuid_text(&wrong))
    );
    drop(store);
    let uuid = client.launch(&alias, project, 4);
    let (snapshot, ..) = client.snapshot(|s| session(s, uuid).is_some_and(|s| s.core_id.is_some()));
    let launched = session(&snapshot, uuid).unwrap();
    assert_eq!(launched.project_id, project);
    assert_eq!(Path::new(&launched.cwd), alias);
    assert_eq!(
        crate::observe::cwd(launched.pid.unwrap() as i32)
            .unwrap()
            .unwrap(),
        nested.canonicalize().unwrap()
    );
    let picker = client
        .workspace
        .validate_directory(project, nested.clone())
        .unwrap();
    assert!(matches!(
        client.result(picker),
        Ok(Outcome::Directory { .. })
    ));
    let profile = snapshot
        .profiles
        .iter()
        .find(|p| p.agent_kind == "codex")
        .unwrap();
    let choose = |client: &Client| {
        client
            .workspace
            .queue_picked_session(
                project,
                nested.clone(),
                profile.id,
                profile.revision,
                picker,
                ("directory-model".into(), "high".into()),
            )
            .unwrap()
    };
    let launch = choose(&client);
    let Outcome::Session(picked) = client.result(launch).unwrap() else {
        panic!("expected picked session")
    };
    let (snapshot, ..) = client.snapshot(|s| session(s, picked).is_some_and(|s| s.pid.is_some()));
    let picked = session(&snapshot, picked).unwrap();
    assert_eq!(picked.model.as_deref(), Some("directory-model"));
    assert_eq!(
        crate::observe::cwd(picked.pid.unwrap() as i32)
            .unwrap()
            .unwrap(),
        nested.canonicalize().unwrap()
    );
    let stale = choose(&client);
    assert!(matches!(
        client.result(stale),
        Err(Error::DirectoryUnverified)
    ));
    let terminal = client
        .workspace
        .queue_terminal(project, nested.clone())
        .unwrap();
    let Outcome::Session(shell) = client.result(terminal).unwrap() else {
        panic!("expected terminal")
    };
    let (snapshot, ..) = client.snapshot(|s| session(s, shell).is_some_and(|s| s.pid.is_some()));
    assert_eq!(
        session(&snapshot, shell).unwrap().cwd,
        nested.to_str().unwrap()
    );
    assert_eq!(snapshot.projects.len(), 1);
}

#[test]
fn a_worktree_that_switches_its_common_directory_invalidates_the_picker() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    let linked = make_worktree(&f);
    f.warm();
    let mut client = f.open();
    let project = client.project(&f.project);
    let preview = client
        .workspace
        .validate_directory(project, linked.clone())
        .unwrap();
    assert!(matches!(
        client.result(preview),
        Ok(Outcome::Directory { .. })
    ));
    let (snapshot, ..) = client.snapshot(|s| !s.profiles.is_empty());
    let profile = &snapshot.profiles[0];
    let marker = fs::read_to_string(linked.join(".git")).unwrap();
    let admin = Path::new(marker.trim().strip_prefix("gitdir: ").unwrap());
    let other = f.home.join("different.git");
    fs::create_dir(&other).unwrap();
    fs::write(
        admin.join("commondir"),
        other.as_os_str().as_encoded_bytes(),
    )
    .unwrap();
    let launch = client
        .workspace
        .queue_picked_session(
            project,
            linked,
            profile.id,
            profile.revision,
            preview,
            ("".into(), "".into()),
        )
        .unwrap();
    assert!(matches!(
        client.result(launch),
        Err(Error::DirectoryUnverified)
    ));
    assert!(remote_list(&f.home).is_empty());
}

#[test]
fn a_plain_root_cannot_be_redirected_after_it_was_registered() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    f.warm();
    let mut client = f.open();
    let project = client.project(&f.project);
    let other = f.home.join("other");
    fs::rename(&f.project, &other).unwrap();
    std::os::unix::fs::symlink(&other, &f.project).unwrap();
    let check = client.workspace.validate_directory(project, other).unwrap();
    assert!(matches!(
        client.result(check),
        Err(Error::DirectoryUnverified)
    ));
    let check = client
        .workspace
        .validate_directory(project, PathBuf::new())
        .unwrap();
    assert!(matches!(
        client.result(check),
        Err(Error::DirectoryUnverified)
    ));
    assert!(remote_list(&f.home).is_empty());
}

#[test]
fn a_plain_project_that_became_bare_requires_a_new_project_identity() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    f.warm();
    let mut client = f.open();
    let project = client.project(&f.project);
    repo_git(
        &f,
        &f.project,
        &["init", "-q", "--bare", "--template=", "-b", "bare"],
    );
    let check = client
        .workspace
        .validate_directory(project, f.project.clone())
        .unwrap();
    assert!(matches!(
        client.result(check),
        Err(Error::DirectoryUnverified)
    ));
    assert!(remote_list(&f.home).is_empty());
}

#[test]
fn a_folder_replaced_while_reviewing_cannot_receive_a_launch() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    f.warm();
    let mut client = f.open();
    let edit = client
        .workspace
        .update_profile(
            1,
            crate::profile::Field::ExtraArgs,
            "--dangerously-skip-permissions".into(),
        )
        .unwrap();
    client.result(edit).unwrap();
    let (request, _) = client
        .workspace
        .create_session(0, f.project.clone(), 1)
        .unwrap();
    assert!(matches!(
        client.result(request),
        Ok(Outcome::LaunchReview { .. })
    ));
    fs::rename(&f.project, f.home.join("original")).unwrap();
    fs::create_dir(&f.project).unwrap();
    let confirm = client.workspace.resolve_launch(request, true).unwrap();
    assert!(matches!(
        client.result(confirm),
        Err(Error::DirectoryUnverified)
    ));
    let stored = store::Store::open_at(&f.home).unwrap().0.load().unwrap();
    assert!(stored.projects.is_empty() && stored.sessions.is_empty());
    assert!(remote_list(&f.home).is_empty());
}

#[test]
fn a_plain_directory_preview_never_inserts_a_project_or_survives_replacement() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    f.warm();
    let mut client = f.open();
    let project = client.project(&f.project);
    let left = f.project.join("left");
    let right = f.project.join("right");
    fs::create_dir(&left).unwrap();
    fs::create_dir(&right).unwrap();
    let (snapshot, ..) = client.snapshot(|s| !s.profiles.is_empty());
    let shell = snapshot
        .profiles
        .iter()
        .find(|p| p.agent_kind == "shell")
        .unwrap();
    let first = client
        .workspace
        .validate_directory(project, left.clone())
        .unwrap();
    assert!(matches!(
        client.result(first),
        Ok(Outcome::Directory {
            worktree: None,
            branch: None
        })
    ));
    let next = client
        .workspace
        .validate_directory(project, right.clone())
        .unwrap();
    client.result(next).unwrap();
    let stale = client
        .workspace
        .queue_picked_session(
            project,
            left,
            shell.id,
            shell.revision,
            first,
            ("".into(), "".into()),
        )
        .unwrap();
    assert!(matches!(
        client.result(stale),
        Err(Error::DirectoryUnverified)
    ));
    fs::remove_dir(&right).unwrap();
    let gone = client
        .workspace
        .queue_picked_session(
            project,
            right,
            shell.id,
            shell.revision,
            next,
            ("".into(), "".into()),
        )
        .unwrap();
    assert!(matches!(
        client.result(gone),
        Err(Error::DirectoryUnverified)
    ));
    let saved = store::Store::open_at(&f.home).unwrap().0.load().unwrap();
    assert_eq!(saved.projects.len(), 1);
    assert!(saved.sessions.is_empty() && remote_list(&f.home).is_empty());
}

#[test]
fn adopts_live_worktree_sessions_after_the_database_is_lost_or_rebuilt() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    let linked = make_worktree(&f);
    let binary = f.bin.join("agy");
    // A script that execs sleep is deliberately classified as shell. To test
    // basename matching, copy the inert system binary under a fixture name.
    fs::remove_file(&binary).unwrap();
    fs::copy("/bin/sleep", &binary).unwrap();
    let signed = Process::new("/usr/bin/codesign")
        .env_clear()
        .args(["--force", "--sign", "-"])
        .arg(&binary)
        .output()
        .unwrap();
    assert!(
        signed.status.success(),
        "{}",
        String::from_utf8_lossy(&signed.stderr)
    );
    f.warm();
    let mut old = f.open();
    old.project(&f.project);
    drop(old);
    let uuid = raw_spawn(&daemon, &linked, &[binary.to_str().unwrap(), "60"]);
    let shell = raw_spawn(&daemon, &f.project, &["/bin/sleep", "60"]);
    let pid = remote_list(&f.home)
        .iter()
        .find(|r| r.uuid == uuid)
        .unwrap()
        .pid;

    for rebuilt in [false, true] {
        let database = f.home.join("anyone.db");
        if rebuilt {
            fs::write(&database, b"not a SQLite database").unwrap();
        } else {
            fs::remove_file(&database).unwrap();
        }
        let mut reopened = f.open();
        if rebuilt {
            reopened.wait(|seen| matches!(seen, Seen::Rebuilt));
            assert!(fs::read_dir(&f.home).unwrap().any(|entry| {
                entry
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with("anyone.db.corrupt.")
            }));
        }
        let (snapshot, _, _) = reopened.snapshot(|s| {
            [uuid, shell]
                .into_iter()
                .all(|id| session(s, id).is_some_and(|s| s.core_id.is_some()))
        });
        assert_eq!(snapshot.projects.len(), 1);
        assert_eq!(session(&snapshot, shell).unwrap().agent_kind, "shell");
        assert_eq!(
            session(&snapshot, shell).unwrap().project_id,
            snapshot.projects[0].id
        );
        let project = &snapshot.projects[0];
        assert_eq!(
            Path::new(&project.fields.root_path),
            f.project.canonicalize().unwrap()
        );
        assert_eq!(
            Path::new(project.fields.git_common_dir.as_deref().unwrap()),
            f.project.join(".git").canonicalize().unwrap()
        );
        let adopted = session(&snapshot, uuid).unwrap();
        assert!(adopted.adopted);
        assert!(session(&snapshot, shell).unwrap().adopted);
        assert_eq!(adopted.lifecycle, Lifecycle::Starting);
        assert!(!adopted.visible);
        assert_eq!(adopted.pid, Some(pid as u32));
        assert_eq!(
            adopted.pid_started_at,
            crate::observe::start_time(pid).unwrap()
        );
        assert!(row(&f.home, uuid).started.is_some());
        assert_eq!(adopted.project_id, project.id);
        assert_eq!(adopted.agent_kind, "agy");
        assert_eq!(adopted.profile_id, None);
        assert_eq!(adopted.model, None);
        assert_eq!(session(&snapshot, shell).unwrap().profile_id, None);
        let args: String = db(&f.home)
            .query_row(
                "SELECT extra_args_json FROM sessions WHERE id=?1",
                [model::uuid_text(&uuid)],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(args, "[]");
        assert_eq!(Path::new(&adopted.cwd), linked.canonicalize().unwrap());
        assert_eq!(reopened.project(&linked), project.id);
    }
    // The metadata must survive archiving, process exit and reopening the
    // store. A later default cannot authorize a replacement process.
    let mut client = f.open();
    client.snapshot(|s| session(s, uuid).is_some_and(|s| s.core_id.is_some()));
    let close = client.workspace.close_session(uuid).unwrap();
    client.result(close).unwrap();
    client.snapshot(|s| session(s, uuid).is_none() && s.has_archived_sessions);
    drop(client);
    let mut client = f.open();
    let reopen = client.workspace.reopen_session(Some(uuid)).unwrap();
    assert!(matches!(
        client.result(reopen),
        Err(Error::Launch(crate::agents::LaunchError::UnknownLaunch))
    ));
    assert!(row(&f.home, uuid).archived.is_some());
    drop(client);
    // A previously reopened legacy row is protected by the dispatch guard too.
    store::Store::open_at(&f.home)
        .unwrap()
        .0
        .reopen_session(model::uuid_text(&uuid))
        .unwrap();
    let mut client = f.open();
    let focus = client.workspace.focus(uuid).unwrap();
    assert!(matches!(
        client.result(focus),
        Err(Error::Launch(crate::agents::LaunchError::UnknownLaunch))
    ));
    assert!(remote_list(&f.home).iter().all(|r| r.uuid != uuid));
    let (snapshot, ..) =
        client.snapshot(|s| session(s, uuid).is_some_and(|s| s.last_error.is_some()));
    let dormant = session(&snapshot, uuid).unwrap();
    assert!(dormant.adopted && dormant.profile_id.is_none());
    assert_eq!(dormant.lifecycle, Lifecycle::Dormant);
}

#[test]
fn a_socket_loss_is_not_an_exit_and_preserves_the_old_fingerprint() {
    let temp = temp();
    let f = Fixture::new(temp.path());
    f.warm();
    let listener = bind(&f.home);
    let (drop_peer, disconnect) = mpsc::channel();
    let peer = thread::spawn(move || {
        let mut conn = accepted(listener, protocol::VERSION, 0);
        empty_list(&mut conn);
        let Request::Spawn {
            request_id, uuid, ..
        } = request(&mut conn).unwrap()
        else {
            panic!("expected Spawn")
        };
        reply(
            &mut conn,
            Wire::Spawned {
                request_id,
                uuid,
                pid: std::process::id() as i32,
            },
        );
        disconnect.recv_timeout(WAIT).unwrap();
    });
    let mut client = f.open();
    let project = client.project(&f.project);
    let uuid = client.launch(&f.project, project, 1);
    let live = row(&f.home, uuid);
    drop_peer.send(()).unwrap();
    peer.join().unwrap();
    client.wait(|seen| matches!(seen, Seen::DaemonDisconnected));
    let (snapshot, _, _) =
        client.snapshot(|s| session(s, uuid).is_some_and(|s| s.lifecycle == Lifecycle::Dormant));
    let dormant = session(&snapshot, uuid).unwrap();
    assert!(
        dormant.core_id.is_none()
            && dormant.last_exit_code.is_none()
            && dormant.last_error.is_none()
    );
    assert_eq!(dormant.pid, live.pid);
    assert_eq!(dormant.pid_started_at, live.started);
}

#[test]
fn incompatible_startup_preserves_live_rows_and_does_not_replace_the_daemon() {
    let temp = temp();
    let f = Fixture::new(temp.path());
    f.warm();
    let uuid = insert_missing(&f.home, &f.project, "Live");
    let listener = bind(&f.home);
    let launch_listener = listener.try_clone().unwrap();
    let binary = f.bin.join("fake-daemon");
    script(&binary, r#": > "$ANYONE_HOME/should-not-launch""#);
    let peer = thread::spawn(move || {
        // Even an empty incompatible daemon is left alone at startup.
        let mut conn = accepted(listener, protocol::VERSION + 1, 0);
        assert!(request(&mut conn).is_none());
        // An explicit create rechecks. The old daemon must be able to veto
        // replacement if another compatible client has since started a session.
        let mut conn = accepted(launch_listener, protocol::VERSION + 1, 0);
        let Request::Shutdown { request_id } = request(&mut conn).unwrap() else {
            panic!("expected Shutdown")
        };
        reply(
            &mut conn,
            Wire::Error {
                request_id,
                code: ErrorCode::Busy,
                message: "fixture is busy".into(),
            },
        );
        assert!(request(&mut conn).is_none());
    });
    let mut client = Client::open_with_daemon(&f.home, f.hydrate(None), Some(binary));
    client.wait(|seen| {
        matches!(
            seen,
            Seen::Warning(Error::Runtime(RuntimeError::DaemonIncompatible))
        )
    });
    let (snapshot, _, _) = client.snapshot(|s| session(s, uuid).is_some());
    assert_eq!(
        session(&snapshot, uuid).unwrap().lifecycle,
        Lifecycle::Starting
    );
    let req = client.workspace.focus(uuid).unwrap();
    assert!(matches!(
        client.result(req),
        Err(Error::Runtime(RuntimeError::DaemonIncompatible))
    ));
    let req = client.workspace.close_session(uuid).unwrap();
    assert!(matches!(
        client.result(req),
        Err(Error::Runtime(RuntimeError::DaemonIncompatible))
    ));
    let project = session(&snapshot, uuid).unwrap().project_id;
    let (request, new) = client
        .workspace
        .create_session(project, f.project.clone(), 1)
        .unwrap();
    assert!(matches!(
        client.result(request),
        Err(Error::Runtime(RuntimeError::DaemonIncompatible))
    ));
    assert_eq!(row(&f.home, new).state, "Exited");
    assert!(!f.home.join("should-not-launch").exists());
    let unchanged = row(&f.home, uuid);
    assert_eq!(unchanged.state, "Live");
    assert!(!unchanged.closing && unchanged.archived.is_none());
    peer.join().unwrap();
}

pub(super) fn mock_live(uuid: Uuid, tail: u64) -> Remote {
    Remote {
        uuid,
        pid: std::process::id() as i32,
        size: SIZE,
        head: 0,
        tail,
        exit: None,
        group_alive: true,
    }
}

pub(super) fn attachment(conn: &mut UnixStream) -> (u32, Uuid) {
    loop {
        match request(conn).unwrap() {
            Request::Attach {
                request_id, uuid, ..
            } => return (request_id, uuid),
            Request::Restore { .. } => (),
            other => panic!("expected Attach, got {other:?}"),
        }
    }
}

pub(super) fn attached(conn: &mut UnixStream, request_id: u32, uuid: Uuid, end: u64) {
    reply(
        conn,
        Wire::Attached {
            uuid,
            request_id,
            pid: std::process::id() as i32,
            size: SIZE,
            start: 0,
            end,
            truncated: false,
            restore: vec![],
            exit: None,
        },
    );
}

#[test]
fn lagged_discards_the_previous_replay_notice_before_the_new_boundary() {
    let home = temp();
    let f = Fixture::new(home.path());
    let uuid = insert_missing(&f.home, &f.project, "Live");
    let listener = bind(&f.home);
    let mut client = f.open();
    let mut peer = accepted(listener, protocol::VERSION, 1);
    list(&mut peer, vec![mock_live(uuid, 0)]);
    let (request_id, _) = attachment(&mut peer);
    attached(&mut peer, request_id, uuid, 0);
    let (initial, ..) =
        client.snapshot(|s| session(s, uuid).is_some_and(|s| s.replay_truncated == Some(false)));
    let core = session(&initial, uuid).unwrap().core_id.unwrap();
    client.queued.clear();
    reply(&mut peer, Wire::Lagged { uuid, at: 0 });
    let (request_id, _) = attachment(&mut peer);
    let fence = client.workspace.set_app_active(true).unwrap();
    client.result(fence).unwrap();
    let (waiting, ..) = client.snapshot(|s| s.app_active);
    assert_eq!(session(&waiting, uuid).unwrap().replay_truncated, None);
    reply(
        &mut peer,
        Wire::Attached {
            request_id,
            uuid,
            pid: std::process::id() as i32,
            size: SIZE,
            start: 1,
            end: 2,
            truncated: true,
            restore: vec![],
            exit: None,
        },
    );
    reply(
        &mut peer,
        Wire::Output {
            uuid,
            offset: 1,
            bytes: vec![b'x'],
        },
    );
    let (recovered, ..) =
        client.snapshot(|s| session(s, uuid).is_some_and(|s| s.replay_truncated == Some(true)));
    assert_eq!(session(&recovered, uuid).unwrap().core_id, Some(core));
}

fn unresponsive_attach_does_not_block_workspace(acknowledge: bool) {
    let home = temp();
    let f = Fixture::new(home.path());
    let sessions = [
        insert_missing(&f.home, &f.project, "Starting"),
        insert_missing(&f.home, &f.project, "Starting"),
    ];
    let listener = bind(&f.home);
    let (blocked, waiting) = mpsc::channel();
    let (first_retry, retried) = mpsc::channel();
    let wire = thread::spawn(move || {
        let mut conn = accepted(listener, protocol::VERSION, 2);
        list(&mut conn, sessions.map(|uuid| mock_live(uuid, 2)).into());
        let (req, first) = attachment(&mut conn);
        if acknowledge {
            attached(&mut conn, req, first, 2);
            reply(
                &mut conn,
                Wire::Output {
                    uuid: first,
                    offset: 0,
                    bytes: b"x".to_vec(),
                },
            );
        }
        blocked.send(first).unwrap();
        let mut attempts = 1;
        let mut healthy = None;
        while let Some(req) = request(&mut conn) {
            match req {
                Request::Detach { uuid, .. } => assert_eq!(uuid, first),
                Request::Restore { .. } => (),
                Request::Attach {
                    request_id, uuid, ..
                } if uuid != first => {
                    assert!(healthy.replace(uuid).is_none());
                    attached(&mut conn, request_id, uuid, 0);
                }
                Request::Attach {
                    request_id, uuid, ..
                } => {
                    assert!(
                        healthy.is_some(),
                        "a stalled session retried before its peer"
                    );
                    attempts += 1;
                    assert!(attempts <= 3);
                    reply(
                        &mut conn,
                        Wire::Error {
                            request_id,
                            code: ErrorCode::System,
                            message: String::new(),
                        },
                    );
                    if attempts == 3 {
                        first_retry.send(()).unwrap();
                    }
                    assert_eq!(uuid, first);
                }
                other => panic!("unexpected request {other:?}"),
            }
        }
        assert_eq!(attempts, 3);
    });
    let mut client = f.open();
    let first = waiting.recv_timeout(WAIT).unwrap();
    let command = client.workspace.set_app_active(true).unwrap();
    assert_eq!(client.result(command).unwrap(), Outcome::Done);
    let (snapshot, ..) = client.snapshot(|s| s.app_active);
    let second = *sessions.iter().find(|&&uuid| uuid != first).unwrap();
    assert!(session(&snapshot, second).unwrap().core_id.is_none());
    client.snapshot(|s| session(s, second).is_some_and(|s| s.core_id.is_some()));
    retried.recv_timeout(WAIT).unwrap();
    drop(client);
    wire.join().unwrap();
}

#[test]
fn attached_reply_timeout_allows_other_sessions_and_bounded_retries() {
    unresponsive_attach_does_not_block_workspace(false);
}

#[test]
fn stalled_replay_timeout_allows_other_sessions_and_bounded_retries() {
    unresponsive_attach_does_not_block_workspace(true);
}

#[test]
fn rapid_focus_changes_promote_the_latest_session_without_parallel_replay() {
    let home = temp();
    let f = Fixture::new(home.path());
    let uuids = [(); 3].map(|()| insert_missing(&f.home, &f.project, "Starting"));
    let listener = bind(&f.home);
    let (replaying, first) = mpsc::channel();
    let (advance, chosen) = mpsc::channel();
    let wire = thread::spawn(move || {
        let mut conn = accepted(listener, protocol::VERSION, 3);
        list(&mut conn, uuids.map(|uuid| mock_live(uuid, 1)).into());
        let (request_id, uuid) = attachment(&mut conn);
        attached(&mut conn, request_id, uuid, 1);
        replaying.send(uuid).unwrap();
        let (latest, superseded) = chosen.recv_timeout(WAIT).unwrap();
        conn.set_nonblocking(true).unwrap();
        assert_eq!(
            conn.read(&mut [0]).unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        conn.set_nonblocking(false).unwrap();
        reply(
            &mut conn,
            Wire::Output {
                uuid,
                offset: 0,
                bytes: b"x".to_vec(),
            },
        );
        for want in [latest, superseded] {
            let (request_id, uuid) = attachment(&mut conn);
            assert_eq!(uuid, want);
            attached(&mut conn, request_id, uuid, 0);
        }
        while let Some(req) = request(&mut conn) {
            assert!(matches!(req, Request::Restore { .. }));
        }
    });
    let mut client = f.open();
    let first = first.recv_timeout(WAIT).unwrap();
    let remaining = uuids
        .into_iter()
        .filter(|&uuid| uuid != first)
        .collect::<Vec<_>>();
    let earlier = client.workspace.focus(remaining[0]).unwrap();
    let latest = client.workspace.focus(remaining[1]).unwrap();
    assert_eq!(client.result(earlier).unwrap(), Outcome::Done);
    client.snapshot(|s| s.focused == Some(remaining[1]));
    advance.send((remaining[1], remaining[0])).unwrap();
    assert_eq!(client.result(latest).unwrap(), Outcome::Done);
    client.snapshot(|s| s.sessions.iter().all(|s| s.core_id.is_some()));
    drop(client);
    wire.join().unwrap();
}

#[test]
fn close_waits_for_the_queued_session_exit_subscription_and_keeps_the_exit_code() {
    let home = temp();
    let f = Fixture::new(home.path());
    let uuids = [(); 2].map(|()| insert_missing(&f.home, &f.project, "Starting"));
    let listener = bind(&f.home);
    let (replaying, first) = mpsc::channel();
    let (advance, closing) = mpsc::channel();
    let (client_done, wait_for_client) = mpsc::channel();
    let wire = thread::spawn(move || {
        let mut conn = accepted(listener, protocol::VERSION, 2);
        let remotes: Vec<_> = uuids.map(|uuid| mock_live(uuid, 1)).into();
        list(&mut conn, remotes.clone());
        let (request_id, uuid) = attachment(&mut conn);
        attached(&mut conn, request_id, uuid, 1);
        replaying.send(uuid).unwrap();
        let closing = closing.recv_timeout(WAIT).unwrap();
        reply(
            &mut conn,
            Wire::Output {
                uuid,
                offset: 0,
                bytes: b"x".to_vec(),
            },
        );
        let mut acknowledged = false;
        loop {
            match request(&mut conn).expect("client disconnected before closing the session") {
                Request::List { request_id } => reply(
                    &mut conn,
                    Wire::Sessions {
                        request_id,
                        sessions: remotes.clone(),
                    },
                ),
                Request::Attach {
                    request_id, uuid, ..
                } => {
                    assert_eq!(uuid, closing);
                    assert!(!acknowledged);
                    acknowledged = true;
                    attached(&mut conn, request_id, uuid, 0);
                }
                Request::Close { request_id, uuid } => {
                    assert!(acknowledged, "close before the exit subscription");
                    assert_eq!(uuid, closing);
                    reply(&mut conn, Wire::Ok { request_id });
                    reply(
                        &mut conn,
                        Wire::Exit {
                            uuid,
                            exit: Exit::Code(17),
                        },
                    );
                    break;
                }
                Request::Restore { .. } | Request::Detach { .. } => (),
                other => panic!("{other:?}"),
            }
        }
        // Exit alone leaves the UUID reserved by the daemon. Report the
        // retained exit once, then confirm the daemon has released it.
        let mut checked_exit = false;
        loop {
            match request(&mut conn).expect("client disconnected before checking close") {
                Request::List { request_id } => {
                    let mut sessions: Vec<_> = remotes
                        .iter()
                        .filter(|r| !checked_exit || r.uuid != closing)
                        .cloned()
                        .collect();
                    if let Some(remote) = sessions.iter_mut().find(|r| r.uuid == closing) {
                        remote.exit = Some(Exit::Code(17));
                        remote.group_alive = false;
                    }
                    reply(
                        &mut conn,
                        Wire::Sessions {
                            request_id,
                            sessions,
                        },
                    );
                    if checked_exit {
                        break;
                    }
                    checked_exit = true;
                }
                Request::Close { request_id, .. } => reply(&mut conn, Wire::Ok { request_id }),
                Request::Detach { .. } | Request::Restore { .. } => (),
                other => panic!("{other:?}"),
            }
        }
        wait_for_client.recv_timeout(WAIT).unwrap();
    });
    let mut client = f.open();
    let first = first.recv_timeout(WAIT).unwrap();
    let close = *uuids.iter().find(|&&uuid| uuid != first).unwrap();
    let command = client.workspace.close_session(close).unwrap();
    assert_eq!(client.result(command).unwrap(), Outcome::Done);
    let (snapshot, ..) =
        client.snapshot(|s| session(s, close).is_some_and(|s| s.lifecycle == Lifecycle::Closing));
    assert!(session(&snapshot, close).unwrap().core_id.is_none());
    advance.send(close).unwrap();
    client.snapshot(|s| session(s, close).is_none());
    let (code, archived) = db(&f.home)
        .query_row(
            "SELECT last_exit_code, archived_at IS NOT NULL FROM sessions WHERE id = ?",
            [model::uuid_text(&close)],
            |row| Ok((row.get::<_, i32>(0)?, row.get::<_, bool>(1)?)),
        )
        .unwrap();
    assert_eq!((code, archived), (17, true));
    drop(client);
    client_done.send(()).unwrap();
    wire.join().unwrap();
}

#[test]
fn the_latest_focus_during_list_gets_the_first_replay_slot() {
    let home = temp();
    let f = Fixture::new(home.path());
    let a = insert_missing(&f.home, &f.project, "Starting");
    let b = insert_missing(&f.home, &f.project, "Starting");
    let listener = bind(&f.home);
    let (continue_list, selected) = mpsc::channel();
    let wire = thread::spawn(move || {
        let mut conn = accepted(listener, protocol::VERSION, 2);
        selected.recv_timeout(WAIT).unwrap();
        list(&mut conn, vec![mock_live(a, 0), mock_live(b, 0)]);
        for want in [a, b] {
            let (request_id, uuid) = attachment(&mut conn);
            assert_eq!(uuid, want);
            attached(&mut conn, request_id, uuid, 0);
        }
        while let Some(req) = request(&mut conn) {
            assert!(matches!(req, Request::Restore { .. }));
        }
    });
    let mut client = f.open();
    let earlier = client.workspace.focus(b).unwrap();
    let latest = client.workspace.focus(a).unwrap();
    continue_list.send(()).unwrap();
    assert_eq!(client.result(earlier).unwrap(), Outcome::Done);
    assert_eq!(client.result(latest).unwrap(), Outcome::Done);
    client.snapshot(|s| s.sessions.iter().all(|s| s.core_id.is_some()));
    drop(client);
    wire.join().unwrap();
}

#[test]
fn a_focus_still_in_the_mailbox_preempts_the_deferred_selection() {
    let home = temp();
    let f = Fixture::new(home.path());
    let a = insert_missing(&f.home, &f.project, "Starting");
    let b = insert_missing(&f.home, &f.project, "Starting");
    let listener = bind(&f.home);
    let (release_list, released) = mpsc::channel();
    let (resume, paused) = mpsc::channel();
    let wire = thread::spawn(move || {
        let mut conn = accepted(listener, protocol::VERSION, 2);
        released.recv_timeout(WAIT).unwrap();
        list(&mut conn, vec![mock_live(a, 0), mock_live(b, 0)]);
        for expected in [b, a] {
            let (request_id, uuid) = attachment(&mut conn);
            assert_eq!(uuid, expected);
            attached(&mut conn, request_id, uuid, 0);
        }
        while let Some(req) = request(&mut conn) {
            assert!(matches!(req, Request::Restore { .. }));
        }
    });
    // Pause the state thread at the bypass command. The first focus is now
    // deferred; enqueue the second *after* Sessions, not behind the List barrier.
    let gate = Mutex::new(Some(paused));
    let mut client = Client::observing(&f.home, None, None, move |event| {
        if matches!(event, Event::Command { .. })
            && let Some(paused) = gate.lock().unwrap().take()
        {
            release_list.send(()).unwrap();
            paused.recv_timeout(WAIT).unwrap();
        }
    });
    let earlier = client.workspace.focus(a).unwrap();
    let bypass = client.workspace.set_window_visible(false).unwrap();
    eventually(|| {
        client
            .workspace
            .mailbox
            .inbox
            .lock()
            .unwrap()
            .queue
            .iter()
            .any(|message| matches!(message, Message::Sessions(Ok(_))))
    });
    let latest = client.workspace.focus(b).unwrap();
    resume.send(()).unwrap();
    for id in [bypass, earlier, latest] {
        assert_eq!(client.result(id).unwrap(), Outcome::Done);
    }
    client.snapshot(|s| s.focused == Some(b) && s.sessions.iter().all(|s| s.core_id.is_some()));
    drop(client);
    wire.join().unwrap();
}

#[test]
fn a_local_attach_failure_after_disconnect_does_not_confirm_release() {
    let home = temp();
    let f = Fixture::new(home.path());
    f.warm();
    let uuid = insert_missing(&f.home, &f.project, "Starting");
    let (mut store, _) = store::Store::open_at(&f.home).unwrap();
    store
        .set_session_closing(model::uuid_text(&uuid), true)
        .unwrap();
    let saved = store.load().unwrap();
    let listener = bind(&f.home);
    let (send, receive) = mpsc::channel();
    let inventories = send.clone();
    let runtime = Arc::new(
        Runtime::start_with_remote(
            Box::new(move |_, event| {
                if let io::Event::Sessions(result) = event {
                    let _ = inventories.send(Message::Sessions(result.map(<[_]>::to_vec)));
                }
            }),
            None,
            Some(f.home.clone()),
            Some(Box::new(move |event| {
                let _ = send.send(Message::Remote(event));
            })),
        )
        .unwrap(),
    );
    let mut state = model::State::new(
        store,
        saved,
        runtime,
        Arc::default(),
        f.home.clone(),
        Arc::new(|_| {}),
    );
    let apply_list = |state: &mut model::State| {
        state.list_sessions();
        loop {
            match receive.recv_timeout(WAIT).unwrap() {
                Message::Sessions(result) => {
                    state.listed(result);
                    break;
                }
                Message::Remote(event @ io::RemoteEvent::DaemonConnected(..)) => {
                    state.remote_event(event);
                }
                _ => panic!("expected inventory"),
            }
        }
    };
    let apply_disconnect = |state: &mut model::State| {
        let Message::Remote(event @ io::RemoteEvent::Disconnected) =
            receive.recv_timeout(WAIT).unwrap()
        else {
            panic!("expected disconnect")
        };
        state.remote_event(event);
    };
    let (disconnect, wait) = mpsc::channel();
    let first_peer = thread::spawn(move || {
        let mut peer = accepted(listener, protocol::VERSION, 1);
        list(&mut peer, vec![mock_live(uuid, 0)]);
        wait.recv_timeout(WAIT).unwrap();
    });
    apply_list(&mut state);
    disconnect.send(()).unwrap();
    first_peer.join().unwrap();
    apply_disconnect(&mut state);
    state.tick_attach(true);
    let Message::Remote(
        result @ io::RemoteEvent::AttachResult(
            _,
            Err(io::AttachFailure::Connection(RuntimeError::Unknown)),
        ),
    ) = receive.recv_timeout(WAIT).unwrap()
    else {
        panic!("expected local attach failure")
    };
    state.remote_event(result);
    assert!(!state.sessions[0].uuid_released);
    assert!(row(&f.home, uuid).archived.is_none());
    assert!(state.list_deadline().is_some());

    let listener = replace_listener(&f.home);
    let (disconnect, wait) = mpsc::channel();
    let second_peer = thread::spawn(move || {
        let mut peer = accepted(listener, protocol::VERSION, 1);
        list(&mut peer, vec![mock_live(uuid, 0)]);
        let Request::Close {
            request_id,
            uuid: target,
        } = request(&mut peer).unwrap()
        else {
            panic!("expected Close after the occupied UUID was listed")
        };
        assert_eq!(uuid, target);
        reply(&mut peer, Wire::Ok { request_id });
        wait.recv_timeout(WAIT).unwrap();
    });
    apply_list(&mut state);
    assert!(!state.sessions[0].uuid_released);
    assert!(row(&f.home, uuid).archived.is_none());

    fs::remove_file(f.home.join("run/anyoned.sock")).unwrap();
    disconnect.send(()).unwrap();
    second_peer.join().unwrap();
    apply_disconnect(&mut state);
    apply_list(&mut state);
    assert!(row(&f.home, uuid).archived.is_some());
    assert!(state.inventory.known);
    assert!(state.inventory.due.is_none());
    assert!(state.list_deadline().is_none());
}

fn replace_listener(home: &Path) -> UnixListener {
    let path = home.join("run/anyoned.sock");
    fs::remove_file(&path).unwrap();
    UnixListener::bind(path).unwrap()
}

#[test]
fn a_dormant_close_archives_when_the_daemon_socket_has_no_listener() {
    for unlink in [true, false] {
        let home = temp();
        let f = Fixture::new(home.path());
        f.warm();
        let uuid = insert_missing(&f.home, &f.project, "Dormant");
        let listener = bind(&f.home);
        let socket = f.home.join("run/anyoned.sock");
        let (disconnect, receive) = mpsc::channel();
        let old_peer = thread::spawn(move || {
            let mut peer = accepted(listener, protocol::VERSION, 0);
            empty_list(&mut peer);
            receive.recv_timeout(WAIT).unwrap();
            if unlink {
                fs::remove_file(socket).unwrap();
            }
        });
        let mut client = f.open();
        client.snapshot(|s| {
            s.daemon_alive_sessions_valid
                && session(s, uuid).is_some_and(|s| s.lifecycle == Lifecycle::Dormant)
        });
        disconnect.send(()).unwrap();
        old_peer.join().unwrap();
        client.wait(|event| matches!(event, Seen::DaemonDisconnected));
        let close = client.workspace.close_session(uuid).unwrap();
        assert_eq!(client.result(close).unwrap(), Outcome::Done);
        client.snapshot(|s| {
            s.history_revision == 1 && s.daemon_alive_sessions_valid && session(s, uuid).is_none()
        });
        assert!(row(&f.home, uuid).archived.is_some());
    }
}

#[test]
fn closing_attach_only_treats_unknown_session_as_released() {
    for code in [ErrorCode::NotRunning, ErrorCode::UnknownSession] {
        let home = temp();
        let f = Fixture::new(home.path());
        f.warm();
        let uuid = insert_missing(&f.home, &f.project, "Starting");
        let id = model::uuid_text(&uuid);
        let (mut store, _) = store::Store::open_at(&f.home).unwrap();
        let transcript = f.home.join("closing.jsonl");
        fs::write(&transcript, b"{}\n").unwrap();
        store
            .bind_vendor_session(id, Some(id), transcript.to_str())
            .unwrap();
        store.set_session_closing(id, true).unwrap();
        drop(store);
        let listener = bind(&f.home);
        let (allow, release) = mpsc::channel();
        let (seen, reply_sent) = mpsc::channel();
        let wire = thread::spawn(move || {
            let mut conn = accepted(listener, protocol::VERSION, 1);
            list(&mut conn, vec![mock_live(uuid, 0)]);
            let (request_id, target) = attachment(&mut conn);
            assert_eq!(target, uuid);
            reply(
                &mut conn,
                Wire::Error {
                    request_id,
                    code,
                    message: String::new(),
                },
            );
            if code == ErrorCode::NotRunning {
                list(&mut conn, vec![mock_live(uuid, 0)]);
                let Request::Close {
                    request_id,
                    uuid: target,
                } = request(&mut conn).unwrap()
                else {
                    panic!("the exhausted attachment must not block Close")
                };
                assert_eq!(target, uuid);
                reply(&mut conn, Wire::Ok { request_id });
                let Request::List { request_id } = request(&mut conn).unwrap() else {
                    panic!("only the closing inventory should be retried")
                };
                seen.send(()).unwrap();
                release.recv_timeout(WAIT).unwrap();
                reply(
                    &mut conn,
                    Wire::Sessions {
                        request_id,
                        sessions: vec![],
                    },
                );
            }
            assert!(
                request(&mut conn).is_none(),
                "close continued polling after release"
            );
        });
        let mut client = f.open();
        if code == ErrorCode::NotRunning {
            reply_sent.recv_timeout(WAIT).unwrap();
            assert!(row(&f.home, uuid).archived.is_none());
            allow.send(()).unwrap();
        }
        let (archived, ..) = client.snapshot(|s| s.has_archived_sessions && s.sessions.is_empty());
        assert_eq!(archived.history_revision, 1);
        drop(client);
        wire.join().unwrap();
    }
}

#[test]
fn ordinary_inventory_survives_the_last_close_resolving_by_attach_reply() {
    for fail_first_list in [false, true] {
        let home = temp();
        let f = Fixture::new(home.path());
        f.warm();
        let a = insert_missing(&f.home, &f.project, "Starting");
        let b = insert_missing(&f.home, &f.project, "Starting");
        let listener = bind(&f.home);
        let (attaching, first_attach) = mpsc::channel();
        let (disconnect, drop_peer) = mpsc::channel();
        let old_peer = thread::spawn(move || {
            let mut peer = accepted(listener, protocol::VERSION, 2);
            list(&mut peer, vec![mock_live(a, 0), mock_live(b, 0)]);
            let (_, uuid) = attachment(&mut peer);
            attaching.send(uuid).unwrap();
            drop_peer.recv_timeout(WAIT).unwrap();
        });
        let mut client = f.open();
        let other = first_attach.recv_timeout(WAIT).unwrap();
        let closing = if other == a { b } else { a };
        let listener = replace_listener(&f.home);
        let fixture_home = f.home.clone();
        let new_peer = thread::spawn(move || {
            let mut peer = accepted(listener, protocol::VERSION, 0);
            let (attach_id, uuid) = attachment(&mut peer);
            assert_eq!(uuid, closing);
            if fail_first_list {
                let Request::List { request_id } = request(&mut peer).unwrap() else {
                    panic!("expected List before releasing the pending Attach")
                };
                reply(
                    &mut peer,
                    Wire::Error {
                        request_id,
                        code: ErrorCode::System,
                        message: "fixture List failure".into(),
                    },
                );
            }
            reply(
                &mut peer,
                Wire::Error {
                    request_id: attach_id,
                    code: ErrorCode::UnknownSession,
                    message: String::new(),
                },
            );
            let Request::List { request_id } = request(&mut peer).unwrap() else {
                panic!("ordinary List was lost after the last close resolved")
            };
            eventually(|| row(&fixture_home, closing).archived.is_some());
            reply(
                &mut peer,
                Wire::Sessions {
                    request_id,
                    sessions: vec![Remote {
                        exit: Some(Exit::Code(19)),
                        group_alive: false,
                        ..mock_live(other, 0)
                    }],
                },
            );
            assert!(request(&mut peer).is_none());
        });
        let close = client.workspace.close_session(closing).unwrap();
        assert_eq!(client.result(close).unwrap(), Outcome::Done);
        disconnect.send(()).unwrap();
        old_peer.join().unwrap();
        client.wait(|event| matches!(event, Seen::DaemonDisconnected));
        let (snapshot, ..) = client.snapshot(|s| {
            s.history_revision == 1
                && session(s, closing).is_none()
                && session(s, other).is_some_and(|s| s.last_exit_code == Some(19))
        });
        assert!(snapshot.has_archived_sessions);
        drop(client);
        new_peer.join().unwrap();
    }
}

#[test]
fn repeated_stale_attach_errors_remain_bounded_across_inventory_refreshes() {
    let home = temp();
    let f = Fixture::new(home.path());
    let uuid = insert_missing(&f.home, &f.project, "Starting");
    let listener = bind(&f.home);
    let (listed, last_list) = mpsc::channel();
    let wire = thread::spawn(move || {
        let mut conn = accepted(listener, protocol::VERSION, 1);
        for _ in 0..3 {
            list(&mut conn, vec![mock_live(uuid, 0)]);
            let (request_id, target) = attachment(&mut conn);
            assert_eq!(target, uuid);
            reply(
                &mut conn,
                Wire::Error {
                    request_id,
                    code: ErrorCode::NotRunning,
                    message: String::new(),
                },
            );
        }
        list(&mut conn, vec![mock_live(uuid, 0)]);
        listed.send(()).unwrap();
        assert!(
            request(&mut conn).is_none(),
            "List rearmed an exhausted session"
        );
    });
    let mut client = f.open();
    last_list.recv_timeout(WAIT).unwrap();
    let fence = client.workspace.set_app_active(true).unwrap();
    assert_eq!(client.result(fence).unwrap(), Outcome::Done);
    client.workspace.runtime().io_barrier().unwrap();
    drop(client);
    wire.join().unwrap();
}

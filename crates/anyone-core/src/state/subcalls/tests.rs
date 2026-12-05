use super::*;
use crate::{
    io::test_support::{Embedded, eventually},
    observe::start_time,
};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    os::unix::{fs::PermissionsExt, process::CommandExt},
    process::{Child, Command, Stdio},
    sync::Mutex,
};

fn uuid() -> Uuid {
    io::new_uuid().unwrap()
}

fn fingerprint(pid: i32) -> Fingerprint {
    Fingerprint {
        pid,
        started_at: start_time(pid).unwrap().unwrap(),
    }
}

fn temp() -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix("ao")
        .tempdir_in("/tmp")
        .unwrap()
}

fn script(dir: &Path, name: &str, contents: &str) {
    let path = dir.join(name);
    fs::write(&path, contents).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
}

fn ready(dir: &Path, name: &str) -> i32 {
    let mut pid = None;
    eventually(|| {
        pid = fs::read_to_string(dir.join(name))
            .ok()
            .and_then(|s| s.trim().parse().ok());
        pid.is_some()
    });
    pid.unwrap()
}

fn append(path: &Path, bytes: &[u8]) {
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .unwrap()
        .write_all(bytes)
        .unwrap();
}

struct Group(Child);

impl Group {
    fn shell(dir: &Path, command: &str) -> Self {
        Self(
            Command::new("/bin/sh")
                .args(["-c", command])
                .current_dir(dir)
                .env_clear()
                .process_group(0)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
        )
    }

    fn root(&self) -> Fingerprint {
        fingerprint(self.0.id() as i32)
    }
}

impl Drop for Group {
    fn drop(&mut self) {
        // SAFETY: the fixture starts in its own group and never puts external
        // processes in it. Kill the group even when the shell exited first.
        unsafe { libc::kill(-(self.0.id() as i32), libc::SIGKILL) };
        let _ = self.0.wait();
    }
}

const FAKE: &str = r#"#!/bin/sh
printf '%s\n' "$$" > "$READY"
/bin/cat < /dev/null
while [ -e "$KEEP" ]; do /bin/sleep .03; done
"#;

#[test]
fn real_process_pipes_growth_log_exit_and_expiry() {
    let temp = temp();
    let dir = temp.path().canonicalize().unwrap();
    script(&dir, "codex", FAKE);
    for name in ["open.keep", "closed.keep", "closed.result"] {
        fs::write(dir.join(name), b"").unwrap();
    }
    let root = Group::shell(
        &dir,
        r#"
        /bin/sleep 100 | KEEP=open.keep READY=open.pid ./codex exec -m open -C sub -o open.result - > open.stdout 2> open.stderr &
        printf x | KEEP=closed.keep READY=closed.pid ./codex e --model=closed -o closed.result - > closed.stdout 2> closed.stderr &
        wait
    "#,
    );
    let open = ready(&dir, "open.pid");
    let closed = ready(&dir, "closed.pid");
    let session = uuid();
    let roots = HashMap::from([(session, Some(root.root()))]);
    let mut observer = Observer {
        retention: Retention {
            idle: Duration::from_millis(100),
            ended: Duration::from_millis(300),
        },
        ..Observer::default()
    };
    let start = Instant::now();
    let wall = model::now().unwrap();
    eventually(|| {
        observer.scan(&roots, start, wall);
        observer.calls.len() == 2
            && observer
                .calls
                .iter()
                .any(|c| c.process.pid == closed && c.fds.stdin == StdinKind::PipeClosed)
    });
    assert!(observer.scan(&roots, start + Duration::from_millis(110), wall + 110));
    let calls = observer.snapshots(start + Duration::from_millis(110));
    let waiting = calls.iter().find(|c| c.pid == open).unwrap();
    assert_eq!(waiting.session, session);
    assert_eq!(waiting.model.as_deref(), Some("open"));
    assert_eq!(waiting.cwd.as_deref(), dir.join("sub").to_str());
    assert_eq!(
        waiting.result_path.as_deref(),
        dir.join("open.result").to_str()
    );
    assert_eq!(waiting.stdin, StdinKind::PipeOpen);
    assert_eq!(waiting.warning, SubcallWarning::WaitingStdin);
    let quiet = calls.iter().find(|c| c.pid == closed).unwrap();
    assert_eq!(quiet.stdin, StdinKind::PipeClosed);
    assert_eq!(quiet.warning, SubcallWarning::None);

    append(&dir.join("open.stdout"), b"activity\n");
    observer.scan(&roots, start + Duration::from_millis(120), wall + 120);
    assert_eq!(
        observer
            .calls
            .iter()
            .find(|c| c.id == waiting.id)
            .unwrap()
            .warning,
        SubcallWarning::None
    );
    append(
        &dir.join("open.stderr"),
        b"\x1b[31mERROR: You've hit your usage li",
    );
    observer.scan(&roots, start + Duration::from_millis(230), wall + 230);
    assert_eq!(
        observer
            .calls
            .iter()
            .find(|c| c.id == waiting.id)
            .unwrap()
            .warning,
        SubcallWarning::None
    );
    append(&dir.join("open.stderr"), b"mit.\x1b[0m\r\n");
    observer.scan(&roots, start + Duration::from_millis(240), wall + 240);
    assert_eq!(
        observer
            .calls
            .iter()
            .find(|c| c.id == waiting.id)
            .unwrap()
            .warning,
        SubcallWarning::Log("ERROR: You've hit your usage limit.".into())
    );

    fs::remove_file(dir.join("closed.keep")).unwrap();
    eventually(|| start_time(closed).unwrap().is_none());
    let ended = start + Duration::from_millis(250);
    assert!(observer.scan(&roots, ended, wall + 250));
    let calls = observer.snapshots(ended);
    let exited = calls.iter().find(|c| c.id == quiet.id).unwrap();
    assert_eq!(exited.ended_at_ms, wall + 250);
    assert_eq!(exited.warning, SubcallWarning::NoFinalOutput);
    assert!(!observer.prune(ended + Duration::from_millis(299)));
    assert!(observer.prune(ended + Duration::from_millis(300)));
    assert_eq!(observer.calls.len(), 1);
}

#[test]
fn keeps_only_outer_call_after_parent_exits_and_rejects_stale_root() {
    let temp = temp();
    let dir = temp.path();
    script(
        dir,
        "codex",
        r#"#!/bin/sh
        if [ "$2" = outer ]; then
            ./codex exec inner &
            printf '%s\n' "$$" > outer.pid
            wait
        else
            printf '%s\n' "$$" > inner.pid
            while [ -e inner.keep ]; do /bin/sleep .03; done
        fi
    "#,
    );
    fs::write(dir.join("inner.keep"), b"").unwrap();
    let mut root = Group::shell(
        dir,
        r#"
        ./codex exec outer &
        until [ -e release-root ]; do /bin/sleep .01; done
    "#,
    );
    let outer = ready(dir, "outer.pid");
    let inner = ready(dir, "inner.pid");
    let session = uuid();
    let root_process = root.root();
    let now = Instant::now();
    let wall = model::now().unwrap();
    let mut observer = Observer::default();
    let stale = Fingerprint {
        started_at: root_process.started_at - 1,
        ..root_process
    };
    assert!(!observer.scan(&HashMap::from([(session, Some(stale))]), now, wall));

    let roots = HashMap::from([(session, Some(root_process))]);
    assert!(observer.scan(&roots, now, wall));
    assert_eq!(observer.calls.len(), 1);
    assert_eq!(observer.calls[0].process.pid, outer);
    assert_ne!(observer.calls[0].process.pid, inner);
    let id = observer.calls[0].id;

    fs::write(dir.join("release-root"), b"").unwrap();
    assert!(root.0.wait().unwrap().success());
    eventually(|| {
        ProcessTable::read()
            .unwrap()
            .processes
            .get(&outer)
            .is_some_and(|p| p.parent == 1)
    });
    observer.scan(
        &HashMap::from([(session, None)]),
        Instant::now(),
        model::now().unwrap(),
    );
    assert_eq!(observer.calls.len(), 1);
    assert_eq!(observer.calls[0].session, session);
    assert_eq!(observer.calls[0].id, id);
    assert!(observer.calls[0].ended.is_none());
}

#[test]
fn attributes_a_new_launchd_adoptee_by_exact_marker() {
    let temp = temp();
    let dir = temp.path();
    // Native shell copy gives the fixture the eligible kernel name "codex".
    // It interprets the local file "exec", keeping a Codex-shaped argv.
    let executable = dir.join("codex");
    fs::copy("/bin/bash", &executable).unwrap();
    let signed = Command::new("/usr/bin/codesign")
        .args(["--force", "--sign", "-"])
        .arg(executable)
        .output()
        .unwrap();
    assert!(signed.status.success(), "{:?}", signed.stderr);
    script(dir, "exec", FAKE);
    fs::write(dir.join("orphan.keep"), b"").unwrap();
    let session = uuid();
    let marker = model::uuid_text(&session);
    let mut root = Group::shell(
        dir,
        &format!(
            r#"
        ANYONE_SESSION_ID={marker} READY=orphan.pid KEEP=orphan.keep ./codex exec -m orphan > orphan.log &
        until [ -s orphan.pid ]; do /bin/sleep .01; done
    "#
        ),
    );
    let pid = ready(dir, "orphan.pid");
    assert!(root.0.wait().unwrap().success());
    eventually(|| {
        ProcessTable::read()
            .unwrap()
            .processes
            .get(&pid)
            .is_some_and(|p| p.parent == 1)
    });
    let table = ProcessTable::read().unwrap();
    assert!(table.processes[&pid].orphan_candidate);
    let mut observer = Observer::default();
    let now = Instant::now();
    let wall = model::now().unwrap();
    assert!(!observer.scan(&HashMap::from([(uuid(), None)]), now, wall));
    assert!(observer.scan(&HashMap::from([(session, None)]), now, wall));
    assert_eq!(observer.calls.len(), 1);
    let call = &observer.calls[0];
    assert_eq!(call.fds.stdin, StdinKind::DevNull);
    assert_eq!(call.details.model.as_deref(), Some("orphan"));
    assert_eq!(call.session, session);
    assert_eq!(call.process.pid, pid);
}

#[test]
fn cpu_window_and_publication_are_independent() {
    let now = Instant::now();
    let idle = Duration::from_secs(45);
    let mut c = Call::new(
        1,
        uuid(),
        fingerprint(std::process::id() as i32),
        Details {
            agent: AgentKind::Codex,
            model: None,
            effort: None,
            cwd: None,
            output: None,
        },
        now,
    );
    assert!(!c.sample_cpu(now, idle, Some(10)));
    assert_eq!(c.snapshot(now + Duration::from_secs(4)).cpu_ns, 0);
    assert_eq!(c.snapshot(now + Duration::from_secs(5)).cpu_ns, 10);
    assert!(!c.sample_cpu(now + idle, idle, Some(200_000_010)));
    assert!(c.sample_cpu(now + idle * 2, idle, Some(400_000_009)));
    assert!(!c.sample_cpu(now + idle * 2, idle, None));
}

#[test]
fn capacity_prefers_live_calls_and_evicts_the_earliest_end() {
    let mut observer = Observer::default();
    let session = uuid();
    let start = Instant::now();
    let add = |observer: &mut Observer, pid| {
        assert!(observer.insert(
            session,
            Fingerprint {
                pid,
                started_at: 1_000_000
            },
            Details {
                agent: AgentKind::Codex,
                model: None,
                effort: None,
                cwd: None,
                output: None
            },
            start,
            1000,
        ));
    };
    for i in 1..=MAX_PER_SESSION {
        add(&mut observer, -(i as i32));
    }
    add(&mut observer, -100);
    assert_eq!(observer.calls.len(), MAX_PER_SESSION);
    assert_eq!(observer.overflow()[&session], 1);
    assert!(observer.live());
    observer.calls[0].ended = Some((start + Duration::from_secs(2), 3000));
    observer.calls[1].ended = Some((start + Duration::from_secs(1), 2000));
    observer
        .follow(Some((2, SubcallStream::Stdout)), start)
        .unwrap();
    add(&mut observer, -101);
    observer.check_follow();
    assert_eq!(observer.calls.len(), MAX_PER_SESSION);
    assert!(observer.calls.iter().any(|c| c.id == 1));
    assert!(observer.calls.iter().all(|c| c.id != 2));
    assert_eq!(observer.calls.last().unwrap().id, 9);
    assert!(observer.following.is_none());
    observer.remove_session(session);
    assert!(!observer.live());
    assert!(observer.calls.is_empty() && observer.overflow().is_empty());
}

#[test]
fn tail_resets_appends_rotates_and_stops() {
    let temp = temp();
    let log = temp.path().join("log");
    let mut data = vec![b'x'; logs::TAIL_LIMIT];
    data.extend_from_slice(b"\nlast\x1b[2K\r\x07\tline\n");
    fs::write(&log, data).unwrap();
    let session = uuid();
    let now = Instant::now();
    let mut observer = Observer::default();
    let call = Call::new(
        1,
        session,
        fingerprint(std::process::id() as i32),
        Details {
            agent: AgentKind::Codex,
            model: None,
            effort: None,
            cwd: None,
            output: Some(log.clone()),
        },
        now,
    );
    observer.calls.push(call);
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = events.clone();
    let capture = move |event: Event<'_>| {
        if let Event::SubcallLog(SubcallLog {
            id,
            stream,
            reset,
            text,
        }) = event
        {
            sink.lock()
                .unwrap()
                .push((id, stream, reset, text.to_owned()));
        }
    };

    observer
        .follow(Some((1, SubcallStream::Result)), now)
        .unwrap();
    observer.tick_follow(now, &capture);
    append(&log, b"\xf0\x9f");
    observer.tick_follow(now + SCAN_INTERVAL, &capture);
    append(&log, b"\xa6\x80\xff\n\x1b]clipboard");
    observer.tick_follow(now + SCAN_INTERVAL * 2, &capture);
    append(&log, b"hidden\x1b\\visible\n");
    observer.tick_follow(now + SCAN_INTERVAL * 3, &capture);
    fs::write(&log, b"truncated\n").unwrap();
    observer.tick_follow(now + SCAN_INTERVAL * 4, &capture);
    fs::write(
        temp.path().join("new"),
        b"replacement with a different inode\n",
    )
    .unwrap();
    fs::rename(temp.path().join("new"), &log).unwrap();
    observer.tick_follow(now + SCAN_INTERVAL * 5, &capture);
    observer.follow(None, now).unwrap();
    append(&log, b"ignored");
    observer.tick_follow(now + SCAN_INTERVAL * 6, &capture);
    assert_eq!(
        events.lock().unwrap().as_slice(),
        [
            (1, SubcallStream::Result, true, "last\tline\n".into()),
            (1, SubcallStream::Result, false, "🦀\u{fffd}\n".into()),
            (1, SubcallStream::Result, false, "visible\n".into()),
            (1, SubcallStream::Result, true, "truncated\n".into()),
            (
                1,
                SubcallStream::Result,
                true,
                "replacement with a different inode\n".into()
            ),
        ]
    );
    observer
        .follow(Some((1, SubcallStream::Result)), now)
        .unwrap();
    observer.calls[0].ended = Some((now, 1));
    assert!(observer.prune(now + observer.retention.ended));
    assert!(observer.following.is_none());
}

#[test]
fn ready_workspace_has_zero_periodic_scans_with_fifteen_sessions() {
    let daemon = Embedded::new();
    let home = daemon.home.path();
    let (mut db, _) = store::Store::open_at(home).unwrap();
    let rows = db.load().unwrap();
    let runtime = Arc::new(daemon.runtime(Box::new(|_, _| {})));
    let mut state = State::new(
        db,
        rows,
        runtime,
        Arc::default(),
        home.into(),
        Arc::new(|_| {}),
    );
    let path = home.to_str().unwrap();
    let project = state
        .store
        .insert_project(&store::ProjectFields {
            key: path.into(),
            name: "fixture".into(),
            root_path: path.into(),
            git_common_dir: None,
            sort_order: 0,
            created_at: 0,
        })
        .unwrap();
    let profile = state
        .profiles
        .iter()
        .find(|p| p.fields.agent_kind == "codex")
        .unwrap()
        .id;
    let now = model::now().unwrap();
    for _ in 0..15 {
        let id = uuid();
        let row = state
            .store
            .insert_session(&store::NewSession {
                id: model::uuid_text(&id),
                project_id: project,
                cwd: path,
                launch: store::SessionLaunch::Profile(profile),
                status: store::SessionStatus {
                    state: "Ready",
                    unread: false,
                    last_active_at: now,
                },
                created_at: now,
            })
            .unwrap();
        state.sessions.push(model::Session::new(id, row));
    }
    let start = Instant::now();
    state.subcalls.reconciled();
    state.tick_subcalls(start);
    assert_eq!(state.subcalls.scans, 1, "mandatory startup scan");
    state.subcalls.scans = 0;
    for i in 0..60 {
        let now = start + SCAN_INTERVAL * i;
        assert_eq!(state.subcall_deadline(now), None);
        state.tick_subcalls(now);
    }
    assert_eq!(state.subcalls.scans, 0);
    let report = |state, kind| io::StatusChange {
        status: ProgramStatus {
            state,
            kind,
            progress: -1,
            app: "codex".into(),
            message: String::new(),
        },
        at: start + SCAN_INTERVAL,
        has_user_input: false,
    };
    state
        .apply_statuses(
            0,
            &Summary {
                status_changes: vec![report(1, 0)],
                ..Summary::default()
            },
        )
        .unwrap();
    state.tick_subcalls(start + SCAN_INTERVAL);
    assert_eq!(state.subcalls.scans, 1);
    assert_eq!(
        state.subcall_deadline(start + SCAN_INTERVAL),
        Some(start + SCAN_INTERVAL * 2)
    );
    state
        .apply_statuses(
            0,
            &Summary {
                status_changes: vec![report(2, 0)],
                ..Summary::default()
            },
        )
        .unwrap();
    state.tick_subcalls(start + SCAN_INTERVAL);
    assert_eq!(state.subcalls.scans, 2);
    assert_eq!(state.subcall_deadline(start + SCAN_INTERVAL), None);
    // A short round's Running and Ready may be delivered in the same summary.
    state
        .apply_statuses(
            0,
            &Summary {
                status_changes: vec![report(1, 0), report(2, 0)],
                ..Summary::default()
            },
        )
        .unwrap();
    state.tick_subcalls(start + SCAN_INTERVAL);
    assert_eq!(state.subcalls.scans, 3);
    assert_eq!(state.subcall_deadline(start + SCAN_INTERVAL), None);
}

#[test]
#[ignore = "samples the local Darwin process table with optional idle process fixtures"]
fn scan_latency() {
    let temp = temp();
    let dir = temp.path();
    let keep = dir.join("keep");
    fs::write(&keep, b"").unwrap();
    script(dir, "codex", FAKE);

    let mut children = Vec::new();
    let mut roots = HashMap::new();
    for n in 0..6 {
        let root = if n < 3 {
            Group::shell(
                dir,
                &format!(
                    "KEEP=keep READY={n}.pid ./codex exec -m sol -o {n}.result > {n}.log 2>&1 & wait"
                ),
            )
        } else {
            Group::shell(dir, "exec /bin/sleep 60")
        };
        roots.insert(uuid(), Some(root.root()));
        children.push(root);
    }
    for n in 0..3 {
        ready(dir, &format!("{n}.pid"));
    }
    let ambient = ProcessTable::read().unwrap().listed;
    if std::env::var_os("ANYONE_SCAN_BENCH_1000").is_some() {
        for _ in ambient..1000 {
            children.push(Group(
                Command::new("/bin/sleep")
                    .arg("60")
                    .env_clear()
                    .process_group(0)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                    .unwrap(),
            ));
        }
    }
    let processes_before = ProcessTable::read().unwrap().listed;
    let mut observer = Observer::default();
    let measure = |observer: &mut Observer| {
        let wall = model::now().unwrap();
        let started = Instant::now();
        observer.scan(&roots, started, wall);
        started.elapsed().as_micros()
    };
    for _ in 0..8 {
        measure(&mut observer);
    }
    assert_eq!(observer.calls.len(), 3);
    let mut times = Vec::new();
    for i in 0..101 {
        // Clear only tracking state periodically to sample discovery too.
        if i % 10 == 0 {
            observer = Observer::default();
        }
        times.push(measure(&mut observer));
        assert_eq!(observer.calls.len(), 3);
        std::thread::sleep(Duration::from_millis(5));
    }
    times.sort_unstable();
    let processes_after = ProcessTable::read().unwrap().listed;
    eprintln!(
        "scan latency: {processes_before}–{processes_after} PIDs ({ambient} ambient), 6 roots, 3 calls, n={}, P50={} us, P95={} us, max={} us",
        times.len(),
        times[50],
        times[95],
        times[100]
    );
}

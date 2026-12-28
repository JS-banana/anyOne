use super::*;
use crate::{
    agents::VendorSession,
    io,
    state::{Event, Runtime, Summary, commands},
    store,
    test_support::append,
    vt::ProgramStatus,
};
use anyoned::protocol::Exit;
use std::{
    fs::OpenOptions,
    io::{BufWriter, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    sync::{Arc, Mutex},
    time::SystemTime,
};

struct Fixture {
    temp: tempfile::TempDir,
    home: PathBuf,
    events: Arc<Mutex<Vec<String>>>,
}

impl Fixture {
    fn new() -> Self {
        let temp = crate::test_support::temp();
        let home = temp.path().join("home");
        Self {
            temp,
            home,
            events: Arc::default(),
        }
    }

    fn state(&self) -> State {
        let (mut store, _) = store::Store::open_at(&self.home).unwrap();
        let rows = store.load().unwrap();
        let runtime =
            Arc::new(Runtime::start(Box::new(|_, _| {}), None, Some(self.home.clone())).unwrap());
        let events = self.events.clone();
        State::new(
            store,
            rows,
            runtime,
            Arc::default(),
            self.home.clone(),
            Arc::new(move |event| {
                let text = match event {
                    Event::Warning(error) => format!("{error:?}"),
                    Event::Snapshot(snapshot) => format!("{snapshot:?}"),
                    Event::Notification { note, .. } => format!("{note:?}"),
                    Event::SubcallLog(log) => log.text.to_owned(),
                    _ => return,
                };
                events.lock().unwrap().push(text);
            }),
        )
    }

    fn create(&self, lifecycle: Lifecycle, profile: i64) -> State {
        let mut state = self.state();
        let project =
            crate::test_support::project(&mut state.store, self.temp.path(), "fixture", "fixture");
        let uuid = crate::test_support::uuid();
        let row = commands::insert_session(
            &mut state.store,
            uuid,
            project,
            self.temp.path(),
            store::SessionLaunch::Profile(profile),
            lifecycle,
            None,
        )
        .unwrap();
        state.sessions.push(Session::new(uuid, row));
        state
    }

    fn path(&self, name: &str) -> PathBuf {
        self.temp.path().join(name)
    }
}

fn bind(state: &mut State, path: &Path) -> Instant {
    state
        .bind_vendor(
            0,
            VendorSession {
                id: "fixture".into(),
                transcript_path: Some(path.to_owned()),
            },
        )
        .unwrap();
    Instant::now()
}

fn claude(id: &str, output: u64) -> String {
    format!(
        r#"{{"type":"assistant","message":{{"id":"{id}","model":"opus","usage":{{"input_tokens":7,"cache_read_input_tokens":3,"output_tokens":{output}}}}}}}
"#
    )
}

fn output(state: &State, path: &Path) -> u64 {
    state.sessions[0].transcripts.files[path.to_str().unwrap()]
        .usage
        .tokens
        .output
}

fn reads(state: &State, path: &Path) -> usize {
    state.sessions[0].transcripts.files[path.to_str().unwrap()].reads
}

fn status(state: &mut State, code: u32, kind: u32) {
    program_status(state, code, kind, false);
}

fn program_status(state: &mut State, code: u32, kind: u32, replay_baseline: bool) {
    state
        .apply_statuses(
            0,
            &Summary {
                status_changes: vec![io::StatusChange {
                    status: ProgramStatus {
                        state: code,
                        kind,
                        progress: -1,
                        app: "claude".into(),
                        message: String::new(),
                    },
                    at: Instant::now(),
                    has_user_input: false,
                }],
                replay_baseline,
                ..Summary::default()
            },
        )
        .unwrap();
}

#[test]
fn polls_only_active_sessions_and_flushes_running_to_ready_waiting_and_exit() {
    let fixture = Fixture::new();
    let mut state = fixture.create(Lifecycle::Ready, 1);
    state.sessions[0].row.title = Some("Existing title".into());
    let path = fixture.path("main.jsonl");
    append(&path, claude("first", 200));
    let start = bind(&mut state, &path);
    assert!(state.tick_transcripts(start) > 0);
    assert_eq!(reads(&state, &path), 1);
    append(&path, claude("second", 300));
    assert_eq!(state.transcript_deadline(start + SAVE_INTERVAL), None);
    assert_eq!(state.tick_transcripts(start + SAVE_INTERVAL), 0);
    assert_eq!(reads(&state, &path) - 1, 0);

    status(&mut state, 1, 0);
    let due = state.transcript_deadline(Instant::now()).unwrap();
    assert_eq!(state.tick_transcripts(due - Duration::from_millis(1)), 0);
    assert!(state.tick_transcripts(due) > 0);
    assert_eq!(reads(&state, &path), 2);
    assert_eq!(output(&state, &path), 500);
    append(&path, claude("waiting", 400));
    status(&mut state, 3, 1);
    assert!(state.tick_transcripts(due + Duration::from_millis(1)) > 0);
    assert_eq!(output(&state, &path), 900);
    let id = state.sessions[0].row.id.clone();
    assert_eq!(
        state.store.load().unwrap().transcripts[&id][path.to_str().unwrap()]
            .tokens
            .output,
        900
    );

    append(&path, claude("while-waiting", 500));
    assert!(state.tick_transcripts(due + POLL + Duration::from_millis(1)) > 0);
    assert_eq!(output(&state, &path), 1400);
    status(&mut state, 1, 0);
    append(&path, claude("ready", 600));
    status(&mut state, 2, 0);
    assert!(state.tick_transcripts(due + POLL + Duration::from_millis(2)) > 0);
    assert_eq!(output(&state, &path), 2000);
    assert_eq!(
        state.store.load().unwrap().transcripts[&id][path.to_str().unwrap()]
            .tokens
            .output,
        2000
    );

    status(&mut state, 1, 0);
    append(&path, claude("final", 700));
    state.exited(0, Exit::Code(0)).unwrap();
    assert!(state.tick_transcripts(due + POLL + Duration::from_millis(3)) > 0);
    assert_eq!(output(&state, &path), 2700);
    assert_eq!(
        state.store.load().unwrap().transcripts[&id][path.to_str().unwrap()]
            .tokens
            .output,
        2700
    );
    let before = reads(&state, &path);
    assert_eq!(state.tick_transcripts(due + SAVE_INTERVAL), 0);
    assert_eq!(reads(&state, &path), before);
}

#[test]
fn running_saves_at_most_every_thirty_seconds_and_resumes_between_claude_blocks() {
    let fixture = Fixture::new();
    let mut state = fixture.create(Lifecycle::Running, 1);
    let path = fixture.path("main.jsonl");
    let first = claude("same-message", 200);
    append(&path, &first);
    let start = bind(&mut state, &path);
    state.tick_transcripts(start);
    let id = state.sessions[0].row.id.clone();
    state.tick_transcripts(start + SAVE_INTERVAL - Duration::from_millis(1));
    assert!(!state.store.load().unwrap().transcripts.contains_key(&id));
    state.tick_transcripts(start + SAVE_INTERVAL);
    let mut stored = state.store.load().unwrap();
    let file = stored
        .transcripts
        .remove(&id)
        .unwrap()
        .remove(path.to_str().unwrap())
        .unwrap();
    assert_eq!(file.position.offset, first.len() as u64);
    assert_eq!(file.tokens.output, 200);
    assert_eq!(file.dedupe_key.as_deref(), Some("same-message"));
    assert_eq!(stored.sessions[0].observed_model.as_deref(), Some("opus"));
    assert_eq!(stored.sessions[0].context_tokens, Some(10));
    state
        .store
        .set_session_title(&id, Some("Existing title"), false)
        .unwrap();
    drop(state);

    append(&path, &first);
    append(&path, claude("next-message", 300));
    let mut state = fixture.state();
    let hydrated = Instant::now();
    assert_eq!(
        state.tick_transcripts(hydrated) as usize,
        fs::metadata(&path).unwrap().len() as usize - first.len()
    );
    assert_eq!(output(&state, &path), 500);
    assert_eq!(
        state.sessions[0].transcripts.files[path.to_str().unwrap()]
            .usage
            .rate(),
        0.0
    );
}

#[test]
fn discovers_claude_subagents_at_ten_seconds_and_rebinding_retires_old_files() {
    let fixture = Fixture::new();
    let mut state = fixture.create(Lifecycle::Running, 1);
    let path = fixture.path("main.jsonl");
    let dir = fixture.path("main/subagents");
    fs::create_dir_all(&dir).unwrap();
    let sub = dir.join("agent-first.jsonl");
    append(&sub, claude("sub1", 250));
    append(&path, claude("main1", 500));
    let start = bind(&mut state, &path);
    state.tick_transcripts(start);
    assert_eq!(output(&state, &sub), 250);
    assert_eq!(state.sessions[0].row.context_tokens, Some(10));
    let other = dir.join("agent-later.jsonl");
    append(&other, claude("sub2", 100));
    append(&dir.join("agent-ignore.meta.json"), claude("ignored", 9000));
    for i in 1..5 {
        state.tick_transcripts(start + POLL * i);
    }
    assert_eq!(state.sessions[0].transcripts.lists, 1);
    assert!(
        !state.sessions[0]
            .transcripts
            .files
            .contains_key(other.to_str().unwrap())
    );
    state.tick_transcripts(start + LIST_INTERVAL);
    assert_eq!(state.sessions[0].transcripts.lists, 2);
    assert_eq!(output(&state, &other), 100);
    assert_eq!(state.sessions[0].transcripts.files.len(), 3);

    let new = fixture.path("new.jsonl");
    append(&new, claude("new", 900));
    bind(&mut state, &new);
    let future = start + LIST_INTERVAL + POLL;
    state.tick_transcripts(future);
    let old_reads = [
        reads(&state, &path),
        reads(&state, &sub),
        reads(&state, &other),
    ];
    append(&sub, claude("retired-sub", 9000));
    append(&path, claude("retired-main", 9000));
    state.tick_transcripts(future + POLL);
    assert_eq!(
        [
            reads(&state, &path),
            reads(&state, &sub),
            reads(&state, &other)
        ],
        old_reads
    );
    assert_eq!(
        [
            output(&state, &path),
            output(&state, &sub),
            output(&state, &other),
            output(&state, &new)
        ],
        [500, 250, 100, 900]
    );
}

#[test]
fn missing_files_keep_usage_and_replacement_or_truncation_recounts_only_that_file() {
    let fixture = Fixture::new();
    let mut state = fixture.create(Lifecycle::Running, 1);
    let main = fixture.path("main.jsonl");
    append(&main, claude("one", 800));
    append(&main, claude("two", 1000));
    let start = bind(&mut state, &main);
    state.tick_transcripts(start);
    let rotated = fixture.path("main.jsonl.zst");
    fs::rename(&main, rotated).unwrap();
    assert_eq!(state.tick_transcripts(start + POLL), 0);
    assert_eq!(output(&state, &main), 1800);
    append(&main, claude("one", 400));
    append(&main, claude("three", 200));
    state.tick_transcripts(start + POLL * 2);
    assert_eq!(output(&state, &main), 600);
    fs::write(&main, claude("one", 300)).unwrap();
    state.tick_transcripts(start + POLL * 3);
    assert_eq!(output(&state, &main), 300);
}

#[test]
fn pi_restores_last_dedupe_key_and_ignores_claude_subdirectories() {
    let fixture = Fixture::new();
    let mut state = fixture.create(Lifecycle::Ready, 4);
    let path = fixture.path("pi.jsonl");
    let a = b"{\"type\":\"message\",\"message\":{\"role\":\"assistant\",\"responseId\":\"a\",\"usage\":{\"output\":200}}}\n";
    let b = b"{\"type\":\"message\",\"message\":{\"role\":\"assistant\",\"responseId\":\"b\",\"usage\":{\"output\":700}}}\n";
    append(&path, a);
    append(&path, b);
    let start = bind(&mut state, &path);
    state.tick_transcripts(start);
    assert_eq!(output(&state, &path), 900);
    assert_eq!(state.sessions[0].transcripts.lists, 0);
    drop(state);
    append(&path, b);
    let mut state = fixture.state();
    state.tick_transcripts(Instant::now());
    assert_eq!(output(&state, &path), 900);
}

fn write_tap(home: &Path, id: &str, json: &str, mtime: u64) -> PathBuf {
    let dir = home.join("run/tap");
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)
        .unwrap();
    let path = dir.join(format!("{id}.json"));
    let scratch = dir.join(".fixture");
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&scratch)
        .unwrap();
    file.write_all(json.as_bytes()).unwrap();
    file.set_times(
        fs::FileTimes::new().set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(mtime)),
    )
    .unwrap();
    fs::rename(scratch, &path).unwrap();
    path
}

fn quota_snapshot(state: &mut State) -> crate::state::WorkspaceSnapshot {
    let captured = Arc::new(Mutex::new(None));
    let slot = captured.clone();
    let events = std::mem::replace(
        &mut state.events,
        Arc::new(move |event| {
            if let Event::Snapshot(snapshot) = event {
                *slot.lock().unwrap() = Some(snapshot.clone());
            }
        }),
    );
    state.push_snapshot();
    state.events = events;
    captured.lock().unwrap().take().unwrap()
}

#[test]
fn claude_rejects_a_tap_for_another_bound_conversation() {
    let fixture = Fixture::new();
    let mut state = fixture.create(Lifecycle::Running, 1);
    let id = state.sessions[0].row.id.clone();
    let vendor = crate::state::model::uuid_text(&crate::test_support::uuid()).to_owned();
    state
        .bind_vendor(
            0,
            VendorSession {
                id: vendor.clone(),
                transcript_path: None,
            },
        )
        .unwrap();
    state.sessions[0].row.vendor_data_dir = Some(fixture.path("config"));
    state.sessions[0].row.dispatched_at = Some(1_000_000);
    let deliver = |state: &mut State, session: Option<&str>, at: u64, used: u64| {
        let payload = serde_json::json!({
            "v": 1, "kind": "claude", "at_ms": at, "session_id": session,
            "model": { "id": format!("model-{used}") }, "cost": {"total_cost_usd":used},
            "rate_limits": {"five_hour": {"used_percentage":used}},
        });
        write_tap(&fixture.home, &id, &payload.to_string(), at);
        state.read_session_tap(0);
    };
    deliver(&mut state, Some(&vendor), 999, 91);
    assert!(state.quotas.is_empty());
    // The enclosing workspace UUID names the delivery file. A resumed
    // conversation's vendor ID can differ and must match the payload.
    deliver(&mut state, Some(&id), 3000, 98);
    assert!(state.quotas.is_empty());
    assert_eq!(state.sessions[0].row.tap_observed_at, None);
    deliver(&mut state, Some(&vendor), 2000, 17);
    deliver(&mut state, Some(&id), 4000, 99);
    let snapshot = quota_snapshot(&mut state);
    assert_eq!(snapshot.quotas.len(), 1);
    assert_eq!(snapshot.quotas[0].used_percent, 17.0);
    assert_eq!(
        snapshot.sessions[0].observed_model.as_deref(),
        Some("model-17")
    );
    assert_eq!(snapshot.sessions[0].cost_usd, Some(17.0));
    // Older status lines omit the optional session_id.
    deliver(&mut state, None, 5000, 23);
    assert_eq!(quota_snapshot(&mut state).quotas[0].used_percent, 23.0);
}

#[test]
fn agy_fresh_dispatch_neither_adopts_a_tap_id_nor_reuses_the_old_configuration() {
    let fixture = Fixture::new();
    let mut state = fixture.create(Lifecycle::Ready, 3);
    let id = state.sessions[0].row.id.clone();
    let old = fixture.path("previous/agy");
    let new = fixture.path("current/agy");
    state
        .bind_vendor(
            0,
            VendorSession {
                id: "previous-conversation".into(),
                transcript_path: None,
            },
        )
        .unwrap();
    state.sessions[0].row.vendor_data_dir = Some(old);
    write_tap(
        &fixture.home,
        &id,
        r#"{"v":1,"kind":"agy","at_ms":100,"model":"gemini-old","quota":{"gemini-5h":{"remaining_fraction":0.25}}}"#,
        1,
    );
    state.read_session_tap(0);
    let previous = quota_snapshot(&mut state).sessions[0].quota_account_id;
    state.store.begin_recovery(&id, 200, true).unwrap();
    state
        .store
        .record_dispatch(&id, 300_000, Some(&new))
        .unwrap();
    let row = &mut state.sessions[0].row;
    row.dispatched_at = Some(300_000);
    row.vendor_data_dir = Some(new);
    row.reset_vendor_on_spawn = true;
    state.mark_spawned(0, std::process::id() as i32).unwrap();
    // The old delivery still exists under the same workspace UUID.
    state.read_session_tap(0);
    let snapshot = quota_snapshot(&mut state);
    let current = snapshot.sessions[0].quota_account_id;
    assert_ne!(current, previous);
    assert!(current != 0 && previous != 0);
    assert_eq!(snapshot.quotas.len(), 1);
    assert_eq!(snapshot.quotas[0].account_id, previous);
    assert_eq!(snapshot.sessions[0].observed_model, None);
    write_tap(
        &fixture.home,
        &id,
        r#"{"v":1,"kind":"agy","at_ms":400,"session_id":"cli-session","model":"gemini-current","quota":{"gemini-5h":{"remaining_fraction":0.75}}}"#,
        2,
    );
    state.read_session_tap(0);
    assert_eq!(state.sessions[0].row.vendor_session_id, None);
    let snapshot = quota_snapshot(&mut state);
    assert_eq!(snapshot.quotas.len(), 2);
    let quota = snapshot
        .quotas
        .iter()
        .find(|q| q.account_id == current)
        .unwrap();
    assert_eq!(quota.used_percent, 25.0);
}

#[test]
fn missing_configuration_is_not_a_shared_quota_identity_for_an_adopted_session() {
    let fixture = Fixture::new();
    let mut state = fixture.create(Lifecycle::Ready, 1);
    let other = crate::test_support::uuid();
    let adopted = commands::insert_session(
        &mut state.store,
        other,
        state.sessions[0].row.project_id,
        fixture.temp.path(),
        store::SessionLaunch::WithoutProfile {
            agent_kind: "claude",
            launch: &state.sessions[0].row.launch,
        },
        Lifecycle::Running,
        Some((333, 2000)),
    )
    .unwrap();
    assert!(adopted.adopted && adopted.vendor_data_dir.is_none());
    state.sessions.push(Session::new(other, adopted));
    write_tap(
        &fixture.home,
        &state.sessions[0].row.id,
        r#"{"v":1,"kind":"claude","at_ms":1200,"rate_limits":{"five_hour":{"used_percentage":99}}}"#,
        1,
    );
    state.read_session_tap(0);
    let snapshot = quota_snapshot(&mut state);
    assert_eq!(snapshot.sessions.len(), 2);
    assert!(snapshot.sessions.iter().all(|s| s.quota_account_id == 0));
    assert_eq!(snapshot.quotas.len(), 1);
    assert_eq!(snapshot.quotas[0].account_id, 0);
}

#[test]
fn three_sessions_share_quota_only_within_one_provider_directory_and_pool() {
    let fixture = Fixture::new();
    let mut state = fixture.create(Lifecycle::Ready, 1);
    let project = state.sessions[0].row.project_id;
    for profile in [1, 1, 1, 3, 2, 4] {
        let uuid = crate::test_support::uuid();
        let row = commands::insert_session(
            &mut state.store,
            uuid,
            project,
            fixture.temp.path(),
            store::SessionLaunch::Profile(profile),
            Lifecycle::Ready,
            None,
        )
        .unwrap();
        state.sessions.push(Session::new(uuid, row));
    }
    let shared = fixture.path("one/private-config");
    let other = fixture.path("two/private-config");
    for (index, session) in state.sessions.iter_mut().enumerate() {
        let dir = if index == 3 { &other } else { &shared };
        state
            .store
            .record_dispatch(&session.row.id, 1000, Some(dir))
            .unwrap();
        session.row.vendor_data_dir = Some(dir.clone());
        session.row.dispatched_at = Some(1000);
    }
    fs::create_dir_all(fixture.home.join("run")).unwrap();
    for (index, at, five, seven) in [
        (0, 100, 14, None),
        (1, 300, 95, None),
        (2, 200, 98, Some(22)),
        (3, 400, 0, None),
    ] {
        state.seed_vendor_id(index).unwrap();
        let id = &state.sessions[index].row.id;
        let data = serde_json::json!({
            "session_id": id, "rate_limits": {
                "five_hour": { "used_percentage": five },
                "seven_day": { "used_percentage": seven }
            }
        });
        tap::deliver_stdin(&fixture.home, id, false, data.to_string().as_bytes(), at);
        state.read_session_tap(index);
    }
    tap::deliver_stdin(
        &fixture.home, &state.sessions[4].row.id, true,
        br#"{"quota":{"gemini-5h":{"remaining_fraction":0.5},"3p-5h":{"remaining_fraction":0.25}}}"#,
        500,
    );
    state.read_session_tap(4);
    let rollout = fixture.path("rollout.jsonl");
    append(&rollout, br#"{"type":"event_msg","timestamp":"2026-12-05T00:00:00Z","payload":{"type":"token_count","rate_limits":{"limit_id":"codex","primary":{"used_percent":27,"window_minutes":300}}}}
{"type":"event_msg","timestamp":"2026-12-05T00:00:01Z","payload":{"type":"token_count","rate_limits":{"limit_id":"codex_spark","primary":{"used_percent":99,"window_minutes":300}}}}
"#);
    state
        .bind_vendor(
            5,
            VendorSession {
                id: "fixture".into(),
                transcript_path: Some(rollout),
            },
        )
        .unwrap();
    let now = Instant::now();
    state.tick_transcripts(now);
    // An older pending write may arrive after a newer session's transaction.
    for index in [1, 2, 0, 3, 4, 5] {
        state.save_transcript(index, now).unwrap();
    }
    assert_eq!(state.store.load().unwrap().quotas, state.quotas);
    let snapshot = quota_snapshot(&mut state);
    let ids: Vec<_> = snapshot
        .sessions
        .iter()
        .map(|s| s.quota_account_id)
        .collect();
    assert_eq!(ids[0..3], [ids[0]; 3]);
    assert_eq!(ids[6], 0); // pi has no equivalent subscription source.
    let distinct = [ids[0], ids[3], ids[4], ids[5]]
        .into_iter()
        .collect::<std::collections::HashSet<_>>();
    assert_eq!(distinct.len(), 4);
    assert!(!distinct.contains(&0));
    assert_eq!(snapshot.quotas.len(), 6);
    for (index, window, used) in [
        (0, "5h", 95.),
        (0, "7d", 22.),
        (3, "5h", 0.),
        (4, "5h", 50.),
        (4, "3p-5h", 75.),
        (5, "5h", 27.),
    ] {
        let value = snapshot
            .quotas
            .iter()
            .find(|q| q.account_id == ids[index] && q.window == window)
            .unwrap();
        assert_eq!(value.agent_kind, snapshot.sessions[index].agent_kind);
        assert_eq!(value.used_percent, used);
        assert_eq!(value.resets_at_ms, None);
    }
    assert!(!format!("{snapshot:?}").contains("private-config"));
}

#[test]
fn documented_statusline_stdin_shapes_reach_snapshot_fields() {
    let samples = [
        (1, br#"{"session_id":"fixture","model":{"id":"claude-opus","display_name":"Opus"},"effort":{"level":"high"},"cost":{"total_cost_usd":0.25},"rate_limits":{"seven_day":{"used_percentage":40.5,"resets_at":false}}}"#.as_slice(), "claude-opus", "high", Some(0.25), 40.5),
        (3, br#"{"session_id":"fixture","model":{"id":"Gemini 4 Argon (Medium)","display_name":"Gemini","effort":"medium"},"quota":{"gemini-weekly":{"remaining_fraction":0.75,"reset_time":"2026-07-06T07:50:32Z","reset_in_seconds":560580}},"email":"private@example.com","cost":{"total_usd":0.4213}}"#.as_slice(), "Gemini 4 Argon (Medium)", "medium", None, 25.0),
    ];
    for (profile, stdin, model, effort, cost, used) in samples {
        let fixture = Fixture::new();
        let mut state = fixture.create(Lifecycle::Ready, profile);
        let id = state.sessions[0].row.id.clone();
        let snapshot = Arc::new(Mutex::new(None));
        let output = snapshot.clone();
        state.events = Arc::new(move |event| {
            if let Event::Snapshot(snapshot) = event {
                *output.lock().unwrap() = Some(snapshot.clone());
            }
        });
        fs::create_dir_all(fixture.home.join("run")).unwrap();
        tap::deliver_stdin(&fixture.home, &id, profile == 3, stdin, 10);
        let now = Instant::now();
        state.transcript_activity_changed(0, true, now);
        state.tick_transcripts(now);
        state.push_snapshot();
        let snapshot = snapshot.lock().unwrap();
        let snapshot = snapshot.as_ref().unwrap();
        let session = &snapshot.sessions[0];
        assert_eq!(session.observed_model.as_deref(), Some(model));
        assert_eq!(session.observed_effort.as_deref(), Some(effort));
        assert_eq!(session.cost_usd, cost);
        assert_eq!(snapshot.quotas.len(), 1);
        assert_eq!(snapshot.quotas[0].window, "7d");
        assert_eq!(snapshot.quotas[0].used_percent, used);
        assert_eq!(
            snapshot.quotas[0].resets_at_ms,
            (profile == 3).then_some(1_783_324_232_000)
        );
    }
}

#[test]
fn agy_pools_share_an_account_but_never_overwrite_each_other() {
    let fixture = Fixture::new();
    let mut state = fixture.create(Lifecycle::Ready, 3);
    let row = &mut state.sessions[0].row;
    row.vendor_data_dir = Some(fixture.path("agy-private"));
    let id = row.id.clone();
    let snapshot = Arc::new(Mutex::new(None));
    let output = snapshot.clone();
    state.events = Arc::new(move |event| {
        if let Event::Snapshot(snapshot) = event {
            *output.lock().unwrap() = Some(snapshot.clone());
        }
    });
    fs::create_dir_all(fixture.home.join("run")).unwrap();
    let data = br#"{"model":{"id":"gemini-4-neon-high"},"quota":{
        "gemini-5h":{"remaining_fraction":0.75},
        "gemini-weekly":{"remaining_fraction":0.5},
        "3p-5h":{"remaining_fraction":0},
        "3p-weekly":{"remaining_fraction":1,"reset_time":"2026-07-06T07:50:32Z"}
    }}"#;
    tap::deliver_stdin(&fixture.home, &id, true, data, 10);
    let now = Instant::now();
    state.transcript_activity_changed(0, true, now);
    state.tick_transcripts(now);
    state.push_snapshot();
    let guard = snapshot.lock().unwrap();
    let snapshot = guard.as_ref().unwrap();
    let account = snapshot.sessions[0].quota_account_id;
    assert_ne!(account, 0);
    assert_eq!(snapshot.quotas.len(), 4);
    for (name, used) in [("5h", 25.0), ("7d", 50.0), ("3p-5h", 100.0), ("3p-7d", 0.0)] {
        let row = snapshot.quotas.iter().find(|q| q.window == name).unwrap();
        assert_eq!((&*row.agent_kind, row.account_id), ("agy", account));
        assert_eq!(row.used_percent, used);
        assert_eq!(row.observed_at_ms, 10);
        assert_eq!(
            row.resets_at_ms,
            (name == "3p-7d").then_some(1_783_324_232_000)
        );
    }
    assert_eq!(state.quotas, state.store.load().unwrap().quotas);
}

#[test]
fn disabled_agy_window_stays_hidden_across_restart_and_late_reports() {
    let fixture = Fixture::new();
    let mut state = fixture.create(Lifecycle::Ready, 3);
    let id = state.sessions[0].row.id.clone();
    let report = |state: &mut State, at: u64, quota: serde_json::Value| {
        let data = serde_json::json!({"v":1, "kind":"agy", "at_ms":at, "quota":quota});
        write_tap(&fixture.home, &id, &data.to_string(), at);
        let now = Instant::now();
        state.transcript_activity_changed(0, true, now);
        state.tick_transcripts(now);
    };
    let visible = |state: &mut State| {
        let captured = Arc::new(Mutex::new(Vec::new()));
        let output = captured.clone();
        state.events = Arc::new(move |event| {
            if let Event::Snapshot(snapshot) = event {
                *output.lock().unwrap() = snapshot
                    .quotas
                    .iter()
                    .map(|row| (row.window, row.used_percent))
                    .collect();
            }
        });
        state.push_snapshot();
        captured.lock().unwrap().clone()
    };
    let old = serde_json::json!({"3p-weekly":{"remaining_fraction":0.1}});
    report(&mut state, 10, old.clone());
    report(
        &mut state,
        20,
        serde_json::json!({"gemini-5h":{"remaining_fraction":0.75}}),
    );
    assert_eq!(visible(&mut state), [("5h", 25.0), ("3p-7d", 90.0)]);
    report(
        &mut state,
        30,
        serde_json::json!({"3p-weekly":{"disabled":true,"remaining_fraction":0.1}}),
    );
    assert_eq!(visible(&mut state), [("5h", 25.0)]);
    drop(state);
    let mut state = fixture.state();
    assert_eq!(visible(&mut state), [("5h", 25.0)]);
    report(&mut state, 25, old);
    assert_eq!(visible(&mut state), [("5h", 25.0)]);
    report(
        &mut state,
        40,
        serde_json::json!({"3p-weekly":{"remaining_fraction":1}}),
    );
    assert_eq!(visible(&mut state), [("5h", 25.0), ("3p-7d", 0.0)]);
}

fn timed_response(path: &Path, id: &str, model: &str, start: u8, end: u8, output: u64) {
    append(
        path,
        format!(
            r#"{{"type":"api-request","id":"{id}","timestamp":"1970-01-01T00:00:{start:02}Z"}}
{{"type":"assistant","requestRef":"{id}","timestamp":"1970-01-01T00:00:{end:02}Z","message":{{"id":"{id}","model":"{model}","usage":{{"output_tokens":{output}}}}}}}
"#
        ),
    );
}

#[test]
fn newer_tap_invalidates_speed_even_if_older_transcript_bytes_arrive_later() {
    let fixture = Fixture::new();
    let mut state = fixture.create(Lifecycle::Running, 1);
    let id = state.sessions[0].row.id.clone();
    let path = fixture.path("primary.jsonl");
    let captured = Arc::new(Mutex::new(None));
    let output = captured.clone();
    state.events = Arc::new(move |event| {
        if let Event::Snapshot(snapshot) = event {
            *output.lock().unwrap() = snapshot.sessions.first().cloned();
        }
    });
    let check = |state: &mut State, model: &str, speed: f64, total: u64| {
        state.push_snapshot();
        let row = captured.lock().unwrap().take().unwrap();
        assert_eq!(row.observed_model.as_deref(), Some(model));
        assert_eq!(row.tokens_output, total);
        assert_eq!(row.output_tokens_per_second, speed);
    };
    let tap = |state: &mut State, model: &str, at: u64| {
        write_tap(
            &fixture.home,
            &id,
            &format!(r#"{{"v":1,"kind":"claude","at_ms":{at},"model":{{"id":"{model}"}}}}"#),
            at,
        );
        state.read_session_tap(0);
    };
    timed_response(&path, "first", "a", 1, 5, 400);
    let start = bind(&mut state, &path);
    state.tick_transcripts(start);
    check(&mut state, "a", 100.0, 400);
    tap(&mut state, "b", 4000);
    check(&mut state, "a", 100.0, 400);
    tap(&mut state, "b", 7000);
    check(&mut state, "b", 0.0, 400);
    timed_response(&path, "late", "a", 4, 6, 300);
    state.tick_transcripts(start + POLL);
    check(&mut state, "b", 0.0, 700);
    tap(&mut state, "a", 8000);
    check(&mut state, "a", 0.0, 700);
    // This old A response arrived after both switches, in the same
    // scan as a valid A response. Keep its tokens, not its duration.
    timed_response(&path, "late-after-return", "a", 4, 6, 300);
    timed_response(&path, "fresh", "a", 8, 10, 600);
    state.tick_transcripts(start + POLL * 2);
    check(&mut state, "a", 300.0, 1600);
    tap(&mut state, "b", 10_000);
    check(&mut state, "b", 0.0, 1600);
    timed_response(&path, "changed", "b", 11, 16, 500);
    state.tick_transcripts(start + POLL * 3);
    check(&mut state, "b", 100.0, 2100);
}

#[test]
fn switching_transcripts_of_the_same_model_keeps_totals_but_never_revives_old_speed() {
    let fixture = Fixture::new();
    let mut state = fixture.create(Lifecycle::Running, 1);
    let first = fixture.path("first.jsonl");
    let next = fixture.path("second.jsonl");
    timed_response(&first, "old", "opus", 1, 5, 400);
    timed_response(&next, "new", "opus", 6, 8, 600);
    for (path, speed, total) in [
        (&first, 100.0, 400),
        (&next, 300.0, 1000),
        (&first, 0.0, 1000),
    ] {
        let now = bind(&mut state, path);
        assert_eq!(state.sessions[0].transcripts.rate(path.to_str()), 0.0);
        state.tick_transcripts(now);
        assert_eq!(state.sessions[0].transcripts.rate(path.to_str()), speed);
        assert_eq!(state.sessions[0].token_totals().output, total);
    }
    let now = Instant::now();
    timed_response(&first, "resumed", "opus", 9, 11, 800);
    state.tick_transcripts(now + POLL);
    assert_eq!(state.sessions[0].transcripts.rate(first.to_str()), 400.0);
    fs::rename(&first, fixture.path("retired.jsonl")).unwrap();
    timed_response(&first, "rotation", "opus", 12, 14, 199);
    state.tick_transcripts(now + POLL * 2);
    assert_eq!(state.sessions[0].transcripts.rate(first.to_str()), 0.0);
    assert_eq!(state.sessions[0].token_totals().output, 799);
}

#[test]
fn snapshot_model_uses_newest_observation_and_tap_model_change_clears_effort() {
    let fixture = Fixture::new();
    let mut state = fixture.create(Lifecycle::Ready, 1);
    let id = state.sessions[0].row.id.clone();
    let path = fixture.path("models.jsonl");
    let snapshot = |state: &mut State| {
        let captured = Arc::new(Mutex::new(None));
        let output = captured.clone();
        state.events = Arc::new(move |event| {
            if let Event::Snapshot(snapshot) = event {
                let session = &snapshot.sessions[0];
                *output.lock().unwrap() = Some((
                    session.observed_model.clone(),
                    session.observed_effort.clone(),
                ));
            }
        });
        state.push_snapshot();
        captured.lock().unwrap().take().unwrap()
    };
    let line = |model: &str, timestamp: &str| {
        format!(
            "{}\n",
            serde_json::json!({
                "type": "assistant", "timestamp": timestamp,
                "message": {"id": model, "model": model},
            })
        )
    };
    append(&path, line("older-transcript", "1970-01-01T00:00:01Z"));
    write_tap(
        &fixture.home,
        &id,
        r#"{"v":1,"kind":"claude","at_ms":2000,"model":{"id":"first-tap"},"effort":"high"}"#,
        1,
    );
    let start = bind(&mut state, &path);
    state.tick_transcripts(start);
    assert_eq!(
        snapshot(&mut state),
        (Some("first-tap".into()), Some("high".into()))
    );
    drop(state);

    write_tap(
        &fixture.home,
        &id,
        r#"{"v":1,"kind":"claude","at_ms":3000,"model":{"id":"second-tap"}}"#,
        2,
    );
    let mut state = fixture.state();
    state.tick_transcripts(Instant::now());
    assert_eq!(snapshot(&mut state), (Some("second-tap".into()), None));
    assert_eq!(
        state.store.load().unwrap().sessions[0].observed_effort,
        None
    );

    append(&path, line("newer-transcript", "1970-01-01T00:00:04Z"));
    let now = Instant::now();
    state.transcript_activity_changed(0, true, now);
    state.tick_transcripts(now);
    assert_eq!(
        snapshot(&mut state),
        (Some("newer-transcript".into()), None)
    );
    drop(state);

    write_tap(
        &fixture.home,
        &id,
        r#"{"v":1,"kind":"claude","at_ms":5000,"cost":{"total_cost_usd":0.5}}"#,
        3,
    );
    let mut state = fixture.state();
    state.tick_transcripts(Instant::now());
    assert_eq!(
        snapshot(&mut state),
        (Some("newer-transcript".into()), None)
    );
    let stored = &state.store.load().unwrap().sessions[0];
    assert_eq!(stored.tap_model_at_ms, Some(3000));
    assert_eq!(stored.observed_model_at_ms, Some(4000));
}

#[test]
fn tap_uses_state_boundaries_and_polls_only_while_active_even_without_a_transcript() {
    use crate::store::quotas::Window;
    let fixture = Fixture::new();
    let mut state = fixture.create(Lifecycle::Ready, 1);
    let id = state.sessions[0].row.id.clone();
    let other_id = "d712c4e0-46f8-466f-adb3-e77777777777";
    let orphan = write_tap(
        &fixture.home,
        other_id,
        r#"{"v":1,"kind":"claude","at_ms":800,"cost":{"total_cost_usd":99}}"#,
        1,
    );
    let first = r#"{"v":1,"kind":"claude","at_ms":100,"cost":{"total_cost_usd":1.25},"effort":{"level":"high"},"rate_limits":{"five_hour":{"used_percentage":20,"resets_at":1700000000},"seven_day":{"used_percentage":201}}}"#;
    let path = write_tap(&fixture.home, &id, first, 1);
    let start = Instant::now();
    state.tick_transcripts(start);
    assert_eq!(state.sessions[0].transcripts.tap.probes, 0);
    assert!(state.transcript_deadline(start).is_none());
    assert!(state.quotas.is_empty());

    state.sessions[0].row.state = Lifecycle::Running.as_str().into();
    state.transcript_activity_changed(0, false, start);
    state.tick_transcripts(start);
    assert_eq!(state.sessions[0].transcripts.tap.reads, 1);
    assert_eq!(state.sessions[0].row.cost_usd, Some(1.25));
    assert_eq!(
        state.sessions[0].row.observed_effort.as_deref(),
        Some("high")
    );
    assert_eq!(state.quotas.len(), 1); // Invalid percentages must not enter the account cache.
    let (key, quota) = state.quotas.first_key_value().unwrap();
    assert_eq!(key.window, Window::FiveHours);
    assert_eq!(key.account, "");
    assert_eq!(quota.resets_at_ms, Some(1_700_000_000_000));

    let changed = r#"{"v":1,"kind":"claude","at_ms":200,"cost":{"total_cost_usd":2}}"#;
    write_tap(&fixture.home, &id, changed, 1);
    state.tick_transcripts(start + POLL);
    assert_eq!(state.sessions[0].transcripts.tap.probes, 2);
    assert_eq!(state.sessions[0].transcripts.tap.reads, 1);
    assert_eq!(state.sessions[0].row.cost_usd, Some(1.25));

    for (i, bad) in [
        "{broken",
        r#"{"v":9,"kind":"claude","at_ms":300}"#,
        r#"{"v":1,"kind":"claude","at_ms":300,"cost":{"total_cost_usd":"bad"}}"#,
        r#"{"v":1,"kind":"agy","at_ms":300}"#,
    ]
    .into_iter()
    .enumerate()
    {
        write_tap(&fixture.home, &id, bad, i as u64 + 2);
        state.tick_transcripts(start + POLL * (i as u32 + 2));
        assert_eq!(state.sessions[0].row.cost_usd, Some(1.25));
    }
    write_tap(&fixture.home, &id, changed, 9);
    state.tick_transcripts(start + POLL * 6);
    assert_eq!(state.sessions[0].row.cost_usd, Some(2.0));
    assert_eq!(state.store.load().unwrap().sessions[0].cost_usd, Some(1.25));
    state.sessions[0].row.state = Lifecycle::Ready.as_str().into();
    state.transcript_activity_changed(0, true, start + POLL * 7);
    state.tick_transcripts(start + POLL * 7);
    assert_eq!(state.store.load().unwrap().sessions[0].cost_usd, Some(2.0));
    state.tick_transcripts(start + POLL * 8);
    assert!(state.transcript_deadline(start + SAVE_INTERVAL).is_none());
    drop(state);

    write_tap(
        &fixture.home,
        &id,
        r#"{"v":1,"kind":"claude","at_ms":400,"cost":{"total_cost_usd":3}}"#,
        10,
    );
    let mut state = fixture.state();
    assert!(path.exists());
    assert!(!orphan.exists());
    state.tick_transcripts(Instant::now());
    assert_eq!(state.sessions[0].row.cost_usd, Some(3.0));
    let probes = state.sessions[0].transcripts.tap.probes;
    state.tick_transcripts(Instant::now() + SAVE_INTERVAL);
    assert_eq!(state.sessions[0].transcripts.tap.probes, probes);
    let uuid = state.sessions[0].uuid;
    state.listed(Ok(vec![]));
    state.command(1, crate::state::Action::CloseSession(uuid));
    assert!(!path.exists());
    assert!(state.sessions.is_empty());
}

#[test]
fn late_tap_after_ready_or_waiting_gets_one_follow_up_then_no_more_probes() {
    for lifecycle in [
        Lifecycle::Ready,
        Lifecycle::WaitingInput(crate::state::WaitingKind::Permission),
    ] {
        let fixture = Fixture::new();
        let mut state = fixture.create(Lifecycle::Running, 1);
        let id = state.sessions[0].row.id.clone();
        let snapshot = Arc::new(Mutex::new(None));
        let output = snapshot.clone();
        state.events = Arc::new(move |event| {
            if let Event::Snapshot(snapshot) = event {
                *output.lock().unwrap() = Some(snapshot.clone());
            }
        });

        let path = fixture.path("waiting.jsonl");
        if lifecycle != Lifecycle::Ready {
            append(&path, claude("first", 20));
            let now = bind(&mut state, &path);
            state.tick_transcripts(now);
        }
        let now = Instant::now();
        state.sessions[0].row.state = lifecycle.as_str().into();
        state.transcript_activity_changed(0, true, now);
        state.tick_transcripts(now);
        let before = state.sessions[0].transcripts.tap.probes;
        assert_eq!(state.sessions[0].row.cost_usd, None);
        write_tap(
            &fixture.home,
            &id,
            r#"{"v":1,"kind":"claude","at_ms":800,"cost":{"total_cost_usd":4},"rate_limits":{"five_hour":{"used_percentage":33}}}"#,
            1,
        );
        state.tick_transcripts(now + POLL - Duration::from_millis(1));
        assert_eq!(state.sessions[0].transcripts.tap.probes, before);
        state.tick_transcripts(now + POLL);
        assert_eq!(state.sessions[0].transcripts.tap.probes, before + 1);
        assert!(state.push.pending);
        state.push_snapshot();
        let snapshots = snapshot.lock().unwrap();
        let snapshot = snapshots.as_ref().unwrap();
        assert_eq!(snapshot.sessions[0].cost_usd, Some(4.0));
        assert_eq!(snapshot.quotas[0].used_percent, 33.0);
        assert_eq!(state.store.load().unwrap().sessions[0].cost_usd, Some(4.0));
        for elapsed in [POLL * 2, POLL * 3, SAVE_INTERVAL] {
            state.tick_transcripts(now + elapsed);
        }
        assert_eq!(state.sessions[0].transcripts.tap.probes, before + 1);
        if lifecycle == Lifecycle::Ready {
            assert!(state.transcript_deadline(now + SAVE_INTERVAL).is_none());
        }
    }
}

#[test]
fn tap_over_sixteen_kib_is_ignored_before_reading() {
    let fixture = Fixture::new();
    let mut state = fixture.create(Lifecycle::Running, 1);
    let id = state.sessions[0].row.id.clone();
    let body = r#"{"v":1,"kind":"claude","at_ms":800,"cost":{"total_cost_usd":4}}"#;
    let at_limit = format!("{body}{}", " ".repeat(16 * 1024 - body.len()));
    write_tap(&fixture.home, &id, &format!("{at_limit} "), 1);
    let now = Instant::now();
    state.transcript_activity_changed(0, false, now);
    assert_eq!(state.sessions[0].transcripts.tap.reads, 0);
    assert_eq!(state.sessions[0].row.cost_usd, None);
    write_tap(&fixture.home, &id, &at_limit, 2);
    state.tick_transcripts(now + POLL);
    assert_eq!(state.sessions[0].transcripts.tap.reads, 1);
    assert_eq!(state.sessions[0].row.cost_usd, Some(4.0));
}

#[test]
fn startup_removes_only_old_tap_temporary_files() {
    let fixture = Fixture::new();
    let state = fixture.create(Lifecycle::Ready, 1);
    let id = &state.sessions[0].row.id;
    let file = write_tap(
        &fixture.home,
        id,
        r#"{"v":1,"kind":"claude","at_ms":800}"#,
        1,
    );
    let folder = file.parent().unwrap();
    let old = folder.join(format!(".{id}.123.tmp"));
    let fresh = folder.join(format!(".{id}.456.tmp"));
    let unrelated = folder.join(format!(".{id}.test.tmp"));
    let past = fs::FileTimes::new().set_modified(SystemTime::now() - Duration::from_secs(61));
    for path in [&old, &unrelated] {
        fs::File::create(path).unwrap().set_times(past).unwrap();
    }
    fs::write(&fresh, b"in progress").unwrap();
    drop(state);
    let _state = fixture.state();
    assert!(!old.exists());
    assert!(fresh.exists() && unrelated.exists() && file.exists());
}

#[test]
fn confirmed_fresh_recovery_clears_tap_values_but_keeps_account_quota() {
    let fixture = Fixture::new();
    let mut state = fixture.create(Lifecycle::Ready, 1);
    let id = state.sessions[0].row.id.clone();
    write_tap(
        &fixture.home,
        &id,
        r#"{"v":1,"kind":"claude","at_ms":100,"model":{"id":"opus"},"effort":"high","cost":{"total_cost_usd":4},"rate_limits":{"five_hour":{"used_percentage":33}}}"#,
        1,
    );
    let start = Instant::now();
    state.transcript_activity_changed(0, true, start);
    state.tick_transcripts(start);
    let quota = state.quotas.clone();
    assert_eq!(
        state.store.load().unwrap().sessions[0].tap_observed_at,
        Some(100)
    );

    state.store.begin_recovery(&id, 110, false).unwrap();
    state.mark_spawned(0, std::process::id() as i32).unwrap();
    let resumed = state.store.load().unwrap();
    assert_eq!(resumed.sessions[0].cost_usd, Some(4.0));
    assert_eq!(resumed.sessions[0].observed_effort.as_deref(), Some("high"));
    assert_eq!(resumed.sessions[0].tap_observed_at, Some(100));

    state.store.begin_recovery(&id, 300, true).unwrap();
    state.store.record_dispatch(&id, 300_000, None).unwrap();
    state.sessions[0].row.reset_vendor_on_spawn = true;
    state.sessions[0].row.dispatched_at = Some(300_000);
    assert_eq!(state.store.load().unwrap().sessions[0].cost_usd, Some(4.0));
    state.mark_spawned(0, std::process::id() as i32).unwrap();
    state.read_session_tap(0);

    let after = state.store.load().unwrap();
    for row in [&after.sessions[0], &state.sessions[0].row] {
        assert_eq!(row.cost_usd, None);
        assert_eq!(row.observed_effort, None);
        assert_eq!(row.tap_observed_at, None);
        assert_eq!(row.tap_model, None);
        assert_eq!(row.tap_model_at_ms, None);
    }
    assert_eq!(state.quotas, quota);
    assert_eq!(after.quotas, quota);
}

#[test]
fn confirmed_fresh_pi_recovery_does_not_reuse_old_cursor_costs() {
    let fixture = Fixture::new();
    let mut state = fixture.create(Lifecycle::Ready, 4);
    let old = fixture.path("pi-old.jsonl");
    append(&old, b"{\"type\":\"message\",\"message\":{\"role\":\"assistant\",\"responseId\":\"a\",\"usage\":{\"output\":200,\"cost\":{\"total\":0.25}}}}\n");
    let now = bind(&mut state, &old);
    state.tick_transcripts(now);
    let id = state.sessions[0].row.id.clone();
    let saved = state.store.load().unwrap();
    assert_eq!(saved.sessions[0].cost_usd, Some(0.25));
    let offset = saved.transcripts[&id][old.to_str().unwrap()]
        .position
        .offset;
    state.store.begin_recovery(&id, 300, true).unwrap();
    state.sessions[0].row.reset_vendor_on_spawn = true;
    state.mark_spawned(0, std::process::id() as i32).unwrap();
    assert_eq!(state.sessions[0].row.cost_usd, None);
    let saved = state.store.load().unwrap();
    let cursor = &saved.transcripts[&id][old.to_str().unwrap()];
    assert_eq!(cursor.cost_usd, None);
    assert_eq!(cursor.position.offset, offset);

    drop(state);
    let mut state = fixture.state();
    let new = fixture.path("pi-new.jsonl");
    append(&new, b"{\"type\":\"message\",\"message\":{\"role\":\"assistant\",\"responseId\":\"b\",\"usage\":{\"output\":500,\"cost\":{\"total\":0.5}}}}\n");
    let now = bind(&mut state, &new);
    state.tick_transcripts(now);
    assert_eq!(state.sessions[0].row.cost_usd, Some(0.5));
}

#[test]
fn agy_quota_uses_its_vendor_directory_and_keeps_newer_windows() {
    use crate::store::quotas::Window;
    let fixture = Fixture::new();
    let mut state = fixture.create(Lifecycle::Ready, 3);
    let row = &mut state.sessions[0].row;
    row.vendor_data_dir = Some(fixture.path("agy.account"));
    let id = row.id.clone();
    let base = Instant::now();
    write_tap(
        &fixture.home,
        &id,
        r#"{"v":1,"kind":"agy","at_ms":99,"quota":{"gemini-5h":{"remaining_fraction":0.75,"reset_time":"2026-12-06T00:00:00Z"},"gemini-weekly":{"remaining_fraction":0.5,"reset_time":null}}}"#,
        1,
    );
    state.transcript_activity_changed(0, true, base);
    state.tick_transcripts(base);
    let (five, seven) = state
        .quotas
        .iter()
        .next()
        .zip(state.quotas.iter().last())
        .unwrap();
    assert_eq!(five.0.window, Window::FiveHours);
    assert_eq!(
        five.0.account,
        fixture.path("agy.account").to_str().unwrap()
    );
    assert_eq!(five.1.used_percent, Some(25.0));
    assert_eq!(five.1.resets_at_ms, Some(1_796_515_200_000));
    assert_eq!(seven.1.used_percent, Some(50.0));
    assert_eq!(seven.1.resets_at_ms, None);
    for (n, at) in [(1, 90), (2, 99), (3, 100)] {
        write_tap(
            &fixture.home,
            &id,
            &format!(
                r#"{{"v":1,"kind":"agy","at_ms":{at},"quota":{{"gemini-5h":{{"remaining_fraction":0.5}}}}}}"#
            ),
            n + 1,
        );
        let now = base + Duration::from_secs(n);
        state.transcript_activity_changed(0, true, now);
        state.tick_transcripts(now);
        let expected = if n == 3 { 50.0 } else { 25.0 };
        assert_eq!(
            state.quotas.first_key_value().unwrap().1.used_percent,
            Some(expected)
        );
    }
    assert_eq!(state.quotas, state.store.load().unwrap().quotas);
    assert_eq!(state.sessions[0].row.cost_usd, None);
}

#[test]
fn quota_snapshot_ids_stay_stable_when_another_vendor_directory_appears() {
    use crate::store::quotas::{Key, Observation, Window};
    let fixture = Fixture::new();
    let mut state = fixture.create(Lifecycle::Ready, 2);
    let snapshots = Arc::new(Mutex::new(Vec::new()));
    let events = snapshots.clone();
    state.events = Arc::new(move |event| {
        if let Event::Snapshot(snapshot) = event {
            events.lock().unwrap().push(snapshot.clone());
        }
    });
    let first_account = fixture.path("z-private-vendor-path");
    let first = Key {
        agent_kind: "codex".into(),
        account: first_account.to_str().unwrap().into(),
        window: Window::SevenDays,
    };
    let observation = Observation {
        used_percent: Some(1.0),
        resets_at_ms: None,
        observed_at_ms: 10,
    };
    state.sessions[0].row.vendor_data_dir = Some(first_account);
    state.quotas.insert(first.clone(), observation);
    state.push_snapshot();

    let other_account = fixture.path("a-private-vendor-path");
    state.sessions[0].row.vendor_data_dir = Some(other_account.clone());
    state.quotas.insert(
        Key {
            account: other_account.to_str().unwrap().into(),
            window: Window::FiveHours,
            ..first
        },
        observation,
    );
    state.push_snapshot();
    let snapshots = snapshots.lock().unwrap();
    let first_id = snapshots[0].sessions[0].quota_account_id;
    let other_id = snapshots[1].sessions[0].quota_account_id;
    assert_ne!(first_id, 0);
    assert_ne!(first_id, other_id);
    assert_eq!(snapshots[0].quotas[0].account_id, first_id);
    assert_eq!(snapshots[1].quotas[0].account_id, other_id);
    assert_eq!(snapshots[1].quotas[1].account_id, first_id);
    assert!(!format!("{snapshots:?}").contains("private-vendor-path"));
}

#[test]
fn pi_costs_rebuild_v7_cursor_then_accumulate_across_files_without_replay() {
    let fixture = Fixture::new();
    let mut state = fixture.create(Lifecycle::Ready, 4);
    let path = fixture.path("pi.jsonl");
    let a = b"{\"type\":\"message\",\"message\":{\"role\":\"assistant\",\"responseId\":\"a\",\"usage\":{\"output\":200,\"cost\":{\"total\":0.25}}}}\n";
    let b = b"{\"type\":\"message\",\"message\":{\"role\":\"assistant\",\"responseId\":\"b\",\"usage\":{\"output\":700,\"cost\":{\"total\":0.5}}}}\n";
    append(&path, a);
    let start = bind(&mut state, &path);
    state.tick_transcripts(start);
    assert_eq!(state.sessions[0].row.cost_usd, Some(0.25));
    drop(state);
    {
        let db = rusqlite::Connection::open(fixture.home.join("anyone.db")).unwrap();
        db.execute_batch("UPDATE transcript_cursors SET cost_scanned = 0, cost_usd = NULL; UPDATE sessions SET cost_usd = NULL;").unwrap();
    }
    append(&path, b);
    let mut state = fixture.state();
    assert_eq!(state.sessions[0].token_totals().output, 200);
    state.tick_transcripts(Instant::now());
    assert_eq!(state.sessions[0].token_totals().output, 900);
    assert_eq!(state.sessions[0].row.cost_usd, Some(0.75));
    let second = fixture.path("pi-second.jsonl");
    append(&second, b);
    let start = bind(&mut state, &second);
    state.tick_transcripts(start);
    assert_eq!(state.sessions[0].row.cost_usd, Some(1.25));
    drop(state);

    append(&second, b);
    let mut state = fixture.state();
    state.tick_transcripts(Instant::now());
    assert_eq!(state.sessions[0].row.cost_usd, Some(1.25));
    let rows = state.store.load().unwrap();
    assert_eq!(rows.sessions[0].cost_usd, Some(1.25));
    let files = &rows.transcripts[&rows.sessions[0].id];
    assert_eq!(files[path.to_str().unwrap()].cost_usd, Some(0.75));
    assert_eq!(files[second.to_str().unwrap()].cost_usd, Some(0.5));
}

#[test]
#[ignore = "wall-clock budget benchmark, run isolated"]
fn binding_fifty_mib_codex_and_six_due_sessions_stays_within_twenty_ms() {
    let fixture = Fixture::new();
    let mut state = fixture.create(Lifecycle::Ready, 2);
    let project = state.sessions[0].row.project_id;
    let mut paths = Vec::new();
    let mut expected_bytes = 0;
    let line_start = r#"{"type":"response_item","timestamp":"2026-12-05T00:00:00Z","payload":{"type":"function_call_output","output":""#;
    let line_end = "\"}}\n";
    let body = "x".repeat(16 * 1024 - line_start.len() - line_end.len());
    let last = b"{\"type\":\"event_msg\",\"payload\":{\"type\":\"token_count\",\"info\":{\"last_token_usage\":{\"output_tokens\":550},\"total_token_usage\":{\"output_tokens\":550}}}}\n";
    for index in 0..7 {
        if index > 0 {
            let uuid = crate::test_support::uuid();
            let row = commands::insert_session(
                &mut state.store,
                uuid,
                project,
                fixture.temp.path(),
                store::SessionLaunch::Profile(2),
                Lifecycle::Ready,
                None,
            )
            .unwrap();
            state.sessions.push(Session::new(uuid, row));
        }
        let path = fixture.path(&format!("rollout-{index}.jsonl"));
        let mut writer = BufWriter::new(fs::File::create(&path).unwrap());
        let blocks = if index == 0 { 3200 } else { 32 };
        for _ in 0..blocks {
            write!(writer, "{line_start}{body}{line_end}").unwrap();
        }
        writer.write_all(last).unwrap();
        writer.flush().unwrap();
        let size = fs::metadata(&path).unwrap().len();
        expected_bytes += size + size.min(4 * 1024 * 1024);
        paths.push(path);
    }

    let binding = Instant::now();
    for (index, path) in paths.into_iter().enumerate() {
        state
            .bind_vendor(
                index,
                VendorSession {
                    id: format!("fixture-{index}"),
                    transcript_path: Some(path),
                },
            )
            .unwrap();
    }
    let bind_time = binding.elapsed();
    assert!(
        state
            .sessions
            .iter()
            .all(|s| s.row.title.is_none() && !s.title_scan.is_finished())
    );
    let mut now = Instant::now();
    assert!(state.sessions.iter().all(|s| {
        s.transcripts
            .pass
            .as_ref()
            .is_some_and(|pass| pass.due <= now)
    }));
    let mut rounds = 0;
    let mut read = 0;
    let mut max = Duration::ZERO;
    while let Some(due) = state.transcript_deadline(now) {
        now = now.max(due);
        let start = Instant::now();
        let bytes = state.tick_transcripts(now);
        let binding_time = if rounds == 0 {
            bind_time
        } else {
            Duration::ZERO
        };
        max = max.max(binding_time + start.elapsed());
        assert!(bytes <= ROUND_BYTES);
        rounds += 1;
        assert!(rounds < 500);
        read += bytes;
    }
    eprintln!(
        "7 bound sessions: {read} bytes in {rounds} state turns (title + usage), longest {:.3} ms; binding block {:.3} ms",
        max.as_secs_f64() * 1000.0,
        bind_time.as_secs_f64() * 1000.0
    );
    assert!(max <= Duration::from_millis(20));
    assert_eq!(read, expected_bytes);
    assert!(state.sessions[0].title_scan.is_finished());
    assert!(
        state
            .sessions
            .iter()
            .all(|s| s.row.title.is_none() && s.token_totals().output == 550)
    );
}

#[test]
fn binding_schedules_title_under_the_same_file_budget_and_stops_on_match() {
    let fixture = Fixture::new();
    let mut state = fixture.create(Lifecycle::Ready, 1);
    let path = fixture.path("late-title.jsonl");
    let padding = format!("{}\n", "x".repeat(8191)).repeat(45);
    append(&path, padding);
    append(
        &path,
        br#"{"type":"user","origin":{"kind":"human"},"message":{"content":"A useful title"}}
{"type":"user","origin":{"kind":"human"},"message":{"content":"Another title"}}
"#,
    );
    append(&path, claude("reply", 500));
    let mut now = bind(&mut state, &path);
    assert_eq!(state.sessions[0].row.title, None);
    assert_eq!(state.tick_transcripts(now), FILE_BYTES);
    assert_eq!(state.sessions[0].row.title, None);
    now = state.transcript_deadline(now).unwrap();
    assert!(state.tick_transcripts(now) <= FILE_BYTES);
    assert_eq!(
        state.store.load().unwrap().sessions[0].title.as_deref(),
        Some("A useful title")
    );
    assert!(state.sessions[0].title_scan.is_finished());
    assert_eq!(output(&state, &path), 500);
    assert_eq!(state.transcript_deadline(now), None);
}

#[test]
fn transcript_body_never_reaches_snapshot_events_or_database() {
    const MARKER: &str = "M3C_PRIVATE_BODY_7ef5c14b";
    let fixture = Fixture::new();
    let mut state = fixture.create(Lifecycle::Ready, 1);
    let path = fixture.path("private.jsonl");
    append(
        &path,
        format!(
            r#"{{"type":"assistant","message":{{"id":"msg","model":"opus","content":[{{"tool_result":"{MARKER}"}}],"usage":{{"output_tokens":250}}}}}}
{{"type":"assistant","message":{{"content":"{MARKER}"
"#
        ),
    );
    let start = bind(&mut state, &path);
    state.tick_transcripts(start);
    assert_eq!(output(&state, &path), 250);
    state.push_snapshot();
    let events = fixture.events.lock().unwrap();
    assert_eq!(events.len(), 1); // a snapshot, no transcript error or log events
    assert!(!events[0].contains(MARKER));
    for suffix in ["", "-wal", "-shm"] {
        if let Ok(bytes) = fs::read(fixture.home.join(format!("anyone.db{suffix}"))) {
            assert!(
                !bytes
                    .windows(MARKER.len())
                    .any(|window| window == MARKER.as_bytes())
            );
        }
    }
}

#[test]
fn restoring_a_bound_codex_session_without_a_cursor_does_not_read_an_exec() {
    let fixture = Fixture::new();
    let mut state = fixture.create(Lifecycle::Dormant, 2);
    let id = state.sessions[0].row.id.clone();
    let vendor = "01234567-89ab-4cde-8abc-0123456789ab";
    let path = fixture
        .home
        .join(format!(".codex/sessions/rollout-old-{vendor}.jsonl"));
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let write = |source: &str| {
        let records = [
            serde_json::json!({"type":"session_meta","payload":{"id":vendor,"cwd":fixture.temp.path(),"source":source}}),
            serde_json::json!({"type":"event_msg","payload":{"type":"user_message","message":source}}),
            serde_json::json!({"type":"event_msg","payload":{"type":"token_count","info":{"last_token_usage":{"output_tokens":550},"total_token_usage":{"output_tokens":550}}}}),
        ];
        fs::write(
            &path,
            records.iter().map(|v| format!("{v}\n")).collect::<String>(),
        )
        .unwrap();
    };
    state
        .store
        .bind_vendor_session(&id, Some(vendor), path.to_str())
        .unwrap();
    drop(state);
    write("exec");
    let mut state = fixture.state();
    state.tick_transcripts(Instant::now());
    state.save_transcript(0, Instant::now()).unwrap();
    assert_eq!(state.sessions[0].row.title, None);
    assert_eq!(output(&state, &path), 0);
    assert!(!state.store.load().unwrap().transcripts.contains_key(&id));
    drop(state);
    write("cli");
    let mut state = fixture.state();
    state.tick_transcripts(Instant::now());
    assert_eq!(output(&state, &path), 550);
    assert_eq!(state.sessions[0].row.title.as_deref(), Some("cli"));
}

#[test]
fn replacement_during_restored_catchup_keeps_the_original_cursor() {
    let fixture = Fixture::new();
    let mut state = fixture.create(Lifecycle::Ready, 1);
    let path = fixture.path("fixture.jsonl");
    append(
        &path,
        b"{\"type\":\"last-prompt\",\"sessionId\":\"fixture\"}\n",
    );
    append(&path, claude("first", 600));
    append(&path, format!("{}\n", "x".repeat(8191)).repeat(128));
    append(&path, claude("last", 3800));
    bind(&mut state, &path);
    let id = state.sessions[0].row.id.clone();
    drop(state);
    let mut state = fixture.state();
    let now = Instant::now();
    assert!(state.tick_transcripts(now) <= FILE_BYTES);
    assert_eq!(output(&state, &path), 600);
    let next = state.transcript_deadline(now).unwrap();
    fs::rename(&path, path.with_extension("old")).unwrap();
    append(&path, claude("replacement", 200));
    state.tick_transcripts(next);
    assert!(state.sessions[0].transcript_replaced());
    assert_eq!(output(&state, &path), 600);
    assert_eq!(
        state.store.load().unwrap().transcripts[&id][path.to_str().unwrap()]
            .tokens
            .output,
        600
    );
}

#[test]
fn cold_hydration_preserves_saved_usage_when_the_transcript_is_replaced_or_shrinks() {
    for (replaced, offline_exit) in [(true, false), (false, false), (true, true), (false, true)] {
        let fixture = Fixture::new();
        let mut state = fixture.create(Lifecycle::Ready, 1);
        let path = fixture.path("saved.jsonl");
        append(&path, claude("first", 800));
        append(&path, claude("second", 200));
        let now = bind(&mut state, &path);
        state.tick_transcripts(now);
        state.save_transcript(0, now).unwrap();
        let id = state.sessions[0].row.id.clone();
        state
            .store
            .update_session_status(
                &id,
                store::SessionStatus {
                    state: if offline_exit { "Ready" } else { "Dormant" },
                    unread: false,
                    last_active_at: 1,
                },
            )
            .unwrap();
        drop(state);
        if replaced {
            fs::rename(&path, path.with_extension("saved")).unwrap();
            append(&path, claude("replacement", 400));
        } else {
            fs::write(&path, claude("first", 800)).unwrap();
        }
        let unrelated = fixture.path("saved/subagents/agent-other.jsonl");
        fs::create_dir_all(unrelated.parent().unwrap()).unwrap();
        append(&unrelated, claude("other", 400));
        let mut state = fixture.state();
        if offline_exit {
            state.exited(0, Exit::Code(0)).unwrap();
        }
        state.tick_transcripts(Instant::now());
        assert_eq!(output(&state, &path), 1000);
        assert_eq!(state.sessions[0].token_totals().output, 1000);
        assert!(
            !state.store.load().unwrap().transcripts[&id].contains_key(unrelated.to_str().unwrap())
        );
        assert!(state.sessions[0].transcript_replaced());
        assert_eq!(
            state.sessions[0].row.transcript_path.as_deref(),
            path.to_str()
        );
    }
}

#[test]
fn dormant_at_hydration_only_stats_an_unchanged_file_once() {
    let fixture = Fixture::new();
    let mut state = fixture.create(Lifecycle::Ready, 1);
    let path = fixture.path("dormant.jsonl");
    append(&path, claude("first", 800));
    let now = bind(&mut state, &path);
    state.tick_transcripts(now);
    let id = state.sessions[0].row.id.clone();
    state
        .store
        .update_session_status(
            &id,
            store::SessionStatus {
                state: "Dormant",
                unread: false,
                last_active_at: 1,
            },
        )
        .unwrap();
    drop(state);
    let mut state = fixture.state();
    let now = Instant::now();
    assert_eq!(state.tick_transcripts(now), 0);
    assert_eq!(reads(&state, &path), 0);
    assert_eq!(
        state.sessions[0].transcripts.files[path.to_str().unwrap()].probes,
        1
    );
    assert_eq!(state.transcript_deadline(now), None);

    // Bytes appended after the old app checkpoint are recovered even in Dormant.
    drop(state);
    append(&path, claude("second", 400));
    let mut state = fixture.state();
    state.tick_transcripts(Instant::now());
    assert_eq!(output(&state, &path), 1200);
}

#[test]
fn one_state_turn_limits_total_bytes_across_main_and_subagent_files() {
    let fixture = Fixture::new();
    let mut state = fixture.create(Lifecycle::Ready, 1);
    let path = fixture.path("main.jsonl");
    let dir = fixture.path("main/subagents");
    fs::create_dir_all(&dir).unwrap();
    let payload = vec![b'x'; FILE_BYTES as usize + 7];
    append(&path, &payload);
    for i in 0..5 {
        append(&dir.join(format!("agent-{i}.jsonl")), &payload);
    }
    state.sessions[0].row.title = Some("Existing title".into());
    let mut now = bind(&mut state, &path);
    let mut rounds = 0;
    let mut bytes = 0;
    while let Some(due) = state.transcript_deadline(now) {
        now = now.max(due);
        let read = state.tick_transcripts(now);
        assert!(read <= ROUND_BYTES);
        bytes += read;
        rounds += 1;
        assert!(rounds < 20);
    }
    assert!(rounds >= 3); // 4 × 512 KiB, then 2 × 512 KiB, then at least one continuation.
    assert_eq!(bytes, payload.len() as u64 * 6);
}

#[test]
fn snapshot_combines_all_file_counters_and_main_only_response_metrics() {
    let fixture = Fixture::new();
    let mut state = fixture.create(Lifecycle::Ready, 1);
    let snapshot = Arc::new(Mutex::new(None));
    let out = snapshot.clone();
    state.events = Arc::new(move |event| {
        if let Event::Snapshot(value) = event {
            *out.lock().unwrap() = value.sessions.first().cloned();
        }
    });
    let path = fixture.path("main.jsonl");
    let dir = fixture.path("main/subagents");
    fs::create_dir_all(&dir).unwrap();
    append(&dir.join("agent-extra.jsonl"), br#"{"type":"assistant","message":{"id":"sub","model":"sub-model","usage":{"input_tokens":400,"cache_read_input_tokens":11,"output_tokens":300}}}
"#);
    append(&path, br#"{"type":"api-request","id":"r","timestamp":"2026-12-05T00:00:00Z"}
{"type":"assistant","requestRef":"r","timestamp":"2026-12-05T00:00:04Z","message":{"id":"main","model":"main-model","usage":{"input_tokens":10,"cache_read_input_tokens":20,"cache_creation_input_tokens":30,"output_tokens":400,"output_tokens_details":{"thinking_tokens":50}}}}
"#);
    let start = bind(&mut state, &path);
    state.tick_transcripts(start);
    state.push_snapshot();
    let row = snapshot.lock().unwrap().take().unwrap();
    assert_eq!(row.observed_model.as_deref(), Some("main-model"));
    assert_eq!(
        [
            row.tokens_input,
            row.tokens_cache_read,
            row.tokens_cache_write,
            row.tokens_output,
            row.tokens_reasoning,
            row.context_tokens
        ],
        [410, 31, 30, 700, 50, 60]
    );
    assert_eq!(row.output_tokens_per_second, 100.0);
}

#[test]
fn exited_session_recovers_on_startup_before_and_during_final_read() {
    for start_final_read in [false, true] {
        let fixture = Fixture::new();
        let mut state = fixture.create(Lifecycle::Running, 1);
        let path = fixture.path("fixture.jsonl");
        append(
            &path,
            b"{\"type\":\"last-prompt\",\"sessionId\":\"fixture\"}\n",
        );
        append(&path, claude("first", 600));
        let padding = format!("{}\n", "x".repeat(8191)).repeat(128);
        append(&path, padding);
        append(&path, claude("last", 3800));
        bind(&mut state, &path);
        state.exited(0, Exit::Code(0)).unwrap();
        let id = state.sessions[0].row.id.clone();
        if start_final_read {
            state.tick_transcripts(Instant::now());
            let stored = state.store.load().unwrap();
            let cursor = &stored.transcripts[&id][path.to_str().unwrap()];
            assert!(
                cursor.position.offset > 0
                    && cursor.position.offset < fs::metadata(&path).unwrap().len()
            );
            assert_eq!(cursor.tokens.output, 600);
        } else {
            assert!(!state.store.load().unwrap().transcripts.contains_key(&id));
        }
        assert_eq!(state.store.load().unwrap().sessions[0].state, "Exited");
        drop(state);
        let mut state = fixture.state();
        let mut now = Instant::now();
        let mut turns = 0;
        while let Some(due) = state.transcript_deadline(now) {
            now = now.max(due);
            assert!(state.tick_transcripts(now) <= FILE_BYTES);
            turns += 1;
            assert!(turns < 10);
        }
        assert_eq!(
            state.sessions[0].transcripts.files[path.to_str().unwrap()].probes,
            1
        );
        assert_eq!(
            state.store.load().unwrap().transcripts[&id][path.to_str().unwrap()]
                .tokens
                .output,
            4400
        );
        assert_eq!(state.sessions[0].lifecycle(), Lifecycle::Exited);
    }
}

#[test]
fn claude_final_pass_enumerates_subagents_created_inside_the_throttle_window() {
    for final_status in [Some((2, 0)), Some((3, 1)), None] {
        let fixture = Fixture::new();
        let mut state = fixture.create(Lifecycle::Running, 1);
        let path = fixture.path("short.jsonl");
        let dir = fixture.path("short/subagents");
        fs::create_dir_all(&dir).unwrap();
        append(&path, claude("main", 50));
        let start = bind(&mut state, &path);
        state.tick_transcripts(start);
        assert_eq!(state.sessions[0].transcripts.lists, 1);
        let late = dir.join("agent-late.jsonl");
        append(&late, claude("late", 4500));
        for i in 0..68 {
            fs::write(dir.join(format!("agent-empty-{i}.jsonl")), []).unwrap();
        }
        state.tick_transcripts(start + POLL);
        assert!(
            !state.sessions[0]
                .transcripts
                .files
                .contains_key(late.to_str().unwrap())
        );
        if let Some((code, kind)) = final_status {
            status(&mut state, code, kind);
        } else {
            state.exited(0, Exit::Code(0)).unwrap();
        }
        let now = start + Duration::from_secs(8);
        state.tick_transcripts(now);
        let next = state.transcript_deadline(now).unwrap();
        assert!(next < start + LIST_INTERVAL);
        state.tick_transcripts(next);
        assert_eq!(state.sessions[0].transcripts.lists, 2);
        assert_eq!(state.sessions[0].transcripts.files.len(), 70);
        assert_eq!(state.sessions[0].token_totals().output, 4550);
        let id = &state.sessions[0].row.id;
        assert_eq!(
            state.store.load().unwrap().transcripts[id][late.to_str().unwrap()]
                .tokens
                .output,
            4500
        );
    }
}

#[test]
fn replacing_or_clearing_a_binding_saves_old_dirty_usage_before_restart() {
    for replace in [true, false] {
        let fixture = Fixture::new();
        let mut state = fixture.create(Lifecycle::Running, 1);
        let old = fixture.path("old.jsonl");
        let next = fixture.path("fixture.jsonl");
        append(&old, claude("first", 500));
        let t = bind(&mut state, &old);
        state.tick_transcripts(t);
        state.save_transcript(0, t).unwrap();
        append(&old, claude("uncommitted", 700));
        state.tick_transcripts(t + POLL);
        let id = state.sessions[0].row.id.clone();
        assert_eq!(output(&state, &old), 1200);
        assert_eq!(
            state.store.load().unwrap().transcripts[&id][old.to_str().unwrap()]
                .tokens
                .output,
            500
        );
        if replace {
            append(
                &next,
                b"{\"type\":\"last-prompt\",\"sessionId\":\"fixture\"}\n",
            );
            append(&next, claude("new", 300));
            bind(&mut state, &next);
        } else {
            state.store.begin_recovery(&id, 2, true).unwrap();
            state.sessions[0].row.reset_vendor_on_spawn = true;
            state.mark_spawned(0, std::process::id() as i32).unwrap();
        }
        drop(state);
        let mut state = fixture.state();
        let stored = state.store.load().unwrap();
        assert_eq!(
            stored.transcripts[&id][old.to_str().unwrap()].tokens.output,
            if replace { 1200 } else { 0 }
        );
        assert_eq!(
            stored.sessions[0].retired_usage.output,
            if replace { 0 } else { 1200 }
        );
        assert_eq!(
            state.sessions[0].row.transcript_path.as_deref(),
            replace.then(|| next.to_str().unwrap())
        );
        state.tick_transcripts(Instant::now());
        assert_eq!(
            state.sessions[0].token_totals().output,
            if replace { 1500 } else { 1200 }
        );
        assert_eq!(reads(&state, &old), 0);
    }
}

#[test]
fn a_dormant_close_archives_when_its_transcript_finishes_without_another_list() {
    let fixture = Fixture::new();
    let mut state = fixture.create(Lifecycle::Dormant, 1);
    let path = fixture.path("fixture.jsonl");
    append(
        &path,
        b"{\"type\":\"last-prompt\",\"sessionId\":\"fixture\"}\n",
    );
    append(&path, claude("final", 200));
    bind(&mut state, &path);
    let uuid = state.sessions[0].uuid;
    drop(state);

    let mut state = fixture.state();
    state.listed(Ok(vec![]));
    let s = &state.sessions[0];
    assert!(s.transcripts.archive_pending(&s.row));
    state.command(1, crate::state::Action::CloseSession(uuid));
    assert!(state.sessions[0].row.closing);
    assert!(state.list_deadline().is_none());
    state.tick_transcripts(Instant::now());
    assert!(state.sessions.is_empty());
    assert_eq!(state.history_revision, 1);
    let reopened = state
        .store
        .reopen_session(super::super::model::uuid_text(&uuid))
        .unwrap();
    assert_eq!(
        reopened.transcripts[path.to_str().unwrap()].tokens.output,
        200
    );
}

#[test]
fn an_archive_write_failure_retries_without_rechecking_a_released_uuid() {
    let fixture = Fixture::new();
    let mut state = fixture.create(Lifecycle::Dormant, 5);
    let uuid = state.sessions[0].uuid;
    state.listed(Ok(vec![]));
    let db = rusqlite::Connection::open(fixture.home.join("anyone.db")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER fail_archive BEFORE UPDATE OF archived_at ON sessions
         BEGIN SELECT RAISE(ABORT, 'test archive failure'); END;",
    )
    .unwrap();
    state.command(1, crate::state::Action::CloseSession(uuid));
    assert_eq!(state.history_revision, 0);
    assert!(state.sessions[0].row.closing);
    assert!(state.list_deadline().is_none());
    let retry = state.archive_retry_deadline().unwrap();
    db.execute_batch("DROP TRIGGER fail_archive").unwrap();
    state.retry_archives(retry);
    assert!(state.sessions.is_empty());
    assert_eq!(state.history_revision, 1);
    assert!(state.archive_retry_deadline().is_none());
}

#[test]
fn startup_finishes_a_closing_session_and_discovers_new_claude_subagents() {
    let fixture = Fixture::new();
    let mut state = fixture.create(Lifecycle::Running, 1);
    let path = fixture.path("closing.jsonl");
    append(&path, claude("main", 50));
    let start = bind(&mut state, &path);
    state.tick_transcripts(start);
    state.save_transcript(0, start).unwrap();
    let id = state.sessions[0].row.id.clone();
    state.store.set_session_closing(&id, true).unwrap();
    state.sessions[0].row.closing = true;
    let dir = fixture.path("closing/subagents");
    fs::create_dir_all(&dir).unwrap();
    let sub = dir.join("agent-late.jsonl");
    append(&sub, claude("late", 900));
    state.exited(0, Exit::Code(0)).unwrap();
    drop(state);

    let mut state = fixture.state();
    state.listed(Ok(vec![]));
    assert_eq!(state.sessions.len(), 1);
    state.tick_transcripts(Instant::now());
    assert!(state.sessions.is_empty());
    let db = rusqlite::Connection::open_with_flags(
        fixture.home.join("anyone.db"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    let (archived, output): (bool, i64) = db
        .query_row(
            "SELECT archived_at IS NOT NULL, sum(output) FROM sessions
         JOIN transcript_cursors ON session_id = id WHERE id = ?1",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert!(archived);
    assert_eq!(output, 950);
}

fn append_codex_tool_result(path: &Path, size: usize) {
    append(path, br#"{"type":"turn_context","timestamp":"2026-12-05T00:00:00Z","payload":{"model":"first"}}
{"type":"response_item","timestamp":"2026-12-05T00:00:50Z","payload":{"type":"function_call_output","output":""#);
    append(path, vec![b'x'; size]);
    append(path, br#""}}
{"type":"response_item","timestamp":"2026-12-05T00:00:51Z","payload":{"type":"reasoning"}}
{"type":"token_usage_record","timestamp":"2026-12-05T00:00:52Z","payload":{"usage":{"output_tokens":500}}}
{"type":"event_msg","timestamp":"2026-12-05T00:00:53Z","payload":{"type":"token_count","info":null,"rate_limits":{"limit_id":"codex","primary":{"used_percent":91,"window_minutes":300}}}}
{"type":"turn_context","timestamp":"2026-12-05T00:00:56Z","payload":{"model":"next"}}
{"type":"response_item","timestamp":"2026-12-05T00:00:57Z","payload":{"type":"reasoning"}}
{"type":"token_usage_record","timestamp":"2026-12-05T00:01:00Z","payload":{"usage":{"output_tokens":600}}}
"#);
}

#[test]
fn oversized_codex_tool_output_excludes_one_speed_sample_but_counts_usage() {
    let fixture = Fixture::new();
    let mut state = fixture.create(Lifecycle::Ready, 2);
    let path = fixture.path("large-tool.jsonl");
    append_codex_tool_result(&path, MAX_TRANSCRIPT_LINE);
    let mut now = bind(&mut state, &path);
    let mut rounds = 0;
    while let Some(due) = state.transcript_deadline(now) {
        now = now.max(due);
        assert!(state.tick_transcripts(now) <= FILE_BYTES);
        rounds += 1;
        assert!(rounds < 20);
    }
    assert!(rounds >= 3);
    assert_eq!(output(&state, &path), 1100);
    assert_eq!(state.sessions[0].transcripts.rate(path.to_str()), 150.0);
}

fn running_rollout(fixture: &Fixture) -> (State, PathBuf, Instant) {
    let mut state = fixture.create(Lifecycle::Running, 2);
    state.sessions[0].row.title = Some("Existing title".into());
    state.sessions[0].row.vendor_data_dir = Some(fixture.path("config"));
    state.app_active = true;
    state.system.set_visible(true, Instant::now());
    state.sessions[0].visible = true;
    state.focused = Some(state.sessions[0].uuid);
    let path = fixture.path("rollout.jsonl");
    fs::File::create(&path).unwrap();
    let start = bind(&mut state, &path);
    assert_eq!(state.tick_transcripts(start), 0);
    (state, path, start)
}

#[test]
fn foreground_catch_up_saves_a_late_title_before_the_usage_cursor_reaches_eof() {
    for restored in [false, true] {
        let fixture = Fixture::new();
        let (mut state, path, mut start) = running_rollout(&fixture);
        if restored {
            // Title offsets are not persisted. A restored usage cursor can
            // already be ahead of the first title chunk.
            append(&path, format!("{}\n", "x".repeat(8191)).repeat(48));
            state.tick_transcripts(start + POLL);
            state.save_transcript(0, start + POLL).unwrap();
            drop(state);
            state = fixture.state();
            state.app_active = true;
            state.system.set_visible(true, Instant::now());
            state.sessions[0].visible = true;
            state.focused = Some(state.sessions[0].uuid);
            start = Instant::now();
            assert_eq!(state.tick_transcripts(start), 0);
            assert!(state.sessions[0].row.title.is_none());
        }
        state.sessions[0].row.title = None;
        append_codex_tool_result(&path, MAX_TRANSCRIPT_LINE + 1);
        append(
        &path,
        br#"{"type":"event_msg","payload":{"type":"user_message","message":"Check this change"}}
{"type":"token_usage_record","payload":{"usage":{"output_tokens":321}}}
"#,
    );
        let mut now = start;
        while output(&state, &path) != 1421 {
            now = state.transcript_deadline(now).unwrap();
            assert!(now < start + POLL * 2);
            assert!(state.tick_transcripts(now) <= FILE_BYTES);
        }
        state.listed(Ok(Vec::new()));
        assert_eq!(state.sessions[0].lifecycle(), Lifecycle::Dormant);
        state.tick_transcripts(now);
        drop(state);
        let mut saved = fixture.state();
        saved.tick_transcripts(Instant::now());
        assert_eq!(saved.sessions[0].token_totals().output, 1421);
        assert_eq!(
            saved.sessions[0].row.title.as_deref(),
            Some("Check this change")
        );
    }
}

#[test]
fn eight_mib_codex_backlog_preserves_usage_through_poll_finish_and_exit() {
    for case in ["focused", "background", "finish", "exit"] {
        let fixture = Fixture::new();
        let (mut state, path, start) = running_rollout(&fixture);
        if case == "background" {
            state.sessions[0].visible = false;
            state.focused = None;
        }
        append_codex_tool_result(&path, 8 * 1024 * 1024);
        let size = fs::metadata(&path).unwrap().len();
        let mut now = start;
        let wall = Instant::now();
        let mut longest = Duration::ZERO;
        let mut first_read = None;
        let mut bytes = 0;
        let mut reads = 0;
        let mut turns = 0;
        let boundary = matches!(case, "finish" | "exit");
        while output(&state, &path) != 1100
            || state.sessions[0].transcripts.pass.is_some()
            || (boundary && state.sessions[0].transcripts.save_at.is_some())
        {
            let due = state.transcript_deadline(now).unwrap();
            now = now.max(due);
            let turn = Instant::now();
            let count = state.tick_transcripts(now);
            longest = longest.max(turn.elapsed());
            turns += 1;
            assert!(turns < 96 && count <= FILE_BYTES);
            if count == 0 {
                continue;
            }
            bytes += count;
            reads += 1;
            if reads == 1 {
                first_read = Some(now);
                assert!(now >= start + POLL);
                assert!(state.quotas.is_empty() && output(&state, &path) == 0);
                match case {
                    "finish" => status(&mut state, 2, 0),
                    "exit" => state.exited(0, Exit::Code(0)).unwrap(),
                    _ => {}
                }
            }
        }
        let scheduled = now - start;
        let catch_up = now - first_read.unwrap();
        eprintln!(
            "Codex 8 MiB {case}: scheduled={scheduled:?}, after first read={catch_up:?}, wall={:?}, longest turn={longest:?}, {reads} reads in {turns} turns, {bytes} bytes",
            wall.elapsed()
        );
        assert_eq!(bytes, size);
        let session = &state.sessions[0];
        let file = &session.transcripts.files[path.to_str().unwrap()];
        assert_eq!(file.checkpoint().unwrap().offset, size);
        assert_eq!(session.row.observed_model.as_deref(), Some("next"));
        assert_eq!(session.token_totals().output, 1100);
        assert_eq!(file.usage.rate(), 150.);
        assert_eq!(state.quotas.len(), 1);
        assert_eq!(
            state.quotas.values().next().unwrap().used_percent,
            Some(91.)
        );
        if case == "background" {
            assert!(scheduled >= POLL * reads);
        } else {
            assert!(catch_up < POLL);
        }
        if boundary {
            assert_eq!(
                session.lifecycle(),
                if case == "finish" {
                    Lifecycle::Ready
                } else {
                    Lifecycle::Exited
                }
            );
            assert!(state.transcript_deadline(now).is_none());
            let stored = state.store.load().unwrap();
            let saved = &stored.transcripts[&session.row.id][path.to_str().unwrap()];
            assert_eq!((saved.position.offset, saved.tokens.output), (size, 1100));
            assert_eq!(stored.quotas, state.quotas);
        }
    }
}

#[test]
fn foreground_poll_stops_at_the_original_end_and_yields_between_chunks() {
    let fixture = Fixture::new();
    let (mut state, path, start) = running_rollout(&fixture);
    append_codex_tool_result(&path, 2 * FILE_BYTES as usize);
    let initial = fs::metadata(&path).unwrap().len();
    let mut now = start + POLL;
    let mut bytes = state.tick_transcripts(now);
    append(
        &path,
        br#"{"type":"token_usage_record","payload":{"usage":{"output_tokens":333}}}
"#,
    );
    while bytes < initial {
        let due = state.transcript_deadline(now).unwrap();
        assert!((now + CONTINUE..now + POLL).contains(&due));
        assert_eq!(state.tick_transcripts(due - Duration::from_millis(1)), 0);
        now = due;
        bytes += state.tick_transcripts(now);
        assert!(now < start + POLL * 2);
    }
    assert_eq!(bytes, initial);
    assert_eq!(output(&state, &path), 1100);
    let regular = state.transcript_deadline(now).unwrap();
    assert_eq!(regular, start + POLL * 2);
    assert!(state.tick_transcripts(regular) > 0);
    assert_eq!(output(&state, &path), 1433);
}

#[test]
fn foreground_poll_yields_the_tail_when_the_terminal_leaves_the_foreground() {
    for change in [
        "selection",
        "app",
        "window",
        "terminal",
        "displaced",
        "replay",
    ] {
        let fixture = Fixture::new();
        let (mut state, path, start) = running_rollout(&fixture);
        append_codex_tool_result(&path, 2 * FILE_BYTES as usize);
        let now = start + POLL;
        assert!(state.tick_transcripts(now) > 0);
        let due = state.transcript_deadline(now).unwrap();
        assert!(due < now + POLL);
        match change {
            "selection" => state.focused = None,
            "app" => state.app_active = false,
            "window" => state.system.set_visible(false, now),
            "terminal" => state.sessions[0].visible = false,
            "displaced" => state.sessions[0].displaced = true,
            "replay" => state.sessions[0].replaying = true,
            _ => unreachable!(),
        }
        assert_eq!(state.tick_transcripts(due), 0, "{change}");
        let regular = state.transcript_deadline(due).unwrap();
        assert_eq!(regular, now + POLL);
        assert!(state.tick_transcripts(regular) > 0);
        assert!(state.transcript_deadline(regular).unwrap() >= regular + POLL);
    }
}

#[test]
fn foreground_poll_does_not_spend_an_old_tail_on_rotation_or_truncation() {
    for rotate in [false, true] {
        let fixture = Fixture::new();
        let (mut state, path, start) = running_rollout(&fixture);
        append_codex_tool_result(&path, 2 * FILE_BYTES as usize);
        let now = start + POLL;
        assert!(state.tick_transcripts(now) > 0);
        if rotate {
            fs::rename(&path, fixture.path("rotated.jsonl")).unwrap();
        }
        fs::write(
            &path,
            br#"{"type":"token_usage_record","payload":{"usage":{"output_tokens":333}}}
"#,
        )
        .unwrap();
        if rotate {
            // The replacement is longer: only its identity distinguishes it.
            append_codex_tool_result(&path, 2 * FILE_BYTES as usize);
        }
        let due = state.transcript_deadline(now).unwrap();
        assert!(due < now + POLL);
        assert_eq!(state.tick_transcripts(due), 0);
        assert_eq!(output(&state, &path), 0);
        let regular = state.transcript_deadline(due).unwrap();
        assert_eq!(regular, now + POLL);
        state.tick_transcripts(regular);
        assert_eq!(output(&state, &path), 333);
    }
}

#[test]
fn foreground_poll_shares_each_read_round_with_other_due_sessions() {
    let fixture = Fixture::new();
    let (mut state, path, _) = running_rollout(&fixture);
    let mut paths = vec![path];
    for index in 1..6 {
        let uuid = crate::test_support::uuid();
        let mut row = commands::insert_session(
            &mut state.store,
            uuid,
            state.sessions[0].row.project_id,
            fixture.temp.path(),
            store::SessionLaunch::Profile(2),
            Lifecycle::Running,
            None,
        )
        .unwrap();
        row.title = Some("Existing title".into());
        state.sessions.push(Session::new(uuid, row));
        let path = fixture.path(&format!("background-{index}.jsonl"));
        fs::File::create(&path).unwrap();
        state
            .bind_vendor(
                index,
                VendorSession {
                    id: format!("background-{index}"),
                    transcript_path: Some(path.clone()),
                },
            )
            .unwrap();
        paths.push(path);
    }
    let start = Instant::now();
    assert_eq!(state.tick_transcripts(start), 0);
    for path in &paths {
        append_codex_tool_result(path, 2 * FILE_BYTES as usize);
    }
    let mut now = start + POLL;
    let mut bytes = [0; 6];
    for _ in 0..32 {
        let round = state.read_transcripts(now);
        assert!(round.read.values().sum::<u64>() <= ROUND_BYTES);
        for (path, credit) in paths.iter().zip(&mut bytes) {
            *credit += round
                .read
                .get(path.to_str().unwrap())
                .copied()
                .unwrap_or_default();
        }
        if bytes[0] > FILE_BYTES {
            assert!(bytes[1..].iter().all(|&n| n <= FILE_BYTES));
            assert!(
                state.sessions[1..]
                    .iter()
                    .all(|s| s.transcripts.pass.is_some()
                        || s.transcripts.poll_at.is_some_and(|due| due > now))
            );
        }
        if output(&state, &paths[0]) == 1100 {
            break;
        }
        now = now.max(state.transcript_deadline(now).unwrap());
        assert!(now < start + POLL * 2);
    }
    assert_eq!(bytes[0], fs::metadata(&paths[0]).unwrap().len());
    assert_eq!(state.sessions[0].token_totals().output, 1100);
    assert!(
        state.sessions[1..]
            .iter()
            .all(|s| s.token_totals().output == 0)
    );
    for _ in 0..32 {
        now = now.max(state.transcript_deadline(now).unwrap());
        assert!(state.tick_transcripts(now) <= ROUND_BYTES);
        if state
            .sessions
            .iter()
            .all(|s| s.token_totals().output == 1100)
        {
            return;
        }
    }
    panic!("A background session did not finish its backlog");
}

#[test]
fn clearing_binding_preserves_historical_totals_when_the_same_filename_is_recreated() {
    let fixture = Fixture::new();
    let mut state = fixture.create(Lifecycle::Running, 1);
    let path = fixture.path("same.jsonl");
    append(&path, claude("old", 120_000));
    let dir = fixture.path("same/subagents");
    fs::create_dir_all(&dir).unwrap();
    let child = dir.join("agent-old.jsonl");
    append(&child, claude("old-child", 0));
    let start = bind(&mut state, &path);
    state.tick_transcripts(start);
    let id = state.sessions[0].row.id.clone();
    assert_eq!(state.sessions[0].token_totals().output, 120_000);
    assert_eq!(state.sessions[0].token_totals().input, 14);
    // Retain the renamed file so the replacement necessarily has a different inode.
    fs::rename(&path, fixture.path("moved.jsonl")).unwrap();
    state.store.begin_recovery(&id, 2, true).unwrap();
    state.sessions[0].row.reset_vendor_on_spawn = true;
    state.mark_spawned(0, std::process::id() as i32).unwrap();
    assert_eq!(state.sessions[0].token_totals().output, 120_000);
    append(&path, claude("new", 300));
    let now = bind(&mut state, &path);
    state.tick_transcripts(now);
    assert_eq!(output(&state, &path), 300);
    assert_eq!(state.sessions[0].token_totals().output, 120_300);
    drop(state);
    let state = fixture.state();
    assert_eq!(state.sessions[0].token_totals().output, 120_300);
    assert_eq!(state.sessions[0].token_totals().input, 21);
    assert_eq!(output(&state, &child), 0);
}

#[test]
fn final_read_finishes_after_dormancy_and_immediately_saves_a_waiting_tail() {
    for dormant in [true, false] {
        let fixture = Fixture::new();
        let mut state = fixture.create(Lifecycle::Running, 1);
        state.sessions[0].row.title = Some("Existing title".into());
        let path = fixture.path("final.jsonl");
        append(&path, claude("initial", 100));
        let start = bind(&mut state, &path);
        state.tick_transcripts(start);
        append(&path, claude("first", 600));
        append(&path, format!("{}\n", "x".repeat(8191)).repeat(96));
        append(&path, claude("last", 3800));
        status(
            &mut state,
            if dormant { 2 } else { 3 },
            if dormant { 0 } else { 1 },
        );
        let now = start + Duration::from_millis(50);
        assert_eq!(state.tick_transcripts(now), FILE_BYTES);
        assert_eq!(output(&state, &path), 700);
        assert!(state.sessions[0].transcripts.pass.is_some());
        if dormant {
            // An empty daemon inventory is the production path to Dormant.
            state.listed(Ok(Vec::new()));
            assert_eq!(state.sessions[0].lifecycle(), Lifecycle::Dormant);
        }
        let next = state.transcript_deadline(now).unwrap();
        assert!(next < now + POLL);
        state.tick_transcripts(next);
        assert_eq!(output(&state, &path), 4500);
        assert!(state.sessions[0].transcripts.pass.is_none());
        drop(state);
        let state = fixture.state();
        assert_eq!(output(&state, &path), 4500);
    }
}

#[test]
fn startup_catchup_survives_a_poll_during_slow_hydration_and_a_replayed_live_session() {
    let fixture = Fixture::new();
    let mut state = fixture.create(Lifecycle::Ready, 1);
    let path = fixture.path("hot-reconnect.jsonl");
    append(&path, claude("initial", 100));
    let now = bind(&mut state, &path);
    state.tick_transcripts(now);
    state
        .store
        .set_session_title(&state.sessions[0].row.id, Some("Existing title"), true)
        .unwrap();
    drop(state);
    append(&path, claude("first", 600));
    append(&path, format!("{}\n", "x".repeat(8191)).repeat(160));
    append(&path, claude("last", 3800));

    let mut state = fixture.state();
    let (release, hold) = std::sync::mpsc::channel();
    state.start_hydration(Box::new(move |_, _| {
        let _ = hold.recv_timeout(Duration::from_secs(10));
        Err(crate::env::Error::Cancelled)
    }));
    program_status(&mut state, 1, 0, true);
    assert_eq!(state.sessions[0].lifecycle(), Lifecycle::Running);
    let poll = state.transcript_deadline(Instant::now()).unwrap();
    assert_eq!(state.tick_transcripts(poll), FILE_BYTES);
    assert_eq!(output(&state, &path), 700);
    assert!(state.hydrating());
    assert!(state.sessions[0].transcripts.hydrate_pending);
    status(&mut state, 4, 0);
    assert_eq!(state.sessions[0].lifecycle(), Lifecycle::Error);
    release.send(()).unwrap();
    let Some(crate::state::Message::Hydrated(result, ms)) = state
        .mailbox
        .receive(Some(Instant::now() + Duration::from_secs(2)))
        .unwrap()
    else {
        panic!("hydration did not finish");
    };
    state.finish_hydration(result, ms);
    assert!(!state.hydrating());
    assert!(state.sessions[0].transcripts.hydrate_pending);
    let now = poll + Duration::from_millis(1);
    assert_eq!(state.transcript_deadline(now), Some(now));
    assert_eq!(state.tick_transcripts(now), FILE_BYTES);
    assert!(state.sessions[0].transcripts.hydrate_pending);
    assert_eq!(output(&state, &path), 700);
    let next = state.transcript_deadline(now).unwrap();
    state.tick_transcripts(next);
    assert!(!state.sessions[0].transcripts.hydrate_pending);
    assert_eq!(output(&state, &path), 4500);
    drop(state);
    let state = fixture.state();
    assert_eq!(output(&state, &path), 4500);
}

#[test]
fn final_title_and_cursor_are_committed_together_and_recovered_after_rollback() {
    let fixture = Fixture::new();
    let mut state = fixture.create(Lifecycle::Running, 1);
    // Pretend the title scan has not yet caught up to an existing usage checkpoint.
    state.sessions[0].row.title = Some("Temporary test title".into());
    let path = fixture.path("final-title.jsonl");
    append(&path, claude("previous", 100));
    append(&path, format!("{}\n", "x".repeat(8191)).repeat(48));
    let start = bind(&mut state, &path);
    state.tick_transcripts(start);
    state.save_transcript(0, start).unwrap();
    let checkpoint = fs::metadata(&path).unwrap().len();
    state.sessions[0].row.title = None;
    append(
        &path,
        br#"{"type":"user","origin":{"kind":"human"},"message":{"content":"Final title"}}
"#,
    );
    append(&path, claude("last", 4400));

    let db = rusqlite::Connection::open(fixture.home.join("anyone.db")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER fail_final_title BEFORE UPDATE OF title ON sessions
         WHEN old.title IS NULL AND new.title = 'Final title'
         BEGIN SELECT RAISE(ABORT, 'test final cursor and title'); END;",
    )
    .unwrap();
    state.exited(0, Exit::Code(0)).unwrap();
    let now = Instant::now();
    state.tick_transcripts(now);
    assert_eq!(output(&state, &path), 4500);
    let id = state.sessions[0].row.id.clone();
    assert_eq!(
        state.store.load().unwrap().transcripts[&id][path.to_str().unwrap()]
            .position
            .offset,
        checkpoint
    );
    let last = state.transcript_deadline(now).unwrap();
    state.tick_transcripts(last);
    assert_eq!(
        state.sessions[0].transcripts.pending_title.as_deref(),
        Some("Final title")
    );
    let stored = state.store.load().unwrap();
    assert_eq!(stored.sessions[0].title, None);
    assert_eq!(
        stored.transcripts[&id][path.to_str().unwrap()]
            .position
            .offset,
        checkpoint
    );
    assert_eq!(
        stored.transcripts[&id][path.to_str().unwrap()]
            .tokens
            .output,
        100
    );

    db.execute_batch("DROP TRIGGER fail_final_title").unwrap();
    drop(db);
    drop(state);
    let mut state = fixture.state();
    let mut now = Instant::now();
    let mut turns = 0;
    while let Some(due) = state.transcript_deadline(now) {
        now = now.max(due);
        state.tick_transcripts(now);
        turns += 1;
        assert!(turns < 10);
    }
    let stored = state.store.load().unwrap();
    assert_eq!(stored.sessions[0].title.as_deref(), Some("Final title"));
    let cursor = &stored.transcripts[&state.sessions[0].row.id][path.to_str().unwrap()];
    assert_eq!(cursor.position.offset, fs::metadata(&path).unwrap().len());
    assert_eq!(cursor.tokens.output, 4500);
}

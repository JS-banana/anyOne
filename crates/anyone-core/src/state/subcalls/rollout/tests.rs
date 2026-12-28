use super::super::{Event, TimelineKind, TimelineStatus, Tracking, timeline::Reader};
use super::*;
use crate::{agents::AgentKind, observe::processes::Details};
use serde_json::json;
use std::{io::Write, path::PathBuf, sync::Mutex};

const ID: &str = "12345678-1234-1234-1234-123456789abc";
const FIRST: &str = "12345678-1234-1234-1234-123456789001";
const SECOND: &str = "12345678-1234-1234-1234-123456789002";
const START: &str = "2026-12-12T01:02:03.000Z";
const EARLIER: &str = "2026-12-12T01:02:00.000Z";
const CWD: &str = "/fixture";

fn id(value: &str) -> Uuid {
    Uuid::new(value.as_bytes().try_into().unwrap()).unwrap()
}

fn header() -> Value {
    json!({"timestamp": EARLIER, "type":"session_meta", "payload":{"id":ID, "source":"exec", "cwd": CWD}})
}

fn start(turn: &str, at: &str) -> Value {
    json!({"timestamp":at,"type":"event_msg","payload":{"type":"task_started","turn_id":turn}})
}

fn context(turn: &str) -> Value {
    json!({"type":"turn_context","payload":{"turn_id":turn,"cwd":CWD,"model":"sol","effort":"high"}})
}

fn item(turn: &str, value: Value) -> Value {
    json!({"type":"event_msg","payload":{"type":"item_completed","thread_id":ID,"turn_id":turn,"item":value}})
}

fn task(turn: &str, text: &str) -> Value {
    item(
        turn,
        json!({"type":"UserMessage","content":[{"type":"text","text":text}]}),
    )
}

fn end(turn: &str, text: &str) -> Value {
    json!({"type":"event_msg","payload":{"type":"task_complete","turn_id":turn,"last_agent_message":text}})
}

struct Fixture {
    _dir: tempfile::TempDir,
    path: PathBuf,
}

impl Fixture {
    fn new(records: &[Value]) -> Self {
        let dir = tempfile::tempdir_in("/tmp").unwrap();
        let path = dir
            .path()
            .join(format!("rollout-2026-12-12T01-02-03-{ID}.jsonl"));
        File::create(&path).unwrap();
        let fixture = Self { _dir: dir, path };
        fixture.append(records);
        fixture
    }

    fn append(&self, records: &[Value]) {
        let mut f = File::options().append(true).open(&self.path).unwrap();
        for record in records {
            writeln!(f, "{record}").unwrap();
        }
    }

    fn vnode(&self) -> OutputFile {
        let meta = self.path.metadata().unwrap();
        OutputFile {
            path: self.path.clone(),
            device: meta.dev(),
            inode: meta.ino(),
            len: meta.len(),
        }
    }

    fn probe(&self) -> Probe {
        Probe {
            hint: RolloutHint {
                sessions: self._dir.path().into(),
                run: CodexRun::Resume(id(ID)),
            },
            due: Instant::now(),
            remaining: 1,
            cursor: None,
            pending: None,
        }
    }

    fn inspect(&self, probe: &mut Probe) -> Option<Link> {
        let ms = iso_timestamp(START).unwrap();
        probe.inspect(
            self.vnode(),
            ms * 1000 - 500,
            Path::new(CWD),
            ms + 100,
            Instant::now() + SCAN_INTERVAL,
        )
    }

    fn unbound_call(&self) -> Call {
        Call::new(
            3,
            id(FIRST),
            Fingerprint {
                pid: 123,
                started_at: 1,
            },
            Details {
                agent: AgentKind::Codex,
                model: None,
                effort: None,
                cwd: Some(CWD.into()),
                output: None,
            },
            Tracking::new(0, None, vec![]),
            Instant::now(),
        )
    }

    fn call(&self) -> Call {
        let mut call = self.unbound_call();
        call.rollout = self.inspect(&mut self.probe()).unwrap();
        assert!(matches!(call.rollout, Link::Bound(_)));
        call
    }
}

#[derive(Default)]
struct Capture {
    rows: Vec<(TimelineKind, String, Option<i32>)>,
    status: Option<TimelineStatus>,
    tokens: Option<u64>,
    omitted: u64,
    count: usize,
}

fn tick(observer: &mut Observer, now: Instant) -> Capture {
    capture(observer, now, &mut transcripts::ReadRound::new())
}

fn capture(observer: &mut Observer, now: Instant, round: &mut transcripts::ReadRound) -> Capture {
    let expected_id = observer.timeline.as_ref().expect("active subscription").id;
    let state = std::sync::Arc::new(Mutex::new(Capture::default()));
    let saved = state.clone();
    observer.tick_timeline(
        now,
        &move |event| {
            let Event::SubcallTimeline(view) = event else {
                panic!("unexpected event")
            };
            let mut s = saved.lock().unwrap();
            assert_eq!((view.id, view.subscription), (expected_id, 17));
            s.count += 1;
            s.status = Some(view.status);
            s.tokens = view.tokens;
            s.omitted = view.omitted;
            s.rows = view
                .items
                .iter()
                .map(|t| (t.kind, t.text.clone(), t.exit_code))
                .collect();
        },
        round,
    );
    std::sync::Arc::try_unwrap(state)
        .ok()
        .unwrap()
        .into_inner()
        .unwrap()
}

fn viewing(call: Call, now: Instant) -> Observer {
    Observer {
        calls: vec![call],
        timeline: Some(Reader::new(3, 17, now)),
        ..Observer::default()
    }
}

#[test]
fn resumed_turn_is_pinned_before_late_open_and_does_not_cross_turns() {
    let fixture = Fixture::new(&[
        header(),
        start(FIRST, EARLIER),
        context(FIRST),
        task(FIRST, "OLD"),
        end(FIRST, "OLD reply"),
    ]);
    let mut search = fixture.probe();
    assert!(matches!(
        fixture.inspect(&mut search),
        Some(Link::Unavailable)
    ));
    let old_offset = search.cursor.unwrap().0.offset;
    fixture.append(&[
        start(SECOND, START),
        context(SECOND),
        task(SECOND, "CURRENT"),
    ]);
    let Link::Bound(bound) = fixture.inspect(&mut search).unwrap() else {
        panic!("no match")
    };
    assert!(bound.start.offset > old_offset);
    let now = Instant::now();
    let mut call = fixture.call();
    call.ended = Some((now, 42));
    fixture.append(&[
        json!({"type":"response_item","payload":{"type":"reasoning","text":"PRIVATE"}}),
        item(FIRST,json!({"type":"AgentMessage","content":[{"type":"Text","text":"OTHER"}]})),
        json!({"type":"token_usage_record","payload":{"thread_id":ID,"turn_id":SECOND,
           "turn_token_usage":{"total_tokens":12},"thread_token_usage":{"total_tokens":500}}}),
        item(SECOND,json!({"type":"CommandExecution","command":["echo","ok"],"aggregated_output":"ok","exit_code":1})),
        json!({"type":"token_usage_record","payload":{"thread_id":ID,"turn_id":SECOND,
           "turn_token_usage":{"total_tokens":23},"thread_token_usage":{"total_tokens":511}}}),
        item(SECOND,json!({"type":"AgentMessage","phase":"final_answer","content":[{"type":"Text","text":"RESULT"}]})),
        end(SECOND,"RESULT"),start(FIRST,START),context(FIRST),task(FIRST,"NEXT"),end(FIRST,"NEXT reply")]);
    let mut observer = viewing(call, now);
    let view = tick(&mut observer, now);
    assert_eq!(view.status, Some(TimelineStatus::Complete));
    assert_eq!(view.tokens, Some(23));
    assert_eq!(
        view.rows,
        [
            (TimelineKind::Task, "CURRENT".into(), None),
            (TimelineKind::Command, "echo ok\n\nok".into(), Some(1)),
            (TimelineKind::Reply, "RESULT".into(), None)
        ]
    );
    assert_eq!(tick(&mut observer, now + SCAN_INTERVAL).count, 0);
    assert!(!format!("{:?}", observer.snapshots(now, &[])).contains("CURRENT"));
    observer.follow(None, now).unwrap();
    assert!(observer.timeline.is_none());
}

#[test]
fn explicit_uuid_cwd_origin_time_and_unique_start_are_all_required() {
    let mut wrong_dir = header();
    wrong_dir["payload"]["cwd"] = json!("/different");
    let mut wrong_source = header();
    wrong_source["payload"]["source"] = json!("cli");
    let mut wrong_id = header();
    wrong_id["payload"]["id"] = json!(FIRST);
    for bad in [wrong_dir, wrong_source, wrong_id] {
        let f = Fixture::new(&[bad, start(SECOND, START)]);
        assert!(f.inspect(&mut f.probe()).is_none());
    }
    let f = Fixture::new(&[header(), start(FIRST, START)]);
    let mut probe = f.probe();
    probe.hint.run = CodexRun::Resume(id(FIRST));
    assert!(f.inspect(&mut probe).is_none());
    probe.hint.run = CodexRun::New;
    assert!(f.inspect(&mut probe).is_none());
    let mut fresh = header();
    fresh["timestamp"] = json!(START);
    let new = Fixture::new(&[fresh, start(SECOND, START), context(SECOND)]);
    assert!(matches!(new.inspect(&mut probe), Some(Link::Bound(_))));
    f.append(&[start(SECOND, START)]);
    assert!(f.inspect(&mut f.probe()).is_none());
    let future = Fixture::new(&[header(), start(SECOND, "2026-12-12T01:03:03.000Z")]);
    assert!(future.inspect(&mut future.probe()).is_none());
}

#[test]
fn failed_identity_checks_do_not_expose_another_writer_or_parent() {
    let f = Fixture::new(&[
        header(),
        start(SECOND, START),
        context(SECOND),
        task(SECOND, "HIDDEN"),
    ]);
    let now = Instant::now();
    let mut active = viewing(f.call(), now);
    active.calls.push(f.call());
    active.reject_conflicts(&HashSet::new());
    let rejected = tick(&mut active, now);
    assert!(rejected.rows.is_empty());
    assert_eq!(rejected.status, Some(TimelineStatus::Conflict));
    active.calls.push(f.call());
    active.reject_conflicts(&HashSet::new());
    assert!(matches!(active.calls[2].rollout, Link::Conflict(_)));
    let mut other = viewing(f.call(), now);
    other.reject_conflicts(&HashSet::from([id(ID)]));
    assert_eq!(tick(&mut other, now).status, Some(TimelineStatus::Conflict));
    let mut pending = viewing(f.call(), now);
    let mut contender = f.call();
    contender.rollout = Link::new(Some(f.probe().hint), now);
    pending.calls.push(contender);
    pending.reject_conflicts(&HashSet::new());
    assert_eq!(
        tick(&mut pending, now).status,
        Some(TimelineStatus::Conflict)
    );
    let mut false_thread = task(SECOND, "NOT OURS");
    false_thread["payload"]["thread_id"] = json!(FIRST);
    let mut wrong = viewing(f.call(), now);
    f.append(&[false_thread]);
    let refused = tick(&mut wrong, now);
    assert_eq!(refused.status, Some(TimelineStatus::Conflict));
    assert!(refused.rows.is_empty());
}

#[test]
fn concurrent_writer_outside_workspace_never_supplies_another_process_turn() {
    for lost_start in [false, true] {
        let f = Fixture::new(&[header()]);
        let mut a = File::options().append(true).open(&f.path).unwrap();
        let mut b = File::options().append(true).open(&f.path).unwrap();
        if lost_start {
            for row in [
                start(FIRST, START),
                context(FIRST),
                task(FIRST, "OWN"),
                json!({"timestamp":START,"type":"response_item","payload":"x".repeat(300_000)}),
            ] {
                writeln!(a, "{row}").unwrap();
            }
        }
        for row in [
            start(SECOND, START),
            context(SECOND),
            task(SECOND, "OTHER"),
            end(SECOND, "FOREIGN"),
        ] {
            writeln!(b, "{row}").unwrap();
        }
        // B need not be an observed child and may have already exited.
        drop(b);
        writeln!(
            a,
            "{}",
            item(
                FIRST,
                json!({"type":"AgentMessage","content":[{"type":"Text","text":"OWN"}]})
            )
        )
        .unwrap();
        assert_eq!(a.stream_position().unwrap(), f.vnode().len);
        let link = f.inspect(&mut f.probe());
        assert!(
            link.is_none(),
            "reject both a missing prefix and a mismatched writer"
        );
        let mut call = f.unbound_call();
        call.rollout = link.unwrap_or(Link::Conflict(Some(id(ID))));
        let now = Instant::now();
        let mut observer = viewing(call, now);
        let live = tick(&mut observer, now);
        assert_eq!(live.status, Some(TimelineStatus::Conflict));
        assert!(live.rows.is_empty());
        observer.calls[0].ended = Some((now, 42));
        observer.timeline = Some(Reader::new(3, 17, now));
        let late = tick(&mut observer, now);
        assert_eq!(late.status, Some(TimelineStatus::Conflict));
        assert!(late.rows.is_empty());
    }
}

#[test]
fn a_writer_needs_a_second_tagged_record_and_an_unexpired_read_slice() {
    let f = Fixture::new(&[
        header(),
        start(SECOND, START),
        json!({"type":"world_state","payload":{}}),
    ]);
    let mut probe = f.probe();
    let ms = iso_timestamp(START).unwrap();
    assert!(matches!(
        probe.inspect(
            f.vnode(),
            ms * 1000 - 500,
            Path::new(CWD),
            ms + 100,
            Instant::now()
        ),
        Some(Link::Unavailable)
    ));
    assert!(probe.cursor.is_none() && probe.pending.is_none());
    assert!(matches!(f.inspect(&mut probe), Some(Link::Unavailable)));
    assert_eq!(probe.pending.unwrap().0, id(SECOND));
    let offset = probe.cursor.unwrap().0.offset;
    f.append(&[context(SECOND), task(SECOND, "CURRENT")]);
    assert!(matches!(
        probe.inspect(
            f.vnode(),
            ms * 1000 - 500,
            Path::new(CWD),
            ms + 100,
            Instant::now()
        ),
        Some(Link::Unavailable)
    ));
    assert_eq!(probe.cursor.unwrap().0.offset, offset);
    assert!(matches!(f.inspect(&mut probe), Some(Link::Bound(_))));
}

#[test]
fn only_bytes_present_at_the_observed_writer_offset_can_identify_a_turn() {
    let f = Fixture::new(&[header(), start(FIRST, EARLIER), end(FIRST, "OLD")]);
    let before = f.vnode();
    f.append(&[start(SECOND, START), context(SECOND), task(SECOND, "LATER")]);
    let ms = iso_timestamp(START).unwrap();
    let mut probe = f.probe();
    assert!(matches!(
        probe.inspect(
            before,
            ms * 1000 - 500,
            Path::new(CWD),
            ms + 100,
            Instant::now() + SCAN_INTERVAL
        ),
        Some(Link::Unavailable)
    ));
    assert!(matches!(f.inspect(&mut probe), Some(Link::Bound(_))));
    let mut observer = viewing(f.call(), Instant::now());
    let mut round = transcripts::ReadRound::new();
    let key = f.path.to_str().unwrap();
    let max = round.limit(key);
    round.consume(key, max);
    let now = Instant::now();
    observer.tick_details(
        now,
        &|event| {
            let Event::SubcallTimeline(view) = event else {
                panic!("unexpected event")
            };
            assert!(view.items.is_empty());
        },
        &mut round,
    );
    assert_eq!(round.limit(key), 0);
    assert_eq!(tick(&mut observer, now + SCAN_INTERVAL).rows.len(), 1);
}

#[test]
fn hidden_detail_pauses_reading_and_preserves_the_incremental_cursor() {
    let f = Fixture::new(&[
        header(),
        start(SECOND, START),
        context(SECOND),
        task(SECOND, "VISIBLE"),
    ]);
    let now = Instant::now();
    let mut observer = viewing(f.call(), now);
    let first = tick(&mut observer, now);
    assert_eq!(first.status, Some(TimelineStatus::Reading));
    f.append(&[end(SECOND, "ENDED")]);
    observer.detail_hidden = true;
    assert!(observer.detail_deadline().is_none());
    observer.tick_details(
        now + SCAN_INTERVAL,
        &|_| panic!("event while hidden"),
        &mut transcripts::ReadRound::new(),
    );
    observer.detail_hidden = false;
    assert!(observer.detail_deadline().is_some());
    let resumed = tick(&mut observer, now + SCAN_INTERVAL);
    assert_eq!(resumed.status, Some(TimelineStatus::Complete));
    assert_eq!(resumed.rows.len(), 2);
    assert!(observer.detail_deadline().is_none());
    observer.reject_conflicts(&HashSet::from([id(ID)]));
    let invalidated = tick(&mut observer, now + 2 * SCAN_INTERVAL);
    assert!(invalidated.rows.is_empty());
    assert_eq!(invalidated.status, Some(TimelineStatus::Conflict));
}

#[test]
fn only_reported_paths_and_tool_names_leave_the_transcript() {
    let f = Fixture::new(&[
        header(),
        start(SECOND, START),
        context(SECOND),
        task(SECOND, "FIXTURE"),
        item(
            SECOND,
            json!({"type":"FileChange", "changes":{"/a.rs":{"type":"update","unified_diff":"PRIVATE"}},"status":"completed"}),
        ),
        item(
            SECOND,
            json!({"type":"McpToolCall","server":"test","tool":"example","arguments":{"key":"PRIVATE"},"status":"failed","result":{"text":"PRIVATE"}}),
        ),
        item(SECOND, json!({"type":"Reasoning","text":"PRIVATE"})),
        item(SECOND, json!({"type":"ImageView","path":"/preview.png"})),
        end(SECOND, "OK"),
    ]);
    let now = Instant::now();
    let mut observer = viewing(f.call(), now);
    let view = tick(&mut observer, now);
    assert_eq!(
        view.rows,
        [
            (TimelineKind::Task, "FIXTURE".into(), None),
            (TimelineKind::Files, "/a.rs".into(), None),
            (TimelineKind::Tool, "test · example".into(), None),
            (TimelineKind::Tool, "/preview.png".into(), None),
            (TimelineKind::Reply, "OK".into(), None)
        ]
    );
}

#[test]
fn split_records_append_once_replacement_and_truncation_stop() {
    for replace in [false, true] {
        let f = Fixture::new(&[header(), start(SECOND, START), context(SECOND)]);
        let now = Instant::now();
        let mut observer = viewing(f.call(), now);
        let mut file = File::options().append(true).open(&f.path).unwrap();
        let line = task(SECOND, "hello\u{1b}\u{202e}world").to_string();
        file.write_all(&line.as_bytes()[..13]).unwrap();
        assert_eq!(
            tick(&mut observer, now).status,
            Some(TimelineStatus::Waiting)
        );
        writeln!(file, "{}", &line[13..]).unwrap();
        let view = tick(&mut observer, now + SCAN_INTERVAL);
        assert_eq!(view.rows[0].1, "helloworld");
        assert_eq!(tick(&mut observer, now + SCAN_INTERVAL * 2).count, 0);
        if replace {
            fs::rename(&f.path, f._dir.path().join("old")).unwrap();
        }
        fs::write(&f.path, b"NOT OURS\n").unwrap();
        let view = tick(&mut observer, now + SCAN_INTERVAL * 3);
        assert_eq!(view.status, Some(TimelineStatus::Replaced));
        assert!(view.rows.is_empty());
    }
}

#[test]
fn late_open_large_resume_skips_history_and_limits_memory() {
    let f = Fixture::new(&[
        header(),
        json!({"type":"response_item","payload":"x".repeat(2_000_000)}),
        json!({"timestamp":EARLIER,"type":"event_msg","payload":{"type":"task_complete","turn_id":FIRST}}),
        start(SECOND, START),
        context(SECOND),
        task(SECOND, "go"),
    ]);
    let now = Instant::now();
    let mut observer = viewing(f.call(), now);
    f.append(&[json!({"ignored":"x".repeat(300_000)})]);
    for sequence in 0..230 {
        f.append(&[item(
            SECOND,
            json!({"type":"AgentMessage","content":[{"type":"Text","text":format!("{sequence}")}]}),
        )]);
    }
    f.append(&[end(SECOND, &"z".repeat(20_000))]);
    let mut previous = Capture::default();
    for n in 0..15 {
        let view = tick(&mut observer, now + SCAN_INTERVAL * n);
        if view.count > 0 {
            previous = view
        }
        if previous.status == Some(TimelineStatus::Complete) {
            break;
        }
    }
    assert_eq!(previous.status, Some(TimelineStatus::Complete));
    assert_eq!(previous.rows.len(), 200);
    assert_eq!(previous.omitted, 33);
    assert!(previous.rows.last().unwrap().1.ends_with('…'));
    assert!(previous.rows.iter().map(|v| v.1.len()).sum::<usize>() <= 128 * 1024);
}

// Manual acceptance against a real, independently launched parent. The test
// only observes a private temporary fixture. It never starts a CLI, supplies
// credentials, sends input, or prints transcript text.
fn live_parent() -> (PathBuf, Fingerprint) {
    let home = PathBuf::from(std::env::var_os("ANYONE_HOME").unwrap())
        .canonicalize()
        .unwrap();
    assert_eq!(home.parent(), Some(Path::new("/private/tmp")));
    assert_eq!(home.metadata().unwrap().mode() & 0o777, 0o700);
    let pid: i32 = fs::read_to_string(home.join("parent.pid"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let parent = Fingerprint {
        pid,
        started_at: observe::start_time(pid).unwrap().unwrap(),
    };
    assert!(
        observe::open_files(pid)
            .unwrap()
            .unwrap()
            .contains(&home.join("parent.out"))
    );
    (home, parent)
}

#[test]
#[ignore = "isolated ANYONE_HOME with parent.pid, parent.out and expected.txt"]
fn live_codex_turn() {
    use std::time::Duration;
    let (home, parent) = live_parent();
    let marker = fs::read_to_string(home.join("expected.txt")).unwrap();
    let marker = marker.trim();
    let ephemeral = home.join("expect-ephemeral").exists();
    let competing = home.join("expect-conflict").exists();
    assert!(
        marker.len() >= 8
            && marker
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-')
    );
    let roots = std::collections::HashMap::from([(id(ID), Some(parent))]);
    let mut observer = Observer::default();
    let started = Instant::now();
    let mut completed = false;
    let mut task_seen = false;
    let mut last = None;
    loop {
        let now = Instant::now();
        assert!(
            now.duration_since(started) < Duration::from_secs(120),
            "probe timed out"
        );
        let wall_ms = crate::state::model::now().unwrap();
        observer.scan(&roots, now, wall_ms);
        if let Some(call) = observer.calls.first_mut() {
            assert_eq!(call.details.agent, AgentKind::Codex);
            if let Link::Seeking(probe) = &call.rollout {
                assert!(probe.hint.sessions.starts_with(&home));
            }
            if observer.timeline.is_none() {
                observer.timeline = Some(Reader::new(call.id, 17, now));
            }
        } else {
            assert!(
                parent.is_current(),
                "parent exited before a call was observed"
            );
        }
        assert!(observer.calls.len() <= 1);
        let mut round = transcripts::ReadRound::new();
        observer.probe_turns(now, wall_ms, &HashSet::new(), &mut round);
        if let Some(reader) = observer.timeline.as_mut() {
            // Reuse the same capture checks as the synthetic cases.
            assert_eq!(reader.id, 1);
            let view = capture(&mut observer, now, &mut round);
            if let Some(status) = view.status {
                eprintln!(
                    "{:.3}s {status:?} events={} tokens={}",
                    started.elapsed().as_secs_f64(),
                    view.rows.len(),
                    view.tokens.is_some()
                );
                if ephemeral || competing {
                    assert!(
                        view.rows.is_empty() && view.tokens.is_none(),
                        "unexpected body"
                    );
                }
                if !view.rows.is_empty() {
                    assert!(
                        view.rows
                            .iter()
                            .any(|(k, s, _)| *k == TimelineKind::Task && s.contains(marker)),
                        "wrong task"
                    );
                    task_seen = true;
                }
                if status == TimelineStatus::Complete {
                    assert!(
                        view.rows
                            .iter()
                            .any(|(k, s, _)| *k == TimelineKind::Reply && s.trim() == marker),
                        "wrong reply"
                    );
                    assert!(view.tokens.is_some());
                    completed = true;
                }
                last = Some(status);
            }
            if observer.calls[0].ended.is_some()
                && (completed || observer.timeline.as_ref().unwrap().due.is_none())
            {
                break;
            }
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    observer.timeline = Some(Reader::new(1, 17, Instant::now()));
    let late = tick(&mut observer, Instant::now());
    if ephemeral || competing {
        let expected = if competing {
            TimelineStatus::Conflict
        } else {
            TimelineStatus::Unavailable
        };
        assert_eq!(last, Some(expected));
        assert_eq!(late.status, Some(expected));
        assert!(
            late.rows.is_empty() && late.tokens.is_none(),
            "unexpected body"
        );
        eprintln!("verified {expected:?}, no body in live or late view");
        return;
    }
    assert!(completed && task_seen, "no confirmed result: {last:?}");
    assert_eq!(late.status, Some(TimelineStatus::Complete));
    assert!(
        late.rows
            .iter()
            .any(|(k, s, _)| *k == TimelineKind::Reply && s.trim() == marker)
    );
    eprintln!("verified live and late opening, marker matched");
}

// The caller starts a root Agent whose middle invocation runs two overlapping
// Codex commands. Identify each by its own -o destination, never its transcript.
#[test]
#[ignore = "private parent.pid/out, left/right.expected and corresponding -o result files"]
fn live_nested_parallel_turns() {
    let (home, parent) = live_parent();
    let expected = ["left", "right"].map(|name| {
        let marker = fs::read_to_string(home.join(format!("{name}.expected"))).unwrap();
        let marker = marker.trim();
        assert!(
            marker.len() >= 8
                && marker
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        );
        (home.join(format!("{name}.result")), marker.to_owned())
    });
    assert!(expected[0].1 != expected[1].1);
    let roots = std::collections::HashMap::from([(id(ID), Some(parent))]);
    let mut observer = Observer::default();
    let started = Instant::now();
    let mut overlap = false;
    let mut observed = HashSet::new();
    loop {
        let now = Instant::now();
        assert!(started.elapsed().as_secs() < 120, "timed out");
        let wall = crate::state::model::now().unwrap();
        observer.scan(&roots, now, wall);
        assert!(observer.calls.len() <= 3 && observer.overflow().is_empty());
        for call in &observer.calls {
            if let Link::Seeking(probe) = &call.rollout {
                assert!(probe.hint.sessions.starts_with(&home));
            }
        }
        observer.probe_turns(
            now,
            wall,
            &HashSet::new(),
            &mut transcripts::ReadRound::new(),
        );
        let rows = observer.snapshots(now, &[]);
        if rows.len() == 3 {
            let middle = rows
                .iter()
                .find(|row| row.parent_id.is_none())
                .expect("middle");
            assert_ne!(middle.agent_kind, AgentKind::Codex);
            let done = rows.iter().all(|c| c.ended_at_ms != 0);
            overlap |= rows.iter().all(|c| c.ended_at_ms == 0);
            let mut ids = HashSet::new();
            for (path, marker) in &expected {
                let row = rows
                    .iter()
                    .find(|c| c.result_path.as_deref() == path.to_str())
                    .expect("missing output");
                assert_eq!(row.agent_kind, AgentKind::Codex);
                assert_eq!(row.parent_id, Some(middle.id));
                assert!(ids.insert(row.id));
                observer.timeline = Some(Reader::new(row.id, 17, now));
                let view = tick(&mut observer, now);
                for (kind, text, _) in &view.rows {
                    if *kind == TimelineKind::Task {
                        assert!(text.contains(marker), "wrong task");
                        if row.ended_at_ms == 0 {
                            observed.insert(row.id);
                        }
                    }
                    assert!(
                        !expected
                            .iter()
                            .any(|(p, other)| p != path && text.contains(other)),
                        "sibling contamination"
                    );
                }
                if done {
                    assert_eq!(view.status, Some(TimelineStatus::Complete));
                    assert!(
                        view.rows
                            .iter()
                            .any(|(k, text, _)| *k == TimelineKind::Reply && text.trim() == marker)
                    );
                    assert!(fs::read_to_string(path).unwrap().trim() == marker);
                    assert!(observed.contains(&row.id));
                    eprintln!(
                        "verified parent={} child={} live + late + output",
                        middle.pid, row.pid
                    );
                }
            }
            if done {
                assert!(overlap);
                break;
            }
        } else {
            assert!(
                parent.is_current(),
                "parent exited before all calls were observed"
            );
        }
        std::thread::sleep(std::time::Duration::from_secs(1));
    }
}

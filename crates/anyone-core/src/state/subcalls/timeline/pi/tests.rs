use super::*;
use crate::state::{model, subcalls::Observer};
use serde_json::json;
use std::{fs, os::unix::fs::MetadataExt, path::PathBuf, time::Duration};

const ID: &str = "12345678-1111-1234-9876-123456789abc";
const START: i64 = 1_797_101_471_000;

fn events() -> Vec<Value> {
    let messages = [
        json!({"role":"system","content":"PRIVATE SYSTEM"}),
        json!({"role":"user","timestamp":START+3,"content":[{"type":"text","text":"task-111"}]}),
        json!({"role":"assistant","timestamp":START+4,"stopReason":"toolUse","responseId":"a","model":"sol","usage":{"totalTokens":4},
               "content":[{"type":"thinking","thinking":"PRIVATE REASONING"},{"type":"toolCall","name":"bash","id":"b","arguments":{"command":"pwd","other":"PRIVATE"}}]}),
        json!({"role":"toolResult","timestamp":START+5,"toolCallId":"b","isError":false,"content":[{"type":"text","text":"PRIVATE OUTPUT"}]}),
        json!({"role":"assistant","timestamp":START+6,"stopReason":"stop","responseId":"c","model":"sol","thinkingLevel":"low","usage":{"totalTokens":9},
               "content":[{"type":"text","text":"answer-111","textSignature":"PRIVATE META"}]}),
    ];
    let mut rows = vec![
        json!({"type":"session","version":3,"id":ID,"timestamp":"2026-12-11T02:00:00.000Z","cwd":"/work"}),
        json!({"type":"agent_start"}),
        json!({"type":"turn_start"}),
    ];
    for msg in &messages {
        rows.push(json!({"type":"message_end","message":msg}));
    }
    rows.push(json!({"type":"agent_end","messages":messages,"willRetry":false}));
    rows.push(json!({"type":"agent_settled","aborted":false}));
    rows
}

fn encode(rows: &[Value]) -> Vec<u8> {
    rows.iter()
        .flat_map(|r| {
            let mut line = serde_json::to_vec(r).unwrap();
            line.push(b'\n');
            line
        })
        .collect()
}
fn parse(rows: &[Value]) -> Option<Content> {
    completed(
        &encode(rows),
        START,
        START + 10,
        Instant::now() + Duration::from_secs(1),
    )
}

#[test]
fn resume_requires_a_fresh_user_message_and_a_complete_single_batch() {
    let rows = events();
    let header =
        |data: &[Value], start| live_header(&encode(data), Path::new("/work"), start, START + 10);
    assert!(header(&rows[..4], START).is_none());
    assert!(header(&rows[..5], START).is_some());
    assert!(header(&rows, START + 4).is_none());
    assert!(live_header(&encode(&rows), Path::new("/other"), START, START + 8).is_none());
    let visible = parse(&rows).unwrap();
    assert_eq!(visible.tokens, Some(13));
    assert_eq!(visible.model.as_deref(), Some("sol"));
    assert_eq!(visible.effort.as_deref(), Some("low"));
    assert_eq!(
        visible
            .items
            .iter()
            .map(|e| e.text.as_str())
            .collect::<Vec<_>>(),
        ["task-111", "pwd", "answer-111"]
    );
    assert_eq!(visible.items[1].succeeded, Some(true));
    for i in 1..rows.len() {
        assert!(parse(&rows[..i]).is_none());
    }
    let mut appended = rows.clone();
    appended.extend(events());
    assert!(parse(&appended).is_none());
    let mut aborted = rows.clone();
    aborted.last_mut().unwrap()["aborted"] = json!(true);
    assert!(parse(&aborted).is_none());
    let mut mismatched = rows;
    mismatched[7]["message"]["content"][0]["text"] = json!("other reply");
    assert!(parse(&mismatched).is_none());
}

#[test]
fn replacement_truncation_and_changes_before_open_never_reveal_another_run() {
    let tmp = tempfile::tempdir_in("/tmp").unwrap();
    let path = tmp.path().join("events");
    let bytes = encode(&events());
    fs::write(&path, &bytes).unwrap();
    let meta = fs::metadata(&path).unwrap();
    let file = OutputFile {
        path: path.clone(),
        device: meta.dev(),
        inode: meta.ino(),
        len: meta.len(),
    };
    let key = RandomState::new();
    let mut log = PiLog::new(Instant::now());
    log.started_ms = START;
    log.ended_ms = START + 10;
    log.anchor = Some(Anchor {
        file,
        session: Uuid::new(ID.as_bytes().try_into().unwrap()).unwrap(),
        prefix: key.hash_one(&bytes),
        length: bytes.len(),
        key,
        seal: Some(meta.into()),
    });
    let mut round = transcripts::ReadRound::new();
    let path_str = path.to_str().unwrap();
    round.consume(path_str, round.limit(path_str));
    assert!(matches!(log.read(&mut round), Err(TimelineStatus::Waiting)));
    assert!(log.read(&mut transcripts::ReadRound::new()).is_ok());
    let altered = String::from_utf8(bytes.clone())
        .unwrap()
        .replace("111", "222");
    fs::write(&path, altered).unwrap();
    log.anchor.as_mut().unwrap().seal = Some(fs::metadata(&path).unwrap().into());
    assert!(matches!(
        log.read(&mut transcripts::ReadRound::new()),
        Err(TimelineStatus::Replaced)
    ));
    fs::write(&path, b"").unwrap();
    assert!(matches!(
        log.read(&mut transcripts::ReadRound::new()),
        Err(TimelineStatus::Replaced)
    ));
    fs::rename(&path, tmp.path().join("old")).unwrap();
    fs::write(&path, &bytes).unwrap();
    assert!(matches!(
        log.read(&mut transcripts::ReadRound::new()),
        Err(TimelineStatus::Replaced)
    ));
}

#[test]
fn unverified_processes_shared_files_and_competing_ids_never_enable_event_logs() {
    use crate::agents::AgentKind;
    use crate::observe::processes::{Candidate, Details};

    let now = Instant::now();
    let owner = crate::io::new_uuid().unwrap();
    let session = Uuid::new(ID.as_bytes().try_into().unwrap()).unwrap();
    let add = |observer: &mut Observer, pid, verified, inode| {
        let candidate = Candidate {
            verified_descendant: verified,
            details: Details {
                agent: AgentKind::Pi,
                model: None,
                effort: None,
                cwd: Some("/work".into()),
                output: None,
            },
            stdout: None,
            rollout: None,
        };
        let process = Fingerprint {
            pid,
            started_at: START * 1000,
        };
        assert!(observer.insert(owner, process, candidate, vec![], now, START));
        let call = observer.calls.last_mut().unwrap();
        let file = OutputFile {
            path: "/work/log".into(),
            device: 1,
            inode,
            len: 9,
        };
        call.stdout = Some(file.clone());
        if let Some(log) = call.pi_log.as_mut() {
            log.anchor = Some(Anchor {
                file,
                session,
                key: RandomState::new(),
                prefix: 0,
                length: 9,
                seal: None,
            });
        }
    };
    let mut observer = Observer::default();
    add(&mut observer, -100, false, 1);
    assert!(observer.calls[0].pi_log.is_none());
    add(&mut observer, -101, true, 1);
    assert!(observer.calls[1].pi_log.is_some());
    observer.reject_shared_outputs(&HashSet::new());
    assert!(observer.calls[1].pi_log.is_none());
    add(&mut observer, -102, true, 2);
    add(&mut observer, -103, true, 3);
    observer.reject_shared_outputs(&HashSet::new());
    assert!(observer.calls.iter().all(|c| c.pi_log.is_none()));
    add(&mut observer, -104, true, 4);
    observer.reject_shared_outputs(&HashSet::from([session]));
    assert!(observer.calls.iter().all(|c| c.pi_log.is_none()));
}

// A private CLI fixture writes a distinct regular output file per child.
// Run only on demand; never spawns a CLI or logs the user's content.
#[test]
#[ignore = "private parent.pid/out and one <name>.expected file per pi stdout"]
fn live_pi_events() {
    let home = PathBuf::from(std::env::var_os("ANYONE_HOME").unwrap())
        .canonicalize()
        .unwrap();
    assert_eq!(home.parent(), Some(Path::new("/private/tmp")));
    assert_eq!(home.metadata().unwrap().mode() & 0o777, 0o700);
    let pid = fs::read_to_string(home.join("parent.pid"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let parent = Fingerprint {
        pid,
        started_at: crate::observe::start_time(pid).unwrap().unwrap(),
    };
    assert!(
        crate::observe::open_files(pid)
            .unwrap()
            .unwrap()
            .contains(&home.join("parent.out"))
    );
    let mut expected = HashMap::new();
    for file in fs::read_dir(&home).unwrap().filter_map(Result::ok) {
        let path = file.path();
        if path.extension().is_some_and(|e| e == "expected") {
            let text = fs::read_to_string(&path).unwrap();
            let marker = text.trim();
            assert!(
                marker.len() >= 8
                    && marker
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            );
            expected.insert(path.with_extension("out"), marker.to_owned());
        }
    }
    assert!(!expected.is_empty() && expected.len() <= 4);
    let roots = HashMap::from([(crate::io::new_uuid().unwrap(), Some(parent))]);
    let mut observer = Observer::default();
    let started = Instant::now();
    let mut anchored = HashSet::new();
    loop {
        let now = Instant::now();
        assert!(started.elapsed().as_secs() < 120);
        let wall = model::now().unwrap();
        observer.scan(&roots, now, wall);
        observer.probe_turns(
            now,
            wall,
            &HashSet::new(),
            &mut transcripts::ReadRound::new(),
        );
        for call in &observer.calls {
            if let Some(a) = call.pi_log.as_ref().and_then(|log| log.anchor.as_ref()) {
                assert!(expected.contains_key(&a.file.path));
                if anchored.insert(call.id) {
                    eprintln!(
                        "observed PID {} in {}ms",
                        call.process.pid,
                        started.elapsed().as_millis()
                    );
                }
            }
        }
        if observer.calls.len() == expected.len()
            && observer.calls.iter().all(|c| c.ended.is_some())
        {
            break;
        }
        assert!(
            parent.is_current() || observer.calls.len() == expected.len(),
            "missed a child"
        );
        std::thread::sleep(SCAN_INTERVAL);
    }
    let mut covered = HashSet::new();
    for call in &observer.calls {
        let path = &call.stdout.as_ref().unwrap().path;
        let marker = &expected[path];
        let log = call.pi_log.as_ref().expect("shared output");
        let content = log
            .read(&mut transcripts::ReadRound::new())
            .expect("unverified events");
        assert!(
            content
                .items
                .iter()
                .any(|item| item.kind == TimelineKind::Task && item.text.contains(marker))
        );
        assert!(
            content
                .items
                .iter()
                .any(|item| item.kind == TimelineKind::Reply && item.text.trim() == marker)
        );
        assert!(!content.items.iter().any(|item| {
            expected
                .values()
                .any(|other| other != marker && item.text.contains(other))
        }));
        assert!(covered.insert(path));
        eprintln!(
            "verified PID {}, items={}, token total present={}",
            call.process.pid,
            content.items.len(),
            content.tokens.is_some()
        );
    }
    assert_eq!(covered.len(), expected.len());
}

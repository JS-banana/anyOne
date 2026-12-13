use super::*;
use crate::state::model;
use serde_json::json;
use std::{collections::HashMap, io::Write, os::unix::fs::symlink};

const ID: &str = "12345678-1234-1234-9876-123456789abc";
const DATE: &str = "2024-12-11T00:00:00Z";

fn id() -> Uuid {
    Uuid::new(ID.as_bytes().try_into().unwrap()).unwrap()
}

fn rows() -> Vec<Value> {
    vec![
        json!({"type":"USER_INPUT","source":"USER_EXPLICIT","status":"DONE","created_at":DATE,"step_index":2,
               "content":"<USER_REQUEST>\nonly this task\n</USER_REQUEST>\n<ADDITIONAL_METADATA>PRIVATE</ADDITIONAL_METADATA>"}),
        json!({"type":"SYSTEM_MESSAGE","status":"DONE","created_at":DATE,"step_index":3,"content":"PRIVATE policy"}),
        json!({"type":"PLANNER_RESPONSE","source":"MODEL","status":"DONE","created_at":DATE,"step_index":4,"model":"neon",
            "input_tokens":123,"output_tokens":54,"cache_read_tokens":74,"content":"only this reply\n","thinking":"PRIVATE thoughts"}),
    ]
}
fn output() -> Value {
    json!({"conversation_id":ID,"status":"SUCCESS","response":"only this reply","num_turns":12,
           "usage":{"total_tokens":45678}})
}
fn encode(records: &[Value]) -> Vec<u8> {
    let mut v = Vec::new();
    for row in records {
        writeln!(v, "{row}").unwrap();
    }
    v
}

#[test]
fn only_the_current_public_request_and_matching_final_reply_are_visible() {
    let task = RequestKey::new("only this task");
    let at = iso_timestamp(DATE).unwrap();
    let run = |rows: &[Value], result: &Value| {
        batch(rows, 2, &task, at + 723, at + 5000)?.content(id(), result)
    };
    let rows = rows();
    let visible = run(&rows, &output()).unwrap();
    assert_eq!(visible.tokens, Some(177));
    assert_eq!(
        visible
            .items
            .iter()
            .map(|i| i.text.as_str())
            .collect::<Vec<_>>(),
        ["only this task", "only this reply"]
    );
    assert!(batch(&rows, 2, &task, at + 1000, at + 5000).is_none());
    assert!(batch(&rows, 1, &task, at, at + 5000).is_none());
    for (index, field, value) in [
        (0, "source", json!("SYSTEM")),
        (
            0,
            "content",
            json!("<USER_REQUEST>\nother task\n</USER_REQUEST>"),
        ),
        (1, "type", json!("USER_INPUT")),
        (1, "step_index", json!(2)),
        (2, "status", json!("ERROR")),
        (2, "step_index", json!(8)),
        (2, "source", json!("SYSTEM")),
        (2, "tool_calls", json!([{"name":"PRIVATE"}])),
        (2, "created_at", json!("2026-12-13T13:00:00Z")),
    ] {
        let mut bad = rows.clone();
        bad[index][field] = value;
        assert!(run(&bad, &output()).is_none(), "{index} {field}");
    }
    for (field, value) in [
        ("status", "ERROR"),
        ("conversation_id", "92345678-1234-1234-9876-123456789abc"),
        ("response", "unrelated"),
        ("error", "PRIVATE"),
    ] {
        let mut bad = output();
        bad[field] = json!(value);
        assert!(run(&rows, &bad).is_none());
    }
    let mut two = rows.clone();
    two.extend(rows.clone());
    assert!(run(&two, &output()).is_none());
    assert!(run(&rows[..2], &output()).is_none());
    let mut new = vec![rows[0].clone(), rows[2].clone()];
    new[0]["step_index"] = json!(0);
    new[1]["step_index"] = json!(1);
    assert!(
        batch(&new, 0, &task, at, at + 1000)
            .unwrap()
            .content(id(), &output())
            .is_some()
    );
}

#[test]
fn resume_pins_the_old_boundary_and_the_verified_interval() {
    let tmp = tempfile::tempdir_in("/tmp").unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let path = transcript(&root, id()).unwrap();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let before = encode(&[json!({"status":"DONE","step_index":1,"content":"previous"})]);
    fs::write(&path, &before).unwrap();
    let observed = micros(path.metadata().unwrap().modified()).unwrap();
    let key = RandomState::new();
    let round = transcripts::ReadRound::new;
    assert!(Cursor::previous(&root, id(), observed, &key, &mut round()).is_err());
    let prev = Cursor::previous(&root, id(), observed + 1, &key, &mut round()).unwrap();
    assert_eq!(prev.index, 2);
    let bytes = encode(&rows());
    fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap()
        .write_all(&bytes)
        .unwrap();
    let file = ordinary(&path).unwrap().0;
    prev.matches(&file, &key, &mut round()).unwrap();
    let result = root.join("out");
    fs::write(&result, output().to_string()).unwrap();
    let output = ordinary(&result).unwrap().0;
    let now = Instant::now();
    let at = iso_timestamp(DATE).unwrap();
    let mut watch = Watch {
        root,
        request: RequestKey::new("only this task"),
        started: at * 1000,
        next: None,
        expires: now + WATCH,
        database: None,
        cursor: Some(prev),
        output,
        seen: Some(Observed {
            file: file.clone(),
            hash: key.hash_one(&bytes),
            at,
            receipt: Some(key.hash_one(fs::read(&result).unwrap())),
        }),
        key,
        approved: false,
    };
    let mut limited = round();
    let name = path.to_str().unwrap();
    limited.consume(name, limited.limit(name));
    assert!(matches!(watch.verify(id(), &mut limited), Err(Waiting)));
    watch.verify(id(), &mut round()).unwrap();
    let saved = fs::read(&result).unwrap();
    fs::write(
        &result,
        String::from_utf8(saved.clone())
            .unwrap()
            .replace("only", "that"),
    )
    .unwrap();
    assert!(matches!(watch.verify(id(), &mut round()), Err(Replaced)));
    fs::write(&result, saved).unwrap();
    watch.approved = true;
    fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap()
        .write_all(b"next turn\n")
        .unwrap();
    assert_eq!(watch.verify(id(), &mut round()).unwrap().items.len(), 2);
    assert!(watch.finish(now, model::now().unwrap()).is_none());
    fs::write(&path, [before.as_slice(), &bytes].concat()).unwrap();
    let mut changed = before.clone();
    changed[0] = b'[';
    fs::write(&path, [changed.as_slice(), &bytes].concat()).unwrap();
    assert!(
        watch
            .cursor
            .as_ref()
            .unwrap()
            .matches(&file, &watch.key, &mut round())
            .is_err()
    );
    fs::write(
        &path,
        [
            before.as_slice(),
            String::from_utf8(bytes.clone())
                .unwrap()
                .replace("only", "that")
                .as_bytes(),
        ]
        .concat(),
    )
    .unwrap();
    assert!(matches!(watch.verify(id(), &mut round()), Err(Replaced)));
    fs::write(&path, [before.as_slice(), &bytes].concat()).unwrap();
    use crate::{
        agents::AgentKind,
        observe::processes::{Candidate, Details},
    };
    let mut reader = Observer::default();
    assert!(reader.insert(
        crate::io::new_uuid().unwrap(),
        Fingerprint {
            pid: -101,
            started_at: 1
        },
        Candidate {
            details: Details {
                agent: AgentKind::Agy,
                model: None,
                effort: None,
                cwd: Some("/work".into()),
                output: None
            },
            stdout: None,
            rollout: None,
            agy: None
        },
        vec![],
        now,
        1
    ));
    let call = &mut reader.calls[0];
    call.ended = Some((now, 1));
    call.agy_log = Some(Box::new(AgyLog {
        claims: vec![id()],
        watch: Some(watch),
    }));
    assert!(call.snapshot(now).event_log);
    let call_id = call.id;
    reader.timeline = Some(super::super::Reader::new(call_id, 1, now));
    // Running out of the shared file budget must not invalidate an
    // otherwise verified receipt. Reopening starts a fresh verification.
    for attempt in 0..3 {
        let mut budget = round();
        budget.consume(name, budget.limit(name));
        assert!(!reader.tick_timeline(
            now + Duration::from_secs(attempt),
            &|event| {
                if let crate::state::Event::SubcallTimeline(view) = event {
                    assert!(view.items.is_empty());
                }
            },
            &mut budget
        ));
    }
    assert_eq!(
        reader.timeline.as_ref().unwrap().last_status,
        Some(Unavailable)
    );
    assert!(reader.calls[0].snapshot(now).event_log);
    reader.timeline = Some(super::super::Reader::new(call_id, 2, now));
    assert!(!reader.tick_timeline(now, &|_| {}, &mut round()));
    assert_eq!(
        reader.timeline.as_ref().unwrap().last_status,
        Some(TimelineStatus::Complete)
    );

    fs::rename(&path, path.with_extension("old")).unwrap();
    fs::write(&path, [before.as_slice(), &bytes].concat()).unwrap();
    let log = reader.calls[0].agy_log.as_ref().unwrap();
    assert!(matches!(log.read(&mut round()), Err(Replaced)));
    fs::remove_file(&path).unwrap();
    symlink(path.with_extension("old"), &path).unwrap();
    assert!(ordinary(&path).is_none());
    reader.timeline = Some(super::super::Reader::new(call_id, 3, now));
    let revoked = reader.tick_timeline(
        now,
        &|event| {
            if let crate::state::Event::SubcallTimeline(view) = event {
                assert_eq!(view.status, TimelineStatus::Replaced);
                assert!(view.items.is_empty());
            }
        },
        &mut round(),
    );
    assert!(revoked);
    assert!(!reader.calls[0].snapshot(now).event_log);
    assert!(
        reader.calls[0]
            .agy_log
            .as_ref()
            .unwrap()
            .read(&mut round())
            .is_err()
    );
}

#[test]
fn shared_outputs_and_repeated_competing_resumes_keep_their_claims() {
    use crate::{
        agents::AgentKind,
        observe::processes::{Candidate, Details},
    };
    let now = Instant::now();
    let owner = crate::io::new_uuid().unwrap();
    let mut observer = Observer::default();
    let add = |o: &mut Observer, claim: Uuid, inode| {
        let candidate = Candidate {
            details: Details {
                agent: AgentKind::Agy,
                model: None,
                effort: None,
                cwd: Some("/work".into()),
                output: None,
            },
            stdout: None,
            rollout: None,
            agy: None,
        };
        let process = Fingerprint {
            pid: -100 - o.calls.len() as i32,
            started_at: 1000,
        };
        assert!(o.insert(owner, process, candidate, vec![], now, 1));
        let c = o.calls.last_mut().unwrap();
        let file = OutputFile {
            path: "/work/result".into(),
            device: 1,
            inode,
            len: 8,
        };
        let watch = Watch {
            root: "/work".into(),
            request: RequestKey::new("task"),
            started: 1000,
            next: None,
            expires: now + WATCH,
            database: None,
            cursor: None,
            output: file,
            seen: None,
            key: RandomState::new(),
            approved: false,
        };
        c.agy_log = Some(Box::new(AgyLog {
            claims: vec![claim],
            watch: Some(watch),
        }));
    };
    // The previous process was first observed gone on the very scan
    // which discovered the other one. The second may have started earlier.
    for (start, overlap) in [(15_000, true), (20_999, true), (21_000, false)] {
        observer.calls.clear();
        add(&mut observer, id(), 1);
        let first = &mut observer.calls[0];
        first.ended = Some((now, 20));
        first
            .agy_log
            .as_mut()
            .unwrap()
            .watch
            .as_mut()
            .unwrap()
            .approved = true;
        add(&mut observer, id(), 2);
        observer.calls[1].process.started_at = start;
        // The competing explicit resume is known even when its flags or
        // output cannot authorize displaying that competitor's body.
        let log = observer.calls[1].agy_log.as_mut().unwrap();
        log.watch = None;
        // Also cover conflicting repeated ID flags. The first explicit
        // ID must still count even when another follows it.
        log.claims.push(crate::io::new_uuid().unwrap());
        assert_eq!(observer.reject_agy_conflicts(&HashSet::new()), overlap);
        assert_eq!(observer.calls[0].snapshot(now).event_log, !overlap);
    }
    observer.calls.clear();
    for inode in 1..=3 {
        add(&mut observer, id(), inode);
        observer.reject_agy_conflicts(&HashSet::new());
        if inode > 1 {
            assert!(observer.calls.iter().all(|c| {
                c.agy_log
                    .as_ref()
                    .is_some_and(|log| log.claims == [id()] && log.watch.is_none())
            }));
        }
    }
    observer.calls.clear();
    add(&mut observer, id(), 1);
    add(&mut observer, crate::io::new_uuid().unwrap(), 1);
    observer.reject_agy_conflicts(&HashSet::new());
    assert!(
        observer
            .calls
            .iter()
            .all(|c| c.agy_log.as_ref().unwrap().watch.is_none())
    );
    // A log-only invocation can still share the original output after agy
    // changes fd 1. It must not have to request events to block the claim.
    observer.calls.clear();
    add(&mut observer, id(), 1);
    let output = observer.calls[0]
        .agy_log
        .as_ref()
        .unwrap()
        .watch
        .as_ref()
        .unwrap()
        .output
        .clone();
    add(&mut observer, crate::io::new_uuid().unwrap(), 2);
    observer.calls[1].agy_log = None;
    observer.calls[1].details.agent = AgentKind::Pi;
    observer.calls[1].stdout = Some(output);
    observer.reject_agy_conflicts(&HashSet::new());
    assert!(observer.calls[0].agy_log.as_ref().unwrap().watch.is_none());

    observer.calls.clear();
    add(&mut observer, id(), 1);
    observer.reject_agy_conflicts(&HashSet::from([id()]));
    assert!(observer.calls[0].agy_log.as_ref().unwrap().watch.is_none());
}

// Reproduce the CLI's descriptor handoff without launching an Agent: fd 1
// becomes a log, the DB closes, then the saved output receives the result.
#[test]
fn output_must_come_from_the_original_handle_while_the_writer_is_alive() {
    use std::{
        io::Read,
        process::{Command, Stdio},
    };
    let tmp = tempfile::tempdir_in("/tmp").unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let exe = root.join("agy");
    let source = root.join("fixture.c");
    fs::write(
        &source,
        r#"
#include <fcntl.h>
#include <stdio.h>
#include <unistd.h>
int main(int argc, char **argv) {
    char byte;
    write(2,"0",1);
    if (read(0,&byte,1)!=1) return 1;
    int out=fcntl(1,F_DUPFD,17), log=open("log",O_CREAT|O_WRONLY,0600);
    if (out<0 || dup2(log,1)<0) return 2;
    int db=open(argv[1],O_CREAT|O_RDWR,0600);
    if (db<0) return 3;
    write(2,"1",1);
    if (read(0,&byte,1)!=1) return 4;
    close(db);
    write(2,"2",1);
    if (read(0,&byte,1)!=1) return 5;
    dprintf(out,"%s",argv[2]);
    write(2,"3",1);
    read(0,&byte,1);
    return 0;
}
"#,
    )
    .unwrap();
    assert!(
        Command::new("/usr/bin/cc")
            .arg(&source)
            .arg("-o")
            .arg(&exe)
            .status()
            .unwrap()
            .success()
    );
    let db = root.join("conversations").join(format!("{ID}.db"));
    fs::create_dir(db.parent().unwrap()).unwrap();
    let path = transcript(&root, id()).unwrap();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let out = root.join("result.json");
    let mut child = Command::new(exe)
        .arg(db)
        .arg(output().to_string())
        .args(["--agent", "custom", "-print", "task", "--r", ID])
        .current_dir(&root)
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .stdout(fs::File::create(&out).unwrap())
        .spawn()
        .unwrap();
    let mut commands = child.stdin.take().unwrap();
    let mut progress = child.stderr.take().unwrap();
    let mut next = |step: u8| {
        if step != b'0' {
            commands.write_all(&[step]).unwrap();
        }
        let mut byte = [0];
        progress.read_exact(&mut byte).unwrap();
        assert_eq!(byte[0], step);
    };
    next(b'0');
    let pid = child.id() as i32;
    let process = Fingerprint {
        pid,
        started_at: crate::observe::start_time(pid).unwrap().unwrap(),
    };
    let now = Instant::now();
    // Read the native competitor's arguments through the production path.
    // These options reserve an ID without authorizing any event text.
    use crate::observe::processes::{InvocationArgs, Source};
    let owner = crate::io::new_uuid().unwrap();
    let (_, candidate) = InvocationArgs::new()
        .unwrap()
        .read(pid, Source::Descendant(owner))
        .unwrap()
        .unwrap();
    let mut competing = Observer::default();
    assert!(competing.insert(
        owner,
        process,
        candidate,
        Vec::new(),
        now,
        model::now().unwrap()
    ));
    let other = competing.calls[0].agy_log.as_ref().unwrap();
    assert_eq!(other.claims, [id()]);
    assert!(other.watch.is_none());
    let mut watch = Watch::start(
        root,
        RequestKey::new("only this task"),
        &ordinary(&out).unwrap().0,
        process,
        now,
    )
    .unwrap();
    let at = iso_timestamp(DATE).unwrap();
    watch.started = at * 1000;
    let mut claim = Vec::new();
    let mut rows = rows();
    for (n, r) in rows.iter_mut().enumerate() {
        r["step_index"] = json!(n);
    }
    let sample = |w: &mut Watch, claim: &mut Vec<Uuid>| {
        let mut round = transcripts::ReadRound::new();
        round.deadline = Instant::now() + Duration::from_secs(1);
        w.probe(claim, process, now, at + 2000, &mut round)
    };
    next(b'1');
    assert!(matches!(
        watch.handles(process, Instant::now() - Duration::from_millis(2)),
        Err(Waiting)
    ));
    fs::write(&path, encode(&rows[..2])).unwrap();
    sample(&mut watch, &mut claim).unwrap();
    assert_eq!(claim, [id()]);
    assert!(watch.seen.as_ref().unwrap().receipt.is_none());
    next(b'2');
    fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap()
        .write_all(&encode(&rows[2..]))
        .unwrap();
    assert_eq!(sample(&mut watch, &mut claim), Err(Waiting));
    assert!(watch.finish(now, model::now().unwrap()).is_none());
    next(b'3');
    sample(&mut watch, &mut claim).unwrap();
    assert!(watch.seen.as_ref().unwrap().receipt.is_some());
    commands.write_all(b"x").unwrap();
    assert!(child.wait().unwrap().success());
    watch.finish(now, model::now().unwrap()).unwrap();
    assert_eq!(
        watch
            .verify(id(), &mut transcripts::ReadRound::new())
            .unwrap()
            .items
            .len(),
        2
    );
}

#[test]
#[ignore = "private agy fixture with parent.pid, parent.out, and one expected marker"]
fn live_agy_events() {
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
    let marker = fs::read_to_string(home.join("expected")).unwrap();
    let marker = marker.trim();
    assert!(
        marker.len() >= 8
            && marker
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    );
    let roots = HashMap::from([(crate::io::new_uuid().unwrap(), Some(parent))]);
    let mut observer = Observer::default();
    let started = Instant::now();
    let mut scan = started;
    let mut last = None;
    loop {
        let now = Instant::now();
        assert!(started.elapsed().as_secs() < 80);
        let wall = model::now().unwrap();
        if now >= scan {
            observer.scan(&roots, now, wall);
            scan = now + Duration::from_secs(1);
        }
        observer.probe_agy(
            now,
            wall,
            &HashSet::new(),
            &mut transcripts::ReadRound::new(),
        );
        assert!(observer.calls.len() <= 1);
        if let Some(c) = observer.calls.first() {
            let log = c.agy_log.as_ref().expect("missing arguments");
            let w = log.watch.as_ref().expect("evidence rejected");
            let stage = (
                w.cursor.is_some(),
                w.database.is_some(),
                w.seen.is_some(),
                w.seen.as_ref().is_some_and(|v| v.receipt.is_some()),
                log.available(),
            );
            if last != Some(stage) {
                eprintln!(
                    "observed PID {} {}ms (resume cursor, database, request, reply, verified) {:?}",
                    c.process.pid,
                    started.elapsed().as_millis(),
                    stage
                );
                last = Some(stage);
            }
            if c.ended.is_some() && log.deadline().is_none() {
                break;
            }
        } else {
            assert!(parent.is_current(), "missed agy");
        }
        let next = observer.agy_deadline().map_or(scan, |t| t.min(scan));
        std::thread::sleep(next.saturating_duration_since(Instant::now()));
    }
    let log = observer.calls[0].agy_log.as_ref().unwrap();
    let content = log
        .read(&mut transcripts::ReadRound::new())
        .expect("unverified");
    assert_eq!(content.items.len(), 2);
    assert!(
        content.items[0].kind == TimelineKind::Task
            && content.items[0].text == format!("Only reply {marker}. No tools or files.")
    );
    assert!(content.items[1].kind == TimelineKind::Reply && content.items[1].text == marker);
    eprintln!(
        "verified one pair, usage present {}",
        content.tokens.is_some()
    );
}

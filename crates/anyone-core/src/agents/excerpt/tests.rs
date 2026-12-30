use super::*;
use serde_json::{Value, json};
use std::{cell::Cell, fs, os::unix::fs::PermissionsExt};

const CODEX: &str = include_str!("../../../tests/fixtures/transcripts/codex.rollout.jsonl");
const CLAUDE: &str = include_str!("../../../tests/fixtures/transcripts/claude.jsonl");
const NOISE: &str = include_str!("../../../tests/fixtures/transcripts/claude-noise.jsonl");
const PI: &str = include_str!("../../../tests/fixtures/transcripts/pi.jsonl");
const AGY: &str = include_str!("../../../tests/fixtures/transcripts/agy.transcript.jsonl");

fn fixture(kind: AgentKind, data: &str) -> (tempfile::TempDir, Source) {
    let temp = crate::test_support::temp();
    let base = temp.path().canonicalize().unwrap();
    let row: Value = serde_json::from_str(data.lines().next().unwrap()).unwrap();
    let (id, cwd, path) = match kind {
        AgentKind::Claude => {
            let id = row["sessionId"].as_str().unwrap();
            let cwd = data
                .lines()
                .find_map(|line| {
                    let entry: Value = serde_json::from_str(line).unwrap();
                    entry["cwd"].as_str().map(str::to_owned)
                })
                .unwrap();
            (id, cwd, base.join(format!("projects/demo/{id}.jsonl")))
        }
        AgentKind::Pi => {
            let id = row["id"].as_str().unwrap();
            (
                id,
                row["cwd"].as_str().unwrap().to_owned(),
                base.join(format!("sessions/one/2026_{id}.jsonl")),
            )
        }
        AgentKind::Codex => {
            let id = row["payload"]["id"].as_str().unwrap();
            (
                id,
                row["payload"]["cwd"].as_str().unwrap().to_owned(),
                base.join(format!("sessions/2026/12/30/rollout-test-{id}.jsonl")),
            )
        }
        AgentKind::Agy => {
            let id = "b6901fb1-7dc6-4513-81dd-3ca054a5f8b7";
            fs::create_dir(base.join("conversations")).unwrap();
            fs::write(base.join(format!("conversations/{id}.db")), b"db").unwrap();
            (id, "/demo".into(), agy_transcript(&base, id).unwrap())
        }
        AgentKind::Shell => unreachable!(),
    };
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, data).unwrap();
    let position = open(&path).unwrap().1.position;
    (
        temp,
        Source {
            kind,
            vendor: id.to_owned(),
            cwd,
            database: (kind == AgentKind::Agy).then(|| {
                (
                    1,
                    open(&base.join(format!("conversations/{id}.db")))
                        .unwrap()
                        .1
                        .position,
                )
            }),
            directory: base,
            path,
            position,
        },
    )
}

fn read(source: &Source) -> Result<Vec<Turn>, Problem> {
    source.read(|| false, |_| Ok(()))
}

#[test]
fn real_primary_transcripts_have_only_proven_human_turns() {
    let (_temp, codex) = fixture(AgentKind::Codex, CODEX);
    let turns = read(&codex).unwrap();
    assert_eq!(turns.len(), 1);
    assert_eq!(turns[0].prompt, "Reply with exactly: ok");
    assert!(turns[0].time_ms.is_some() && turns[0].reply.is_none());
    let (_temp, claude) = fixture(AgentKind::Claude, CLAUDE);
    let turns = read(&claude).unwrap();
    assert_eq!(turns.len(), 3);
    assert!(turns[0].prompt.starts_with("What exact word"));
    assert!(turns[1].prompt.starts_with("Run exactly this bash"));
    assert_eq!(turns[2].prompt, "Reply with exactly: ok");
    assert!(turns.iter().all(|t| t.reply.is_none()));
    let (_temp, noise) = fixture(AgentKind::Claude, NOISE);
    let turns = read(&noise).unwrap();
    assert_eq!(turns.len(), 1);
    assert_eq!(turns[0].prompt, "  这里的上下键能不能\n换个箭头  ");
    let (_temp, pi) = fixture(AgentKind::Pi, PI);
    let turns = read(&pi).unwrap();
    assert_eq!(turns.len(), 2);
    assert!(turns[0].reply.is_none());
    assert_eq!(turns[1].reply.as_deref(), Some("ok"));
    let (_temp, agy) = fixture(AgentKind::Agy, AGY);
    let turns = read(&agy).unwrap();
    assert_eq!(turns.len(), 2);
    assert_eq!(turns[0].prompt, "Run the shell command: ls docs");
    assert!(turns[0].reply.is_none());
    assert_eq!(turns[1].prompt, "Reply with exactly: ok");
    assert_eq!(turns[1].reply.as_deref(), Some("ok"));
}

fn data(rows: &[Value]) -> String {
    rows.iter().map(|r| format!("{r}\n")).collect()
}

#[test]
fn codex_uses_the_final_answer_on_the_same_user_turn_only() {
    let (_temp, source) = fixture(AgentKind::Codex, CODEX);
    let mut rows: Vec<Value> = CODEX
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect();
    let mut end = rows.pop().unwrap();
    end["payload"]["error"] = Value::Null;
    end["payload"]["last_agent_message"] = json!("visible final");
    let input = rows.last().unwrap().clone();
    rows.push(input.clone());
    rows.push(json!({"type":"response_item","payload":{"role":"assistant","phase":"commentary","content":[{"type":"output_text","text":"not final"}]}}));
    rows.push(end);
    let render = |items: &[Value]| records::read(&source, data(items).as_bytes(), false, || Ok(()));
    assert!(render(&rows).unwrap()[0].reply.is_none());
    let end = rows.pop().unwrap();
    rows.push(json!({"type":"response_item","payload":{"type":"message","role":"assistant","phase":"final_answer",
      "turn_id":end["payload"]["turn_id"],"thread_id":source.vendor,"content":[{"type":"output_text","text":"visible final"}]}}));
    rows.push(end);
    let turns = render(&rows).unwrap();
    assert_eq!(turns.len(), 1);
    assert_eq!(turns[0].reply.as_deref(), Some("visible final"));
    let mut cross = rows.clone();
    let assistant = cross.len() - 2;
    let payload = &mut cross[assistant]["payload"];
    let id = payload.as_object_mut().unwrap().remove("turn_id").unwrap();
    payload["internal_chat_message_metadata_passthrough"] = json!({"turn_id": "foreign"});
    assert!(render(&cross).unwrap()[0].reply.is_none());
    cross[assistant]["payload"]["internal_chat_message_metadata_passthrough"]["turn_id"] = id;
    assert_eq!(
        render(&cross).unwrap()[0].reply.as_deref(),
        Some("visible final")
    );
    let mut synthetic = rows.clone();
    synthetic[8]["isSynthetic"] = json!(true);
    assert!(render(&synthetic).unwrap().is_empty());
    rows.last_mut().unwrap()["payload"]["last_agent_message"] = json!("unverified");
    assert!(render(&rows).unwrap()[0].reply.is_none());
    rows.last_mut().unwrap()["payload"]["last_agent_message"] = json!("visible final");
    rows.last_mut().unwrap()["payload"]["turn_id"] = json!("other");
    assert!(render(&rows).unwrap()[0].reply.is_none());
    rows[1]["payload"]["turn_attribution"]["turn_trigger"] = json!("hook");
    assert!(render(&rows).unwrap().is_empty());
    rows[1]["payload"]["turn_attribution"]["turn_trigger"] = json!("user");
    rows[8]["payload"]["thread_id"] = json!("other");
    assert_eq!(render(&rows).err(), Some(Problem::Invalid));
    let fork = CODEX.replace("\"source\": \"cli\"", "\"source\": \"exec\"");
    let (_temp, source) = fixture(AgentKind::Codex, &fork);
    assert_eq!(read(&source).err(), Some(Problem::Invalid));
}

#[test]
fn explicit_human_text_and_completed_replies_exclude_metadata_and_subagents() {
    let (_temp, source) = fixture(AgentKind::Claude, CLAUDE);
    let mut user: Value = serde_json::from_str(CLAUDE.lines().last().unwrap()).unwrap();
    user["message"]["content"] =
        json!([{"type":"text","text":" first "},{"type":"text","text":"\nsecond"}]);
    let reply = json!({"type":"assistant","sessionId":source.vendor,"cwd":source.cwd,
        "isSidechain":false,"parentUuid":user["uuid"],
        "message":{"type":"message","role":"assistant","stop_reason":"end_turn","model":"test",
            "content":[{"type":"thinking","thinking":"invisible"},{"type":"text","text":"answer"}]}});
    let render = |input: &Value, end: &Value| {
        records::read(
            &source,
            data(&[input.clone(), end.clone()]).as_bytes(),
            false,
            || Ok(()),
        )
    };
    let turns = render(&user, &reply).unwrap();
    assert_eq!(turns[0].prompt, " first \n\nsecond");
    assert_eq!(turns[0].reply.as_deref(), Some("answer"));
    for key in [
        "isSidechain",
        "isApiErrorMessage",
        "isMeta",
        "isVisibleInTranscriptOnly",
        "isSynthetic",
    ] {
        let mut other = reply.clone();
        other[key] = json!(true);
        assert!(render(&user, &other).unwrap()[0].reply.is_none());
    }
    let mut other = reply.clone();
    other["parentUuid"] = json!("another");
    assert!(render(&user, &other).unwrap()[0].reply.is_none());
    user["message"]["content"] = json!("ok<system-reminder>hidden</system-reminder>");
    assert!(render(&user, &reply).unwrap().is_empty());
    user["sessionId"] = json!("another");
    assert_eq!(render(&user, &reply).err(), Some(Problem::Invalid));
}

#[test]
fn pi_uses_the_active_branch_without_system_or_hidden_blocks() {
    let (_temp, source) = fixture(AgentKind::Pi, PI);
    let mut rows: Vec<Value> = PI
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect();
    let mut fork = rows.last().unwrap().clone();
    fork["id"] = json!("unrelated");
    fork["message"]["content"][0]["text"] = json!("ignored");
    rows.insert(6, fork);
    rows[5]["message"]["content"] = json!([{"type":"thinking","thinking":"hidden"},{"type":"text","text":"ok","textSignature":"{\"phase\":\"final_answer\"}"}]);
    let render = |items: &[Value]| records::read(&source, data(items).as_bytes(), false, || Ok(()));
    let turns = render(&rows).unwrap();
    assert_eq!(turns.len(), 2);
    assert_eq!(turns[1].reply.as_deref(), Some("ok"));
    assert!(turns[0].prompt.starts_with("What exact word"));
    for key in ["origin", "source"] {
        let mut other = rows.clone();
        other[5]["message"][key] = json!({"kind":"tool"});
        assert!(render(&other).unwrap()[1].reply.is_none());
    }
    rows[5]["message"]["content"][1]["textSignature"] = json!("{\"phase\":\"commentary\"}");
    assert!(render(&rows).unwrap()[1].reply.is_none());
    for key in [
        "origin",
        "source",
        "isSynthetic",
        "isVisibleInTranscriptOnly",
    ] {
        let mut hidden = rows.clone();
        hidden[7]["message"][key] = json!(true);
        assert_eq!(render(&hidden).unwrap().len(), 1);
    }
    rows[7]["parentId"] = json!("unknown");
    assert_eq!(render(&rows).err(), Some(Problem::Invalid));
}

#[test]
fn newest_three_preserve_whitespace_and_ignore_partial_writes() {
    let (_temp, source) = fixture(AgentKind::Agy, AGY);
    let mut contents = String::new();
    for n in 1..=7 {
        let prompt = format!(
            "<USER_REQUEST>\n  原文 {n}\n换行  \n</USER_REQUEST>\n<ADDITIONAL_METADATA>private"
        );
        let question = json!({"type":"USER_INPUT","source":"USER_EXPLICIT","step_index":n,"status":"DONE","content":prompt});
        contents += &format!("{question}\n");
    }
    contents += r#"{"type":"USER_INPUT","content":"in progress"#;
    let turns = records::read(&source, contents.as_bytes(), false, || Ok(())).unwrap();
    assert_eq!(turns.len(), 3);
    assert_eq!(turns[0].prompt, "  原文 7\n换行  ");
    assert_eq!(turns[2].prompt, "  原文 5\n换行  ");
    assert!(turns.iter().all(|t| t.reply.is_none()));
    fs::remove_file(
        source
            .directory
            .join(format!("conversations/{}.db", source.vendor)),
    )
    .unwrap();
    assert_eq!(read(&source).err(), Some(Problem::Missing));
}

#[test]
fn a_move_truncation_permission_change_or_redirect_revokes_the_source() {
    use std::os::unix::fs::symlink;
    let (temp, source) = fixture(AgentKind::Pi, PI);
    let original = temp.path().join("moved");
    fs::rename(&source.path, &original).unwrap();
    assert_eq!(read(&source).err(), Some(Problem::Missing));
    fs::write(&source.path, PI).unwrap();
    assert_eq!(read(&source).err(), Some(Problem::Changed));
    fs::remove_file(&source.path).unwrap();
    symlink(&original, &source.path).unwrap();
    assert!(read(&source).is_err());
    fs::remove_file(&source.path).unwrap();
    fs::rename(original, &source.path).unwrap();
    fs::set_permissions(&source.path, fs::Permissions::from_mode(0o000)).unwrap();
    assert_eq!(read(&source).err(), Some(Problem::Denied));
    fs::set_permissions(&source.path, fs::Permissions::from_mode(0o600)).unwrap();
    let alias = temp.path().join("alias");
    fs::hard_link(&source.path, &alias).unwrap();
    assert_eq!(read(&source).err(), Some(Problem::Changed));
    fs::remove_file(&alias).unwrap();
    let folder = source.path.parent().unwrap();
    let real = temp.path().join("moved-dir");
    fs::rename(folder, &real).unwrap();
    symlink(&real, folder).unwrap();
    assert!(read(&source).is_err());
    fs::remove_file(folder).unwrap();
    fs::rename(&real, folder).unwrap();
    assert_eq!(read(&source).unwrap().len(), 2);
    fs::write(&source.path, PI.lines().next().unwrap()).unwrap();
    assert_eq!(read(&source).err(), Some(Problem::Changed));
}

#[test]
fn second_check_fails_closed_and_cancellation_stops_decoding() {
    let (_temp, source) = fixture(AgentKind::Codex, CODEX);
    let count = Cell::new(0);
    let result = source.read(
        || {
            count.set(count.get() + 1);
            count.get() == 6
        },
        |_| Ok(()),
    );
    assert_eq!(result.err(), Some(Problem::Cancelled));
    assert_eq!(count.get(), 6);
    let result = source.read(
        || false,
        |file| {
            if file.metadata().unwrap().is_dir() {
                return Ok(());
            }
            fs::rename(&source.path, source.directory.join("original")).unwrap();
            fs::write(&source.path, CODEX).unwrap();
            Ok(())
        },
    );
    assert_eq!(result.err(), Some(Problem::Changed));
}

#[test]
fn empty_corrupt_and_oversized_are_distinct_from_partial_prompts() {
    let (_temp, source) = fixture(AgentKind::Pi, PI);
    let header = format!("{}\n", PI.lines().next().unwrap());
    let (_t, empty) = fixture(AgentKind::Pi, &header);
    assert!(read(&empty).unwrap().is_empty());
    let (_t, broken) = fixture(AgentKind::Pi, &format!("{PI}not json\n"));
    assert_eq!(read(&broken).err(), Some(Problem::Invalid));
    let (_t, large) = fixture(
        AgentKind::Pi,
        &format!("{PI}{}\n", "a".repeat(MAX_TRANSCRIPT_LINE + 1)),
    );
    assert_eq!(read(&large).err(), Some(Problem::TooLong));
    let (_t, long) = fixture(
        AgentKind::Pi,
        &PI.replace("Reply with exactly: ok", &"界".repeat(MAX_TEXT)),
    );
    assert_eq!(read(&long).err(), Some(Problem::TooLong));
    let mut wrong = source.clone();
    wrong.cwd = "/unrelated".into();
    assert_eq!(read(&wrong).err(), Some(Problem::Invalid));
    wrong = source.clone();
    wrong.vendor = "b6901fb1-7dc6-4513-81dd-3ca054a5f8b7".into();
    assert_eq!(read(&wrong).err(), Some(Problem::Invalid));
    wrong = source.clone();
    wrong.directory = source.directory.join("sessions");
    assert_eq!(read(&wrong).err(), Some(Problem::Invalid));
    wrong = source.clone();
    wrong.kind = AgentKind::Shell;
    assert_eq!(read(&wrong).err(), Some(Problem::Invalid));
}

#[test]
fn pi_rejects_spliced_sessions_including_a_header_outside_the_read_budget() {
    let (_temp, source) = fixture(AgentKind::Pi, PI);
    let foreign = PI
        .replace(&source.vendor, "64baeca7-ce03-4b20-b586-1309dbfb5d4e")
        .replace(&source.cwd, "/other")
        .replace("Reply with exactly: ok", "not this session");
    fs::write(&source.path, format!("{PI}{foreign}")).unwrap();
    assert_eq!(read(&source).err(), Some(Problem::Invalid));
    let over = format!("{PI}{}\n{foreign}", "0".repeat(TAIL));
    fs::write(&source.path, over).unwrap();
    assert_eq!(read(&source).err(), Some(Problem::TooLong));
    assert_eq!(
        records::read(&source, foreign.as_bytes(), true, || Ok(())).err(),
        Some(Problem::TooLong)
    );
}

#[test]
fn vendor_directory_must_be_the_original_unredirected_root() {
    let (_source, original) = fixture(AgentKind::Pi, PI);
    let home = crate::test_support::temp();
    let alias = home.path().canonicalize().unwrap().join("agent");
    std::os::unix::fs::symlink(&original.directory, &alias).unwrap();
    let mut redirected = original.clone();
    redirected.directory = alias.clone();
    assert_eq!(read(&redirected).err(), Some(Problem::Invalid));
    redirected.path = alias.join(original.path.strip_prefix(&original.directory).unwrap());
    assert!(read(&redirected).is_err());
    assert_eq!(read(&original).unwrap().len(), 2);
}

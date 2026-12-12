use super::*;
use std::io::Write;
use std::os::unix::fs::symlink;

const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/transcripts");

fn pi_line(text: &str) -> String {
    json!({"type":"message", "message":{"role":"user", "content":[{"type":"text", "text":text}]}})
        .to_string()
}

fn append(path: &Path, bytes: impl AsRef<[u8]>) {
    File::options()
        .append(true)
        .open(path)
        .unwrap()
        .write_all(bytes.as_ref())
        .unwrap();
}

#[test]
fn titles_match_sanitized_transcripts() {
    let temp = temp();
    let fixtures = Path::new(FIXTURES);
    let expected: BTreeMap<String, String> =
        serde_json::from_reader(File::open(fixtures.join("expect.json")).unwrap()).unwrap();
    for (name, kind) in [
        ("claude.jsonl", AgentKind::Claude),
        ("claude-noise.jsonl", AgentKind::Claude),
        ("codex.rollout.jsonl", AgentKind::Codex),
        ("pi.jsonl", AgentKind::Pi),
        ("agy.transcript.jsonl", AgentKind::Agy),
    ] {
        let transcript = temp.path().join(name);
        fs::copy(fixtures.join(name), &transcript).unwrap();
        let mut scan = TitleScan::default();
        assert_eq!(scan.read(kind, &transcript).as_ref(), expected.get(name));
        assert!(scan.is_finished());
        assert_eq!(scan.read(kind, &transcript), None);
    }
}

#[test]
fn consumes_only_complete_lines_across_appends() {
    let temp = temp();
    let path = temp.path().join("pi.jsonl");
    let line = pi_line("你好");
    let bytes = line.as_bytes();
    let mid = bytes.iter().position(|&b| !b.is_ascii()).unwrap() + 1;
    fixture(&path, &bytes[..mid]);
    let mut scan = TitleScan::default();
    assert_eq!(scan.read(AgentKind::Pi, &path), None);
    append(&path, &bytes[mid..]);
    assert_eq!(scan.read(AgentKind::Pi, &path), None); // valid JSON is still not a line
    append(&path, b"\n");
    assert_eq!(scan.read(AgentKind::Pi, &path).as_deref(), Some("你好"));
}

#[test]
fn skips_overlong_line_until_newline_even_across_calls() {
    let temp = temp();
    let path = temp.path().join("pi.jsonl");
    let huge = pi_line(&"a".repeat(MAX_TRANSCRIPT_LINE + 1));
    fixture(&path, &huge);
    let mut scan = TitleScan::default();
    assert_eq!(scan.read(AgentKind::Pi, &path), None);
    // The first appended JSON value is part of the oversized line, not a new line.
    append(
        &path,
        format!("{}\n{}\n", pi_line("wrong"), pi_line("right")),
    );
    assert_eq!(scan.read(AgentKind::Pi, &path).as_deref(), Some("right"));
}

#[test]
fn inode_replacement_drops_partial_line_and_reads_from_zero() {
    let temp = temp();
    let path = temp.path().join("pi.jsonl");
    fixture(&path, "{unfinished");
    let mut scan = TitleScan::default();
    assert_eq!(scan.read(AgentKind::Pi, &path), None);
    fs::rename(&path, temp.path().join("old")).unwrap();
    fixture(&path, format!("{}\n", pi_line("from new inode")));
    assert_eq!(
        scan.read(AgentKind::Pi, &path).as_deref(),
        Some("from new inode")
    );
}

#[test]
fn cumulative_four_mib_budget_survives_inode_rotation() {
    let temp = temp();
    let path = temp.path().join("pi.jsonl");
    let mut scan = TitleScan::default();
    for i in 0..4 {
        // Each file consumes 1 MiB even though none has any qualifying line.
        fixture(&path, vec![b'x'; MAX_TRANSCRIPT_LINE]);
        assert_eq!(scan.read(AgentKind::Pi, &path), None);
        assert_eq!(scan.is_finished(), i == 3);
        fs::rename(&path, temp.path().join(format!("old-{i}"))).unwrap();
    }
    fixture(&path, format!("{}\n", pi_line("outside budget")));
    assert_eq!(scan.read(AgentKind::Pi, &path), None);
}

#[test]
fn noise_is_silent_and_symlinks_are_not_followed() {
    let temp = temp();
    let missing = temp.path().join("missing");
    let mut scan = TitleScan::default();
    assert_eq!(scan.read(AgentKind::Claude, &missing), None);
    fixture(
        &missing,
        concat!(
            "malformed\n",
            "{\"type\":\"user\",\"message\":{\"content\":\"meta\"},\"isMeta\":true}\n",
            "{\"type\":\"user\",\"origin\":{\"kind\":\"tool\"},\"message\":{\"content\":\"not human\"}}\n",
            "{\"type\":\"user\",\"origin\":{\"kind\":\"human\"},\"message\":{\"content\":[{\"type\":\"image\"}]}}\n",
            "{\"type\":\"user\",\"message\":{\"content\":\"<system-reminder>noise</system-reminder>\"}}\n"
        ),
    );
    assert_eq!(scan.read(AgentKind::Claude, &missing), None);
    assert!(!scan.is_finished());
    append(
        &missing,
        b"{\"type\":\"user\",\"message\":{\"content\":\"actual prompt\"}}\n",
    );
    let link = temp.path().join("link");
    symlink(&missing, &link).unwrap();
    assert_eq!(scan.read(AgentKind::Claude, &link), None);
    assert_eq!(
        scan.read(AgentKind::Claude, &missing).as_deref(),
        Some("actual prompt")
    );
}

#[test]
fn claude_shell_input_and_output_are_not_the_first_question() {
    let temp = temp();
    let path = temp.path().join("claude.jsonl");
    fixture(&path, "");
    let mut scan = TitleScan::default();
    for text in [
        "<bash-input>codex exec 'private task'</bash-input>",
        "<bash-stdout>private result</bash-stdout><bash-stderr></bash-stderr>",
        "<bash-stderr>private error</bash-stderr>",
    ] {
        let row = json!({"type": "user", "message": {"content": text}});
        append(&path, format!("{row}\n"));
        assert_eq!(scan.read(AgentKind::Claude, &path), None);
    }
    let human = json!({
        "type": "user", "origin": {"kind": "human"},
        "message": {"content": "<bash-input> 是什么？"}
    });
    append(&path, format!("{human}\n"));
    assert_eq!(
        scan.read(AgentKind::Claude, &path).as_deref(),
        Some("<bash-input> 是什么？")
    );
}

#[test]
fn codex_accepts_user_message_events_after_skipping_context_and_images() {
    let temp = temp();
    let path = temp.path().join("rollout.jsonl");
    fixture(
        &path,
        concat!(
            "{\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"user\",\"content\":[",
            "{\"type\":\"input_text\",\"text\":\"  <environment_context>noise\"},",
            "{\"type\":\"input_text\",\"text\":\"<user_instructions>noise\"},",
            "{\"type\":\"input_image\"}]}}\n",
            "{\"type\":\"event_msg\",\"payload\":{\"type\":\"user_message\",\"message\":\"event title\"}}\n"
        ),
    );
    assert_eq!(
        TitleScan::default()
            .read(AgentKind::Codex, &path)
            .as_deref(),
        Some("event title")
    );
}

#[test]
fn sanitizes_text_and_respects_codepoint_and_composed_boundaries() {
    let temp = temp();
    let path = temp.path().join("pi.jsonl");
    let title = |text: &str| {
        fixture(&path, format!("{}\n", pi_line(text)));
        TitleScan::default().read(AgentKind::Pi, &path).unwrap()
    };
    assert_eq!(
        title(" \n\t 好\u{202e}好\u{2066}\r\n \u{00a0} A\u{061c}B\u{0007}  "),
        "好好 AB"
    );
    let prefix = "中".repeat(199);
    for cluster in ["e\u{0301}", "🇨🇳", "👨‍👩‍👦"] {
        assert_eq!(title(&format!("{prefix}{cluster}z")), prefix);
    }
    assert_eq!(title(&format!("{prefix}🥰z")), format!("{prefix}🥰"));
}

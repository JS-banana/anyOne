mod identity;
mod title;

use super::*;
use crate::store::LaunchOptions;
use crate::test_support::temp;
use serde_json::json;
use std::fs;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};

const UUID: &str = "1dbece80-0000-4000-8000-000000000001";
const VENDOR: &str = "01a22d07-4f43-7e31-93b6-0c6a15ec1590";

fn saved_header(kind: AgentKind, id: &str, cwd: &Path) -> String {
    let value = match kind {
        AgentKind::Claude => json!({"type":"user", "sessionId": id, "cwd": cwd}),
        AgentKind::Pi => json!({"type":"session", "id": id, "cwd": cwd}),
        AgentKind::Codex => {
            json!({"type":"session_meta", "payload":{"id":id, "cwd":cwd, "source":"cli"}})
        }
        AgentKind::Agy => json!({"type":"USER_INPUT", "source":"USER_EXPLICIT", "cwd": cwd}),
        AgentKind::Shell => unreachable!(),
    };
    format!("{value}\n")
}

#[test]
fn launch_risks_distinguish_explicit_permission_modes_from_literal_arguments() {
    use crate::ffi::*;
    use AgentKind::*;
    for (kind, args, expected) in [
        (
            Claude,
            &["--dangerously-skip-permissions"][..],
            ANYONE_LAUNCH_BYPASS,
        ),
        (Claude, &["--allow-dangerously-skip-permissions"], 0),
        (Claude, &["-p", "hello"], ANYONE_LAUNCH_TRUST_PROJECT),
        (Claude, &["--print", "hello"], ANYONE_LAUNCH_TRUST_PROJECT),
        (
            Claude,
            &["--permission-mode", "acceptEdits"],
            ANYONE_LAUNCH_ACCEPT_EDITS,
        ),
        (
            Claude,
            &["--allowedTools", "Edit"],
            ANYONE_LAUNCH_ALLOW_TOOLS,
        ),
        (
            Claude,
            &[
                "--settings",
                r#"{"permissions":{"defaultMode":"auto","allow":["Edit"]}}"#,
            ],
            ANYONE_LAUNCH_AUTO_REVIEW | ANYONE_LAUNCH_ALLOW_TOOLS,
        ),
        (
            Claude,
            &["--permission-mode=bypassPermissions"],
            ANYONE_LAUNCH_BYPASS,
        ),
        (
            Claude,
            &[
                "--settings",
                r#"{"permissions":{"defaultMode":"bypassPermissions"}}"#,
            ],
            ANYONE_LAUNCH_BYPASS,
        ),
        (
            Agy,
            &["-dangerously-skip-permissions=true"],
            ANYONE_LAUNCH_BYPASS,
        ),
        (Agy, &["--dangerously-skip-permissions=false"], 0),
        (Agy, &["--mode", "auto"], ANYONE_LAUNCH_AUTO_REVIEW),
        (Agy, &["-mode=accept-edits"], ANYONE_LAUNCH_ACCEPT_EDITS),
        (Pi, &["--approve"], ANYONE_LAUNCH_TRUST_PROJECT),
        (Pi, &["--no-approve"], 0),
        (
            Codex,
            &["--dangerously-bypass-approvals-and-sandbox"],
            ANYONE_LAUNCH_BYPASS | ANYONE_LAUNCH_NO_SANDBOX,
        ),
        (
            Codex,
            &["--yolo"],
            ANYONE_LAUNCH_BYPASS | ANYONE_LAUNCH_NO_SANDBOX,
        ),
        (
            Codex,
            &["-a", "never", "-s", "danger-full-access"],
            ANYONE_LAUNCH_NO_PROMPT | ANYONE_LAUNCH_NO_SANDBOX,
        ),
        (
            Codex,
            &["-c", "approval_policy='never'"],
            ANYONE_LAUNCH_NO_PROMPT,
        ),
        (
            Codex,
            &["--config=sandbox_mode=\"danger-full-access\""],
            ANYONE_LAUNCH_NO_SANDBOX,
        ),
        (
            Codex,
            &["--dangerously-bypass-hook-trust"],
            ANYONE_LAUNCH_TRUST_HOOKS,
        ),
        (Codex, &["--sandbox", "workspace-write", "--", "--yolo"], 0),
        (Codex, &["--ask-for-approval=on-request"], 0),
        (
            Codex,
            &["-c", r#"approval_policy="never" # comment"#],
            ANYONE_LAUNCH_NO_PROMPT,
        ),
        (
            Codex,
            &["-c", r#"approval_policy="ne\u0076er""#],
            ANYONE_LAUNCH_NO_PROMPT,
        ),
        (
            Codex,
            &["--config", r#"sandbox_mode="danger-full-\u0061ccess""#],
            ANYONE_LAUNCH_NO_SANDBOX,
        ),
        (Codex, &["-c", "sandbox_mode='read-only' # default"], 0),
        (Shell, &["--dangerously-skip-permissions"], 0),
    ] {
        let mut options = session(kind, Path::new("/tmp")).launch;
        options.extra_args_json = serde_json::to_string(args).unwrap();
        assert_eq!(
            launch_risks(kind, &options).unwrap(),
            expected,
            "{kind:?} {args:?}"
        );
    }
}

fn dirs(root: &Path) -> DataDirectories {
    DataDirectories {
        claude: root.join("cl"),
        codex: root.join("cx"),
        agy: root.join("ag"),
        pi: root.join("pi"),
    }
}

fn session(kind: AgentKind, cwd: &Path) -> Session {
    Session {
        id: UUID.into(),
        project_id: 1,
        cwd: cwd.to_str().unwrap().into(),
        agent_kind: kind.as_str().into(),
        profile_id: None,
        launch: LaunchOptions {
            model: Some("model".into()),
            effort: Some("high".into()),
            extra_args_json: r#"["--flag","literal single argument"]"#.into(),
            extra_env_json: "{}".into(),
            option_as_alt: "off".into(),
        },
        vendor_session_id: None,
        transcript_path: None,
        observed_model: None,
        observed_model_at_ms: None,
        tap_model: None,
        tap_model_at_ms: None,
        context_tokens: None,
        retired_usage: Default::default(),
        cost_usd: None,
        observed_effort: None,
        tap_observed_at: None,
        title: None,
        title_is_manual: false,
        state: "Dormant".into(),
        unread: false,
        closing: false,
        pid: None,
        pid_started_at: None,
        last_exit_code: None,
        last_exit_signal: None,
        last_error: None,
        spawn_uncertain: false,
        reset_vendor_on_spawn: false,
        adopted: false,
        seen_program_status: false,
        dispatched_at: None,
        vendor_data_dir: None,
        created_at: 0,
        last_active_at: 0,
        archived_at: None,
    }
}

fn fixture(path: &Path, contents: impl AsRef<[u8]>) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, contents).unwrap();
}

fn cache(home: &Path, shell: &str) {
    if !home.exists() {
        fs::DirBuilder::new().mode(0o700).create(home).unwrap();
    }
    let path = home.join("env-cache.json");
    let vars = [
        ("SHELL", shell),
        ("TERM", "outer"),
        ("OTTY_MARKER", "outer"),
        ("KEY", "base"),
    ]
    .map(|(key, value)| (OsString::from(key), OsString::from(value)));
    fixture(&path, json!({"mode":"-lc", "variables":vars}).to_string());
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
}

fn detected() -> env::Detection {
    env::Detection {
        mode: env::Mode::Login,
        agents: ["claude", "codex", "agy", "pi"].map(|kind| env::Agent {
            kind,
            path: Some(Path::new("/fixture/bin").join(kind)),
            node_ok: kind == "codex",
        }),
    }
}

#[test]
fn tap_path_uses_outermost_app_or_development_sibling() {
    for (daemon, expected) in [
        (
            "/fixture/X.app/Contents/MacOS/anyoned",
            "/fixture/X.app/Contents/Helpers/anyone",
        ),
        (
            "/fixture/X.app/Contents/Helpers/anyoned.app/Contents/MacOS/anyoned",
            "/fixture/X.app/Contents/Helpers/anyone",
        ),
        ("target/debug/anyoned", "target/debug/anyone"),
    ] {
        assert_eq!(tap_executable(Path::new(daemon)), Path::new(expected));
    }
}

#[test]
fn status_line_is_injected_on_fresh_and_resumed_launches() {
    let temp = temp();
    let root = temp.path();
    let home = root.join("App's data");
    let managed = root.join("managed.json");
    let dirs = dirs(root);
    let daemon = root.join("Agent's App.app/Contents/MacOS/anyoned");
    let executable = tap_executable(&daemon);
    let missing = tap_executable(&root.join("unbundled/anyoned"));
    fixture(&executable, b"#!/bin/sh\nprintf '%s\\n' \"$@\"\n");
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o755)).unwrap();
    let cwd = root.join("project");
    fixture(
        &cwd.join(".claude/settings.local.json"),
        r#"{"statusLine":{"type":"command","command":"old secret","padding":3,"refreshInterval":60,"extra":"private","enabled":false}}"#,
    );
    let agy_dir = root.join(".gemini/antigravity-cli");
    fixture(
        &agy_dir.join(format!("conversations/{VENDOR}.db")),
        b"fixture",
    );
    fixture(
        &agy_dir.join("settings.json"),
        r#"{"statusLine":{"command":"old secret","padding":2,"enabled":false,"stack_with_default":false,"refreshInterval":60,"extra":"private"}}"#,
    );
    let vars = || {
        vec![
            ("HOME".into(), root.as_os_str().into()),
            ("CLAUDE_CONFIG_DIR".into(), dirs.claude.as_os_str().into()),
            ("ANYONE_HOME".into(), home.as_os_str().into()),
        ]
    };
    let tap = || Some(TapInvocation::new(&home, Some(&executable)).with_managed(&managed));
    for (kind, path, resume_flag) in [
        (
            AgentKind::Claude,
            dirs.claude.join(format!("projects/project/{VENDOR}.jsonl")),
            "--resume",
        ),
        (
            AgentKind::Agy,
            agy_transcript(&agy_dir, VENDOR).unwrap(),
            "--conversation",
        ),
    ] {
        let mut session = session(kind, &cwd);
        session.launch.extra_args_json = r#"["-p","prompt"]"#.into();
        fixture(&path, saved_header(kind, VENDOR, &cwd));
        session.vendor_session_id = Some(VENDOR.into());
        session.transcript_path = Some(path.to_str().unwrap().into());
        let fresh = launch_in_environment(&session, &detected(), vars(), tap()).unwrap();
        let resumed = recover_in_environment(&session, &detected(), vars(), None, tap()).unwrap();
        let absent = || Some(TapInvocation::new(&home, Some(&missing)).with_managed(&managed));
        for spec in [
            launch_in_environment(&session, &detected(), vars(), absent()).unwrap(),
            recover_in_environment(&session, &detected(), vars(), None, absent())
                .unwrap()
                .launch,
        ] {
            assert!(!spec.argv.iter().any(|argument| argument == "--settings"));
        }
        assert_eq!(resumed.mode, RecoveryMode::Resume);
        assert!(
            resumed
                .launch
                .argv
                .windows(2)
                .any(|args| args[0] == resume_flag && args[1] == VENDOR)
        );
        for spec in [fresh, resumed.launch] {
            let settings = spec
                .argv
                .iter()
                .position(|arg| arg == "--settings")
                .unwrap();
            assert_eq!(spec.argv[settings + 2], "-p");
            let end = spec.argv.len();
            let identity = matches!(
                spec.argv[end - 2].to_str(),
                Some("--session-id" | "--resume" | "--conversation")
            );
            let mut actual = spec.argv[1..end - 2 * usize::from(identity)].to_vec();
            actual.drain(settings - 1..settings + 1);
            let preview = crate::profile::preview(kind, &session.launch);
            let preview = crate::profile::parse_args(&preview).unwrap();
            assert_eq!(
                actual,
                preview[1..].iter().map(OsString::from).collect::<Vec<_>>()
            );
            let value: serde_json::Value =
                serde_json::from_str(spec.argv[settings + 1].to_str().unwrap()).unwrap();
            assert_eq!(value.as_object().unwrap().len(), 1);
            let line = &value["statusLine"];
            assert_eq!(line["type"], "command");
            assert!(line.get("extra").is_none());
            let status_command = line["command"].as_str().unwrap();
            assert!(!status_command.contains("old secret"));
            let output = std::process::Command::new("/bin/sh")
                .args(["-c", status_command])
                .env_clear()
                .envs(vars())
                .current_dir(&cwd)
                .output()
                .unwrap();
            assert!(output.status.success());
            assert_eq!(
                String::from_utf8(output.stdout).unwrap(),
                format!("tap\n{}\n--home\n{}\n", kind.as_str(), home.display())
            );
            if kind == AgentKind::Claude {
                assert_eq!(line["padding"], 3);
                assert_eq!(line["refreshInterval"], 60);
                assert!(line.get("enabled").is_none());
            } else {
                assert_eq!(line["padding"], 2);
                assert_eq!(line["enabled"], false);
                assert_eq!(line["stack_with_default"], false);
                assert!(line.get("refreshInterval").is_none());
            }
        }
    }
}

#[test]
fn status_line_injection_skips_missing_tap_explicit_config_and_unsupported_kind() {
    let temp = temp();
    let root = temp.path();
    let executable = root.join("anyone");
    let managed = root.join("managed.json");
    let build = |session: &Session| {
        launch_in_environment(
            session,
            &detected(),
            Vec::new(),
            Some(TapInvocation::new(root, Some(&executable)).with_managed(&managed)),
        )
        .unwrap()
        .argv
    };
    let mut claude = session(AgentKind::Claude, root);
    assert!(!build(&claude).contains(&"--settings".into()));
    fixture(&executable, b"");
    assert!(!build(&claude).contains(&"--settings".into()));
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o755)).unwrap();
    for flag in ["--settings", "--setting-sources"] {
        for args in [
            vec![flag.into(), "user".into()],
            vec![format!("{flag}=user")],
        ] {
            claude.launch.extra_args_json = serde_json::to_string(&args).unwrap();
            let argv = build(&claude);
            assert!(argv.ends_with(&["--session-id".into(), UUID.into()]));
            assert_eq!(
                &argv[argv.len() - 2 - args.len()..argv.len() - 2],
                args.into_iter().map(OsString::from).collect::<Vec<_>>()
            );
            assert!(
                !argv
                    .iter()
                    .any(|arg| arg.to_str().unwrap().contains("statusLine"))
            );
        }
    }
    let pi = session(AgentKind::Pi, root);
    assert!(!build(&pi).contains(&"--settings".into()));
}

#[test]
fn status_line_injection_copies_only_valid_display_values() {
    let temp = temp();
    let root = temp.path();
    let executable = tap_executable(&root.join("anyoned"));
    fixture(&executable, b"");
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o755)).unwrap();
    let managed = root.join("managed.json");
    let agy_settings = root.join(".gemini/antigravity-cli/settings.json");
    for (kind, path, input, expected) in [
        (
            AgentKind::Claude,
            &managed,
            json!({"padding":1.5,"refreshInterval":1}),
            json!({"refreshInterval":1}),
        ),
        (
            AgentKind::Claude,
            &managed,
            json!({"padding":0,"refreshInterval":0}),
            json!({"padding":0}),
        ),
        (
            AgentKind::Claude,
            &managed,
            json!({"padding":true,"refreshInterval":1.5}),
            json!({}),
        ),
        (
            AgentKind::Agy,
            &agy_settings,
            json!({"padding":1.5,"enabled":"false","stack_with_default":false}),
            json!({"stack_with_default":false}),
        ),
        (
            AgentKind::Agy,
            &agy_settings,
            json!({"padding":-1,"enabled":true,"stack_with_default":1}),
            json!({"enabled":true}),
        ),
    ] {
        let mut status = input.as_object().unwrap().clone();
        status.insert("type".into(), json!("command"));
        status.insert("command".into(), json!("echo custom"));
        fixture(path, json!({"statusLine":status}).to_string());
        let row = session(kind, root);
        let spec = launch_in_environment(
            &row,
            &detected(),
            vec![("HOME".into(), root.as_os_str().into())],
            Some(TapInvocation::new(root, Some(&executable)).with_managed(&managed)),
        )
        .unwrap();
        let index = spec
            .argv
            .iter()
            .position(|argument| argument == "--settings")
            .unwrap();
        let mut value: serde_json::Value =
            serde_json::from_str(spec.argv[index + 1].to_str().unwrap()).unwrap();
        let status = value["statusLine"].as_object_mut().unwrap();
        assert_eq!(status.remove("type"), Some(json!("command")));
        assert!(
            status
                .remove("command")
                .unwrap()
                .as_str()
                .unwrap()
                .contains(" tap ")
        );
        assert_eq!(status, expected.as_object().unwrap());
    }
}

#[test]
fn agy_injection_stacks_with_builtin_only_without_custom_command_and_limits_settings_size() {
    let temp = temp();
    let root = temp.path();
    let executable = tap_executable(&root.join("anyoned"));
    fixture(&executable, b"");
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o755)).unwrap();
    let settings = root.join(".gemini/antigravity-cli/settings.json");
    let row = session(AgentKind::Agy, root);
    let inject = || {
        let spec = launch_in_environment(
            &row,
            &detected(),
            vec![("HOME".into(), root.as_os_str().into())],
            Some(TapInvocation::new(root, Some(&executable))),
        )
        .unwrap();
        let index = spec
            .argv
            .iter()
            .position(|argument| argument == "--settings")
            .unwrap();
        let settings: serde_json::Value =
            serde_json::from_str(spec.argv[index + 1].to_str().unwrap()).unwrap();
        settings["statusLine"].clone()
    };
    assert_eq!(inject()["stack_with_default"], true);
    fixture(
        &settings,
        r#"{"statusLine":{"padding":2,"stack_with_default":false}}"#,
    );
    assert_eq!(inject()["stack_with_default"], true);
    fixture(
        &settings,
        r#"{"statusLine":{"padding":2,"command":"echo custom"}}"#,
    );
    assert!(inject().get("stack_with_default").is_none());
    assert_eq!(inject()["padding"], 2);

    let mut large = fs::read(&settings).unwrap();
    large.resize(1024 * 1024, b' ');
    fs::write(&settings, &large).unwrap();
    assert_eq!(inject()["padding"], 2);
    large.push(b' ');
    fs::write(&settings, large).unwrap();
    let oversized = inject();
    assert!(oversized.get("padding").is_none());
    assert_eq!(oversized["stack_with_default"], true);
}

#[test]
fn launch_argv_uses_snapshot_and_absolute_executables() {
    let temp = temp();
    let home = temp.path().join("h");
    cache(&home, "/fixture/bin/fish");
    let detection = detected();
    let cases: [(AgentKind, &[&str], &[&str]); 5] = [
        (
            AgentKind::Claude,
            &[
                "/fixture/bin/claude",
                "--model",
                "model",
                "--effort",
                "high",
                "--flag",
                "literal single argument",
                "--session-id",
                UUID,
            ],
            &["/fixture/bin/claude", "--session-id", UUID],
        ),
        (
            AgentKind::Codex,
            &[
                "/fixture/bin/codex",
                "-m",
                "model",
                "-c",
                r#"model_reasoning_effort="high""#,
                "--flag",
                "literal single argument",
            ],
            &["/fixture/bin/codex"],
        ),
        (
            AgentKind::Agy,
            &[
                "/fixture/bin/agy",
                "--model",
                "model",
                "--effort",
                "high",
                "--flag",
                "literal single argument",
            ],
            &["/fixture/bin/agy"],
        ),
        (
            AgentKind::Pi,
            &[
                "/fixture/bin/pi",
                "--model",
                "model",
                "--thinking",
                "high",
                "--flag",
                "literal single argument",
                "--session-id",
                UUID,
            ],
            &["/fixture/bin/pi", "--session-id", UUID],
        ),
        (
            AgentKind::Shell,
            &["/fixture/bin/fish", "-l"],
            &["/fixture/bin/fish", "-l"],
        ),
    ];
    for (kind, full, minimal) in cases {
        let mut record = session(kind, temp.path());
        let spec = launch(&record, &detection, &home).unwrap();
        assert_eq!(&spec.argv, full);
        let preview = crate::profile::preview(kind, &record.launch);
        let preview = crate::profile::parse_args(&preview).unwrap();
        let identity_count = usize::from(matches!(kind, AgentKind::Claude | AgentKind::Pi)) * 2;
        assert_eq!(preview[1..], full[1..full.len() - identity_count]);
        assert_eq!(spec.cwd, temp.path());
        record.launch.model = Some(String::new());
        record.launch.effort = None;
        record.launch.extra_args_json = "[]".into();
        assert_eq!(&launch(&record, &detection, &home).unwrap().argv, minimal);
    }
}

#[test]
fn codex_recovery_keeps_the_saved_id_ahead_of_preset_positionals() {
    let mut record = session(AgentKind::Codex, Path::new("/fixture"));
    record.launch.extra_args_json = r#"["initial prompt","--image","example.png"]"#.into();
    let restore = build(
        &record,
        AgentKind::Codex,
        &detected(),
        (vec![], vec![]),
        Some(VENDOR),
        None,
    )
    .unwrap();
    assert_eq!(&restore.argv[1..3], ["resume", VENDOR]);
    let preview =
        crate::profile::parse_args(&crate::profile::preview(AgentKind::Codex, &record.launch))
            .unwrap();
    assert_eq!(
        restore.argv[3..],
        preview[1..].iter().map(OsString::from).collect::<Vec<_>>()
    );
}

#[test]
fn reserved_env_is_not_overridden_and_bad_snapshots_do_not_leak() {
    let temp = temp();
    let home = temp.path().join("h");
    cache(&home, "relative-shell");
    let mut record = session(AgentKind::Shell, temp.path());
    record.launch.extra_env_json = r#"{"TERM":"x","TERM_PROGRAM":"x","COLORTERM":"x","ANYONE_SESSION_ID":"x","KEY":"profile","API_KEY":"fixture-secret"}"#.into();
    let spec = launch(&record, &detected(), &home).unwrap();
    assert_eq!(spec.argv, ["/bin/zsh", "-l"]);
    assert_eq!(
        spec.ignored_env,
        ["ANYONE_SESSION_ID", "COLORTERM", "TERM", "TERM_PROGRAM"]
    );
    let get = |key| {
        spec.env
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.to_str().unwrap())
    };
    assert_eq!(get("TERM"), Some("xterm-256color"));
    assert_eq!(get("COLORTERM"), Some("truecolor"));
    assert_eq!(get("TERM_PROGRAM"), Some("anyOne"));
    assert_eq!(get("ANYONE_SESSION_ID"), Some(UUID));
    assert_eq!(get("OTTY_MARKER"), None);
    assert_eq!(get("KEY"), Some("profile"));
    assert_eq!(get("API_KEY"), Some("fixture-secret"));
    record.launch.extra_env_json = r#"{"API_KEY": ["bad fixture-secret"]}"#.into();
    let error = launch(&record, &detected(), &home).err().unwrap();
    assert_eq!(error, LaunchError::InvalidSnapshot);
    assert!(!error.to_string().contains("fixture-secret"));
}

#[test]
fn tap_recursion_guard_never_reaches_top_level_session_environment() {
    let temp = temp();
    let mut record = session(AgentKind::Claude, temp.path());
    record.launch.extra_env_json = r#"{"ANYONE_TAP_ACTIVE":"","KEEP":"profile"}"#.into();
    let spec = launch_in_environment(
        &record,
        &detected(),
        vec![("ANYONE_TAP_ACTIVE".into(), "1".into())],
        None,
    )
    .unwrap();
    assert_eq!(spec.env, [("KEEP".into(), "profile".into())]);
    assert_eq!(spec.ignored_env, ["ANYONE_TAP_ACTIVE"]);
}

#[test]
fn missing_cli_node_and_invalid_extra_args() {
    let temp = temp();
    let home = temp.path().join("h");
    cache(&home, "/bin/zsh");
    let mut detection = detected();
    detection.agents[0].path = None;
    detection.agents[1].node_ok = false;
    assert_eq!(
        launch(&session(AgentKind::Claude, temp.path()), &detection, &home)
            .err()
            .unwrap()
            .to_string(),
        "找不到 claude"
    );
    assert_eq!(
        launch(&session(AgentKind::Codex, temp.path()), &detection, &home).err(),
        Some(LaunchError::MissingNode)
    );
    let mut record = session(AgentKind::Pi, temp.path());
    record.launch.extra_args_json = "{}".into();
    assert_eq!(
        launch(&record, &detection, &home).err(),
        Some(LaunchError::InvalidSnapshot)
    );
}

#[test]
fn history_checks_unbound_claude_and_pi_rows_with_one_traversal_per_root() {
    let temp = temp();
    let directory = temp.path();
    fixture(
        &directory.join("projects/one/present.jsonl"),
        saved_header(AgentKind::Claude, "present", directory),
    );
    fixture(&directory.join("projects/two/empty.jsonl"), b"");
    fixture(
        &directory.join("sessions/one/2026_present.jsonl"),
        saved_header(AgentKind::Pi, "present", directory),
    );
    fixture(&directory.join("sessions/two/2026_empty.jsonl"), b"");
    let variables = ["CLAUDE_CONFIG_DIR", "PI_CODING_AGENT_DIR"]
        .map(|key| (key.into(), directory.as_os_str().to_owned()))
        .to_vec();
    let mut lookup = TranscriptLookup::default();
    for (kind, traversals) in [(AgentKind::Claude, 1), (AgentKind::Pi, 2)] {
        for id in ["present", "empty", "missing"] {
            let mut row = session(kind, directory);
            row.vendor_session_id = Some(id.into());
            let plan = inspect_recovery(&row, variables.clone(), &mut lookup, None);
            if id == "present" {
                assert_eq!(plan, Ok(RecoveryMode::Resume));
            } else {
                assert!(plan.is_err());
            }
            assert_eq!(lookup.traversals, traversals);
        }
    }
}

#[test]
fn recovery_requires_a_verified_transcript_for_a_bound_conversation() {
    let temp = temp();
    let home = temp.path().join("h");
    cache(&home, "/bin/zsh");
    let dirs = dirs(temp.path());
    let detection = detected();
    for kind in [AgentKind::Claude, AgentKind::Codex, AgentKind::Agy] {
        let mut record = session(kind, temp.path());

        let new = launch(&record, &detection, &home).unwrap().argv;
        let result = recover(&record, &detection, &home, &dirs).unwrap();
        assert_eq!(result.mode, RecoveryMode::New(NewReason::MissingVendorId));
        assert_eq!(result.launch.argv, new);
        record.vendor_session_id = Some(VENDOR.into());
        let transcript = if kind == AgentKind::Agy {
            dirs.agy_transcript(VENDOR).unwrap()
        } else {
            dirs.for_kind(kind)
                .unwrap()
                .join(if kind == AgentKind::Claude {
                    format!("projects/project/{VENDOR}.jsonl")
                } else {
                    format!("sessions/rollout-fixture-{VENDOR}.jsonl")
                })
        };
        record.transcript_path = Some(transcript.to_str().unwrap().into());
        assert_eq!(
            recover(&record, &detection, &home, &dirs).err(),
            Some(LaunchError::TranscriptAccess(io::ErrorKind::NotFound))
        );
        for invalid in ["", "some bytes", "{}\n"] {
            fixture(&transcript, invalid);
            assert_eq!(
                recover(&record, &detection, &home, &dirs).err(),
                Some(LaunchError::TranscriptUnverified)
            );
        }
        fixture(&transcript, saved_header(kind, VENDOR, temp.path()));
        if kind == AgentKind::Agy {
            assert_eq!(
                recover(&record, &detection, &home, &dirs).err(),
                Some(LaunchError::TranscriptAccess(io::ErrorKind::NotFound))
            );
            fixture(
                &dirs.agy.join(format!("conversations/{VENDOR}.db")),
                b"fixture",
            );
        }
        let result = recover(&record, &detection, &home, &dirs).unwrap();
        assert_eq!(result.mode, RecoveryMode::Resume);
        let expected = match kind {
            AgentKind::Claude => vec![
                "/fixture/bin/claude",
                "--model",
                "model",
                "--effort",
                "high",
                "--flag",
                "literal single argument",
                "--resume",
                VENDOR,
            ],
            AgentKind::Codex => vec![
                "/fixture/bin/codex",
                "resume",
                VENDOR,
                "-m",
                "model",
                "-c",
                r#"model_reasoning_effort="high""#,
                "--flag",
                "literal single argument",
            ],
            AgentKind::Agy => vec![
                "/fixture/bin/agy",
                "--model",
                "model",
                "--effort",
                "high",
                "--flag",
                "literal single argument",
                "--conversation",
                VENDOR,
            ],
            _ => unreachable!(),
        };
        assert_eq!(result.launch.argv, expected);
        fs::remove_file(transcript).unwrap();
    }
}

#[test]
fn empty_pi_and_shell_recover_with_new_arguments() {
    let temp = temp();
    let home = temp.path().join("h");
    cache(&home, "/bin/zsh");
    let dirs = dirs(temp.path());
    let detection = detected();
    for (kind, mode) in [
        (AgentKind::Pi, RecoveryMode::New(NewReason::MissingVendorId)),
        (AgentKind::Shell, RecoveryMode::New(NewReason::Shell)),
    ] {
        let mut record = session(kind, temp.path());
        let plan = recover(&record, &detection, &home, &dirs).unwrap();
        assert_eq!(plan.mode, mode);
        assert_eq!(
            plan.launch.argv,
            launch(&record, &detection, &home).unwrap().argv
        );
        record.cwd = temp.path().join("absent").to_str().unwrap().into();
        assert_eq!(
            recover(&record, &detection, &home, &dirs).err(),
            Some(LaunchError::CwdUnavailable)
        );
    }
}

#[test]
fn process_arguments_identify_versioned_claude_and_pi_scripts() {
    for (argv, executable, expected) in [
        (
            &["/Users/fixture/.local/share/claude/versions/2.1.333"][..],
            "/fixture/2.1.333",
            AgentKind::Claude,
        ),
        (
            &["claude", "--session-id", UUID][..],
            "/fixture/2.1.333",
            AgentKind::Claude,
        ),
        (
            &[
                "/opt/bin/node",
                "/opt/lib/node_modules/@vendor/pi-coding-agent/dist/cli.js",
            ][..],
            "/opt/bin/node",
            AgentKind::Pi,
        ),
        (&["node", "/opt/bin/pi"][..], "/opt/bin/node", AgentKind::Pi),
        (&["sh", "-lc", "claude"][..], "/bin/sh", AgentKind::Shell),
        (
            &["node", "some.js", "/opt/bin/pi"][..],
            "/opt/bin/node",
            AgentKind::Shell,
        ),
    ] {
        let argv = argv.iter().map(OsString::from).collect::<Vec<_>>();
        assert_eq!(
            AgentKind::from_process(&argv, Some(Path::new(executable))),
            expected
        );
    }
}

#[test]
fn pi_recovery_preserves_a_vendor_id_when_the_transcript_exists() {
    let temp = temp();
    let home = temp.path().join("h");
    cache(&home, "/bin/zsh");
    let dirs = dirs(temp.path());
    let transcript = dirs
        .pi
        .join(format!("sessions/project/2026_{VENDOR}.jsonl"));
    fixture(
        &transcript,
        saved_header(AgentKind::Pi, VENDOR, temp.path()),
    );
    let mut record = session(AgentKind::Pi, temp.path());
    record.vendor_session_id = Some(VENDOR.into());
    record.transcript_path = Some(transcript.to_str().unwrap().into());
    let spec = recover(&record, &detected(), &home, &dirs).unwrap();
    assert_eq!(spec.mode, RecoveryMode::Resume);
    let mut expected = launch(&record, &detected(), &home).unwrap().argv;
    *expected.last_mut().unwrap() = VENDOR.into();
    assert_eq!(spec.launch.argv, expected);
    fixture(&transcript, saved_header(AgentKind::Pi, VENDOR, &home));
    assert_eq!(
        recover(&record, &detected(), &home, &dirs).err(),
        Some(LaunchError::TranscriptUnverified)
    );
}

#[test]
fn recovery_uses_vendor_directories_from_the_effective_environment() {
    let temp = temp();
    let home = temp.path().join("default");
    let overridden = temp.path().join("overridden");
    let mut record = session(AgentKind::Agy, temp.path());
    record.vendor_session_id = Some(VENDOR.into());
    record.launch.extra_env_json = json!({"HOME": overridden}).to_string();
    let expected = overridden.join(format!(
        ".gemini/antigravity-cli/brain/{VENDOR}/.system_generated/logs/transcript.jsonl"
    ));
    fixture(&expected, saved_header(AgentKind::Agy, VENDOR, temp.path()));
    fixture(
        &overridden.join(format!(".gemini/antigravity-cli/conversations/{VENDOR}.db")),
        b"fixture",
    );
    let variables = vec![("HOME".into(), home.into_os_string())];
    let recovery =
        recover_in_environment(&record, &detected(), variables.clone(), None, None).unwrap();
    assert_eq!(recovery.mode, RecoveryMode::Resume);
    assert!(
        recovery
            .launch
            .argv
            .ends_with(&["--conversation".into(), VENDOR.into()])
    );
    let directory = data_directory(AgentKind::Agy, &recovery.launch.env, temp.path()).unwrap();
    assert_eq!(
        agy_transcript(&directory, VENDOR).as_deref(),
        Some(expected.as_path())
    );
}

#[test]
fn bound_history_blocks_recovery_into_a_different_vendor_directory() {
    let temp = temp();
    for (kind, relative) in [
        (
            AgentKind::Claude,
            format!("projects/project/{VENDOR}.jsonl"),
        ),
        (
            AgentKind::Codex,
            format!("sessions/rollout-original-{VENDOR}.jsonl"),
        ),
        (
            AgentKind::Agy,
            format!("brain/{VENDOR}/.system_generated/logs/transcript.jsonl"),
        ),
        (
            AgentKind::Pi,
            format!("sessions/project/original_{VENDOR}.jsonl"),
        ),
    ] {
        let variables = |home: &str| vec![("HOME".into(), temp.path().join(home).into_os_string())];
        let directory = data_directory(kind, &variables("original"), temp.path()).unwrap();
        let path = directory.join(relative);
        fixture(&path, saved_header(kind, VENDOR, temp.path()));
        if kind == AgentKind::Agy {
            fixture(
                &directory.join(format!("conversations/{VENDOR}.db")),
                b"fixture",
            );
        }
        let mut record = session(kind, temp.path());
        record.vendor_session_id = Some(VENDOR.into());
        record.vendor_data_dir = Some(directory);
        record.transcript_path = Some(path.to_str().unwrap().into());
        assert_eq!(
            recover_in_environment(&record, &detected(), variables("current"), None, None).err(),
            Some(LaunchError::TranscriptDirectoryConflict)
        );
        assert_eq!(
            recover_in_environment(&record, &detected(), variables("original"), None, None)
                .unwrap()
                .mode,
            RecoveryMode::Resume,
        );
    }
}

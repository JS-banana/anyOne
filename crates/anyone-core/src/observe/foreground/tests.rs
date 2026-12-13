use super::*;
use std::{ffi::OsStr, path::Path};

#[test]
fn one_shots_remote_helpers_and_rewritten_titles_need_distinct_evidence() {
    let identify = |exe: &str, argv: &[&str]| {
        let args = argv.iter().map(OsStr::new).collect::<Vec<_>>();
        let p = invocation::interactive(&args, Path::new(exe))?;
        Some((
            p.agent,
            p.model.map(str::to_owned),
            p.effort.map(str::to_owned),
        ))
    };
    assert_eq!(
        identify(
            "/bin/codex",
            &[
                "codex",
                "--no-daemon",
                "-m",
                "gpt-6.2-sol",
                "-c",
                "model_reasoning_effort=high",
                "private prompt"
            ]
        ),
        Some((
            AgentKind::Codex,
            Some("gpt-6.2-sol".into()),
            Some("high".into())
        ))
    );
    assert_eq!(
        identify(
            "/usr/local/claude/versions/2.1.345",
            &["claude", "--model", "sonnet"]
        ),
        Some((AgentKind::Claude, Some("sonnet".into()), None))
    );
    assert_eq!(
        identify("/bin/node", &["pi", "", ""]),
        Some((AgentKind::Pi, None, None))
    );
    for (exe, args) in [
        ("zsh", &["codex"][..]),
        ("node", &["node", "unknown.js"]),
        ("codex", &["codex", "--no-daemon", "exec", "go"]),
        ("codex", &["codex", "--remote", "url"]),
        ("codex", &["codex", "app-server"]),
        ("claude", &["claude", "-p", "hello"]),
        ("agy", &["agy", "usage"]),
        ("agy", &["agy", "--prompt", "hi"]),
        ("pi", &["pi", "--mode", "rpc"]),
        ("node", &["node", "/bin/pi", "--print"]),
        ("vim", &["vim"]),
    ] {
        assert!(identify(exe, args).is_none(), "{args:?}");
    }
}

#[test]
#[ignore = "private interactive PTY, shell.pid and expected foreground kind"]
fn live_foreground() {
    use crate::observe::{argument_buffer, command_strings, process_strings};
    use std::{fs, os::unix::fs::MetadataExt, time::Instant};
    let home = std::path::PathBuf::from(std::env::var_os("ANYONE_HOME").unwrap())
        .canonicalize()
        .unwrap();
    assert_eq!(home.parent(), Some(Path::new("/private/tmp")));
    assert_eq!(home.metadata().unwrap().mode() & 0o777, 0o700);
    let pid = fs::read_to_string(home.join("shell.pid"))
        .unwrap()
        .trim()
        .parse::<i32>()
        .unwrap();
    let mut buf = argument_buffer().unwrap();
    // zsh may hide its startup environment. Verify the private PTY host
    // that still parents this shell and the environment file it was given.
    let root = Member::read(pid).unwrap();
    let raw = process_strings(root.parent, &mut buf).unwrap().unwrap();
    let (_, argc, mut parts) = command_strings(raw).unwrap();
    let expected_env = format!("{}/env.json\0", home.display());
    let argv = parts.by_ref().take(argc).collect::<Vec<_>>();
    assert!(argv.iter().any(|arg| arg.ends_with(b"/ptyhost.py\0")));
    assert!(argv.contains(&expected_env.as_bytes()));
    let expected_home = format!("ANYONE_HOME={}\0", home.display());
    assert!(
        parts
            .take_while(|v| *v != b"\0")
            .any(|v| v == expected_home.as_bytes())
    );
    let expected = fs::read_to_string(home.join("expected.agent")).unwrap();
    let start = Instant::now();
    let current = identify(root.process);
    let elapsed = start.elapsed();
    eprintln!(
        "shell {pid}, group {}, members {:?}, identified in {}us",
        root.job.foreground,
        root.job.members(),
        elapsed.as_micros()
    );
    for pid in root.job.members().unwrap_or_default() {
        if let Some(p) = Member::read(pid) {
            eprintln!(
                "pid {pid}, ppid {}, same tty input and output {}, under root {}, recognized {}",
                p.parent,
                parse(p).is_some_and(|a| p.owns_io(a.agent)),
                p.under(root),
                parse(p).is_some()
            );
        }
    }
    if expected.trim() == "shell" {
        assert!(current.is_none());
        return;
    }
    let actor = current.expect("unconfirmed foreground");
    assert_eq!(actor.agent.as_str(), expected.trim());
    eprintln!(
        "confirmed {} pid {}, explicit model {}, explicit effort {}",
        actor.agent.as_str(),
        actor.image.process.pid,
        actor.model.is_some(),
        actor.effort.is_some()
    );
    let start = Instant::now();
    for _ in 0..20 {
        assert!(actor.current(root.process));
    }
    eprintln!("mean live check {}us", start.elapsed().as_micros() / 20);
}

//! Extract only presentation fields from a one-shot invocation's arguments.

use crate::agents::AgentKind;
use std::{ffi::OsStr, os::unix::ffi::OsStrExt, path::Path};

pub(super) struct Invocation<'a> {
    pub agent: AgentKind,
    pub model: Option<&'a str>,
    pub effort: Option<&'a str>,
    pub cd: Option<&'a Path>,
    pub output: Option<&'a Path>,
}

fn claude_version(path: &Path) -> bool {
    path.parent()
        .is_some_and(|p| p.ends_with("claude/versions"))
}

pub(super) fn orphan_name(name: &[u8]) -> bool {
    matches!(name, b"codex" | b"node" | b"agy")
        || (name.contains(&b'.')
            && name
                .split(|&b| b == b'.')
                .all(|part| !part.is_empty() && part.iter().all(u8::is_ascii_digit)))
}

#[derive(Clone, Copy)]
enum Arity {
    Flag,
    Value,
    List,
}

// Startup flags from the CLI references and the captured --help facts in
// docs/03-architecture-spec.md §9. The lists model consumption, not display.
fn arity(agent: AgentKind, option: &[u8]) -> Option<Arity> {
    use AgentKind::*;
    use Arity::*;
    Some(match (agent, option) {
        (_, b"-m" | b"--model") => Value,
        (
            Codex,
            b"-c"
            | b"--config"
            | b"-C"
            | b"--cd"
            | b"-p"
            | b"--profile"
            | b"-s"
            | b"--sandbox"
            | b"-a"
            | b"--ask-for-approval"
            | b"--enable"
            | b"--disable"
            | b"--add-dir"
            | b"--local-provider"
            | b"--remote"
            | b"--remote-auth-token-env"
            | b"-i"
            | b"--image"
            | b"-o"
            | b"--output-last-message"
            | b"--output-schema"
            | b"--color"
            | b"--thread-source"
            | b"--cyber-access-program",
        ) => Value,
        (
            Codex,
            b"--skip-git-repo-check"
            | b"--no-daemon"
            | b"--full-auto"
            | b"--oss"
            | b"--ephemeral"
            | b"--json"
            | b"--experimental-json"
            | b"--ignore-rules"
            | b"--ignore-user-config"
            | b"--trust"
            | b"--worktree"
            | b"--all"
            | b"--last"
            | b"--dangerously-bypass-approvals-and-sandbox"
            | b"--yolo"
            | b"--dangerously-bypass-hook-trust"
            | b"--approve-for-me"
            | b"--not-so-yolo",
        ) => Flag,
        (
            Claude,
            b"--add-dir"
            | b"--mcp-config"
            | b"--allowedTools"
            | b"--allowed-tools"
            | b"--disallowedTools"
            | b"--disallowed-tools"
            | b"--tools"
            | b"--plugin-dir"
            | b"--setting-sources",
        ) => List,
        (
            Claude | Agy | Pi,
            b"--system-prompt"
            | b"--append-system-prompt"
            | b"--system-prompt-file"
            | b"--append-system-prompt-file"
            | b"--settings"
            | b"--session-id"
            | b"--mode"
            | b"--input-format"
            | b"--output-format"
            | b"--json-schema",
        ) => Value,
        (
            Claude | Agy,
            b"--effort" | b"--agent" | b"--agents" | b"--resume" | b"--fallback-model",
        ) => Value,
        (
            Claude,
            b"-r"
            | b"--from-pr"
            | b"--advisor"
            | b"--environment"
            | b"--exec"
            | b"--metadata"
            | b"-n"
            | b"--name"
            | b"--permission-mode"
            | b"--max-budget-usd"
            | b"--max-turns"
            | b"--debug-file"
            | b"--file"
            | b"--betas"
            | b"--permission-prompt-tool"
            | b"--remote-control-session-name",
        ) => Value,
        (
            Agy,
            b"--add-dir"
            | b"--mcp-config"
            | b"--allowedTools"
            | b"--allowed-tools"
            | b"--disallowedTools"
            | b"--disallowed-tools"
            | b"--tools"
            | b"--conversation"
            | b"-i"
            | b"--prompt-interactive"
            | b"--print-timeout"
            | b"--project"
            | b"--log-file",
        ) => Value,
        (
            Claude | Agy,
            b"-c"
            | b"--continue"
            | b"--dangerously-skip-permissions"
            | b"--disable-slash-commands"
            | b"--remote-control"
            | b"--verbose",
        ) => Flag,
        (
            Claude,
            b"--allow-dangerously-skip-permissions"
            | b"--debug"
            | b"-d"
            | b"--no-chrome"
            | b"--chrome"
            | b"--no-session-persistence"
            | b"--strict-mcp-config"
            | b"--fork-session"
            | b"--ide"
            | b"--include-hook-events"
            | b"--include-partial-messages"
            | b"--init"
            | b"--maintenance"
            | b"--forward-subagent-text"
            | b"--replay-user-messages"
            | b"--exclude-dynamic-system-prompt-sections",
        ) => Flag,
        (Agy, b"--sandbox" | b"--remote-agent" | b"--new-project") => Flag,
        (
            Pi,
            b"--thinking" | b"--provider" | b"--api-key" | b"--models" | b"--list-models"
            | b"--session" | b"--fork" | b"--session-dir" | b"--agent-dir" | b"--tools" | b"-e"
            | b"--extension" | b"--skill" | b"--prompt-template" | b"--theme" | b"--use-theme"
            | b"--tui-mode" | b"--export" | b"--mcp-config",
        ) => Value,
        (
            Pi,
            b"-c"
            | b"--continue"
            | b"-r"
            | b"--resume"
            | b"--no-session"
            | b"--no-tools"
            | b"-ne"
            | b"--no-extensions"
            | b"-ns"
            | b"--no-skills"
            | b"-np"
            | b"--no-prompt-templates"
            | b"-nt"
            | b"--no-themes"
            | b"-nc"
            | b"--no-context-files"
            | b"--no-mcp"
            | b"-a"
            | b"--approve"
            | b"-na"
            | b"--no-approve"
            | b"--offline"
            | b"--verbose",
        ) => Flag,
        _ => return None,
    })
}

fn model_id(value: &str) -> Option<&str> {
    let bytes = value.as_bytes();
    let (&first, rest) = bytes.split_first()?;
    (bytes.len() <= 80
        && first.is_ascii_alphanumeric()
        && rest
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || b"._:/@+-".contains(b)))
    .then_some(value)
}

fn thinking_level(value: &str) -> Option<&str> {
    matches!(
        value,
        "minimal" | "low" | "medium" | "high" | "xhigh" | "max" | "off"
    )
    .then_some(value)
}

fn split_option(arg: &OsStr) -> (&[u8], Option<&OsStr>) {
    let bytes = arg.as_encoded_bytes();
    bytes
        .iter()
        .position(|&b| b == b'=')
        .map_or((bytes, None), |eq| {
            (&bytes[..eq], Some(OsStr::from_bytes(&bytes[eq + 1..])))
        })
}

fn env_command<'a, 'arg>(mut args: &'a [&'arg OsStr]) -> Option<&'a [&'arg OsStr]> {
    let mut options = true;
    while let Some((&raw, rest)) = args.split_first() {
        let (option, inline) = split_option(raw);
        if options && option.starts_with(b"-") {
            args = match option {
                b"--" => {
                    options = false;
                    rest
                }
                b"-" | b"-i" | b"--ignore-environment" | b"-v" => rest,
                b"-u" | b"--unset" | b"-C" | b"--chdir" | b"-P" => match inline {
                    Some(_) => rest,
                    None => rest.get(1..)?,
                },
                // In particular, env -S can inject a command from one value.
                _ => return None,
            };
        } else if inline.is_some() && !option.contains(&b'/') {
            args = rest;
        } else {
            return Some(args);
        }
    }
    None
}

fn effort(config: &OsStr) -> Option<&str> {
    let raw = config.to_str()?.split_once('=')?;
    if raw.0.trim() != "model_reasoning_effort" {
        return None;
    }
    let value = raw.1.trim();
    Some(
        value
            .strip_prefix('"')
            .and_then(|s| s.strip_suffix('"'))
            .or_else(|| value.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')))
            .unwrap_or(value),
    )
}

pub(super) fn parse<'a>(args: &[&'a OsStr], executable: &Path) -> Option<Invocation<'a>> {
    let (first, rest) = args.split_first()?;
    let first = Path::new(first);
    let args = match first.file_name()?.to_str()? {
        "env" => env_command(rest)?,
        "node" | "bun" | "sh" | "bash" | "zsh" => rest,
        _ => args,
    };
    let (program, mut args) = args.split_first()?;
    let program = Path::new(program);
    let agent = match AgentKind::parse(program.file_name()?.to_str()?) {
        Some(agent) if agent != AgentKind::Shell => agent,
        _ if claude_version(program) || claude_version(executable) => AgentKind::Claude,
        _ => return None,
    };
    let mut invocation = Invocation {
        agent,
        model: None,
        effort: None,
        cd: None,
        output: None,
    };
    let mut matched = false;
    let mut pi_model_effort = None;
    let mut pi_explicit_effort = false;
    while let Some((&raw, rest)) = args.split_first() {
        args = rest;
        if raw == "--" {
            break;
        }
        let (option, inline) = split_option(raw);
        if !option.starts_with(b"-") || raw == "-" {
            if agent == AgentKind::Codex && !matched {
                if !matches!(raw.as_encoded_bytes(), b"exec" | b"e") {
                    return None;
                }
                matched = true;
            }
            // Positional prompts and input files are opaque.
            continue;
        }
        if agent != AgentKind::Codex && matches!(option, b"-p" | b"--print") {
            if agent == AgentKind::Agy {
                if inline.is_none() {
                    let (&prompt, rest) = args.split_first()?;
                    args = rest;
                    matched = true;
                    if prompt == "--" {
                        break;
                    }
                } else {
                    matched = true;
                }
            } else if inline.is_none() {
                matched = true;
            }
            continue;
        }
        let Some(arity) = arity(agent, option) else {
            // This may be an option with opaque or multiple values (e.g. a
            // Pi extension). Stop extracting fields at an ambiguous boundary.
            break;
        };
        if matches!(arity, Arity::Flag) {
            continue;
        }
        let value = if let Some(value) = inline {
            value
        } else if let Some((&value, rest)) = args.split_first() {
            args = rest;
            value
        } else {
            break;
        };
        if value == "--" && inline.is_none() {
            break;
        }
        if matches!(arity, Arity::List) {
            while let Some((&value, rest)) = args.split_first()
                && !value.as_encoded_bytes().starts_with(b"-")
            {
                args = rest;
            }
        }

        match (agent, option) {
            (AgentKind::Pi, b"-m" | b"--model") => {
                let value = value.to_str().unwrap_or_default();
                let (base, suffix) = value.split_once(':').unwrap_or((value, ""));
                invocation.model = model_id(base);
                pi_model_effort = invocation.model.and(thinking_level(suffix));
            }
            (_, b"-m" | b"--model") => invocation.model = value.to_str().and_then(model_id),
            (AgentKind::Codex, b"-c" | b"--config") => {
                if let Some(level) = effort(value) {
                    invocation.effort = thinking_level(level);
                }
            }
            (AgentKind::Codex, b"-C" | b"--cd") => {
                invocation.cd = (!value.is_empty()).then(|| Path::new(value));
            }
            (AgentKind::Codex, b"-o" | b"--output-last-message") if matched => {
                invocation.output = (!value.is_empty()).then(|| Path::new(value));
            }
            (AgentKind::Claude | AgentKind::Agy, b"--effort") => {
                invocation.effort = value.to_str().and_then(thinking_level);
            }
            (AgentKind::Pi, b"--thinking") => {
                pi_explicit_effort = true;
                invocation.effort = value.to_str().and_then(thinking_level);
            }
            _ => (),
        }
    }
    if agent == AgentKind::Pi && !pi_explicit_effort {
        invocation.effort = pi_model_effort;
    }
    matched.then_some(invocation)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_and_opaque_option_values_never_become_metadata() {
        let cases: &[&[&str]] = &[
            &["claude", "-p", "--system-prompt", "--model=SECRET"],
            &["claude", "-p", "--append-system-prompt", "-m SECRET"],
            &["claude", "-p", "--settings", "--effort=SECRET"],
            &["claude", "-p", "--mcp-config", "--model=SECRET", "mcp.json"],
            &["claude", "-p", "--allowedTools", "-m", "SECRET"],
            &["claude", "-p", "--disallowed-tools", "--model=SECRET"],
            &["agy", "--add-dir", "-p", "-p", "--model=SECRET"],
            &["agy", "-p", "-m", "SECRET"],
            &["agy", "--print=--model=SECRET"],
            &["pi", "-p", "--api-key", "--model=SECRET", "-m SECRET"],
            &["pi", "-p", "--extension-option", "x", "--model=SECRET"],
            &["pi", "-p", "--", "--model=SECRET", "-m", "SECRET"],
            &["codex", "exec", "--add-dir", "--output-last-message=SECRET"],
            &["codex", "exec", "--output-schema", "-m", "SECRET"],
        ];
        for case in cases {
            let args = case.iter().map(OsStr::new).collect::<Vec<_>>();
            let fields = parse(&args, Path::new("")).expect(case[0]);
            assert!(
                fields.model.is_none()
                    && fields.effort.is_none()
                    && fields.cd.is_none()
                    && fields.output.is_none(),
                "{case:?}"
            );
        }
    }

    #[test]
    fn validates_model_ids_and_efforts_including_pi_suffixes() {
        let parse_fields = |args: &[&'static str]| {
            let args = args.iter().copied().map(OsStr::new).collect::<Vec<_>>();
            let call = parse(&args, Path::new("")).unwrap();
            (call.model, call.effort)
        };
        assert_eq!(model_id("A1._:/@+-"), Some("A1._:/@+-"));
        assert!(model_id(&"a".repeat(80)).is_some());
        assert!(model_id(&"a".repeat(81)).is_none());
        assert_eq!(
            parse_fields(&["claude", "-p", "-m", "model secret", "--effort=SECRET"]),
            (None, None)
        );
        assert_eq!(
            parse_fields(&[
                "codex",
                "exec",
                "--model=-SECRET",
                "-c",
                "model_reasoning_effort=SECRET"
            ]),
            (None, None)
        );
        assert_eq!(
            parse_fields(&["pi", "-p", "--model", "vendor/a:SECRET:high"]),
            (Some("vendor/a"), None)
        );
        assert_eq!(
            parse_fields(&["pi", "-p", "--model", "vendor/a:high"]),
            (Some("vendor/a"), Some("high"))
        );
        assert_eq!(
            parse_fields(&["pi", "-p", "--thinking=off", "--model", "a:max"]),
            (Some("a"), Some("off"))
        );
    }

    #[test]
    fn parses_supported_invocations() {
        use AgentKind::*;
        type Case<'a> = (
            &'a [&'a str],
            AgentKind,
            Option<&'a str>,
            Option<&'a str>,
            Option<&'a str>,
            Option<&'a str>,
        );
        let cases: &[Case<'_>] = &[
            (
                &[
                    "/vendor/bin/codex",
                    "-a",
                    "never",
                    "--enable",
                    "x",
                    "exec",
                    "-m",
                    "sol",
                    "-c",
                    "model_reasoning_effort=\"xhigh\"",
                    "-C",
                    "/project",
                    "-o",
                    "result",
                    "-",
                ][..],
                Codex,
                Some("sol"),
                Some("xhigh"),
                Some("/project"),
                Some("result"),
            ),
            (
                &[
                    "codex",
                    "--model=sol",
                    "--config=model_reasoning_effort='high'",
                    "e",
                    "--cd=project",
                    "--output-last-message=out",
                ],
                Codex,
                Some("sol"),
                Some("high"),
                Some("project"),
                Some("out"),
            ),
            (
                &["/bin/sh", "/tmp/codex", "exec"],
                Codex,
                None,
                None,
                None,
                None,
            ),
            (
                &[
                    "/usr/local/bin/node",
                    "/node_modules/.bin/pi",
                    "-p",
                    "--thinking=medium",
                    "--model=x",
                ],
                Pi,
                Some("x"),
                Some("medium"),
                None,
                None,
            ),
            (
                &["/bin/sh", "/home/.pi/agent/bin/pi", "-p"],
                Pi,
                None,
                None,
                None,
                None,
            ),
            (&["bun", "pi", "--print"], Pi, None, None, None, None),
            (&["bash", "claude", "-p"], Claude, None, None, None, None),
            (
                &["zsh", "claude", "--print"],
                Claude,
                None,
                None,
                None,
                None,
            ),
            (
                &["/usr/bin/env", "-i", "NAME=value", "pi", "--print"],
                Pi,
                None,
                None,
                None,
                None,
            ),
            (
                &[
                    "/home/claude/versions/2.1.330",
                    "--print",
                    "--effort",
                    "max",
                ],
                Claude,
                None,
                Some("max"),
                None,
                None,
            ),
            (
                &[
                    "agy",
                    "--model",
                    "neon",
                    "-p",
                    "--model=private prompt",
                    "--effort",
                    "high",
                ],
                Agy,
                Some("neon"),
                Some("high"),
                None,
                None,
            ),
            (
                &["agy", "--print", "--effort=private prompt"],
                Agy,
                None,
                None,
                None,
                None,
            ),
            (
                &["agy", "-p", "private prompt --model=secret"],
                Agy,
                None,
                None,
                None,
                None,
            ),
        ];
        for &(args, agent, model, effort, cd, output) in cases {
            let invocation = parse(
                &args.iter().map(OsStr::new).collect::<Vec<_>>(),
                Path::new(""),
            )
            .expect(args[0]);
            assert_eq!(
                (
                    invocation.agent,
                    invocation.model,
                    invocation.effort,
                    invocation.cd.and_then(Path::to_str),
                    invocation.output.and_then(Path::to_str)
                ),
                (agent, model, effort, cd, output),
                "{args:?}"
            );
        }
        assert_eq!(
            parse(
                &[OsStr::new("renamed"), OsStr::new("-p")],
                Path::new("/home/claude/versions/2.1.330")
            )
            .unwrap()
            .agent,
            Claude
        );
    }

    #[test]
    fn excludes_interactive_and_helper_processes() {
        let cases: &[&[&str]] = &[
            &["codex", "exec-server"],
            &["codex-code-mode-host", "--listen"],
            &["codex", "--model", "exec"],
            &["codex", "resume", "exec"],
            &["codex", "some prompt", "exec"],
            &["codex", "--", "exec"],
            &["node", "/helpers/node_repl", "exec"],
            &["node", "pi", "--model=x"],
            &["claude", "--", "-p"],
            &["/usr/bin/env", "-i", "NAME=value"],
            &["zsh"],
        ];
        for args in cases {
            assert!(
                parse(
                    &args.iter().map(OsStr::new).collect::<Vec<_>>(),
                    Path::new("")
                )
                .is_none(),
                "{args:?}"
            );
        }
        for name in [b"codex".as_slice(), b"node", b"agy", b"2.1.330"] {
            assert!(orphan_name(name));
        }
        for name in [b"sh".as_slice(), b"pi", b"codex-code-mode", b"1..2"] {
            assert!(!orphan_name(name));
        }
    }
}

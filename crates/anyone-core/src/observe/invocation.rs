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

// Known global options that take one value before the Codex subcommand.
fn codex_value(name: &[u8]) -> bool {
    matches!(
        name,
        b"-m"
            | b"--model"
            | b"-c"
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
    )
}

fn non_codex_value(name: &[u8]) -> bool {
    matches!(
        name,
        b"-m"
            | b"--model"
            | b"--effort"
            | b"--thinking"
            | b"--settings"
            | b"--session-id"
            | b"--resume"
            | b"--conversation"
            | b"--provider"
            | b"--mode"
            | b"--output-format"
            | b"--input-format"
            | b"--system-prompt"
            | b"--append-system-prompt"
    )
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
        "env" => {
            let i = rest.iter().position(|arg| {
                let bytes = arg.as_encoded_bytes();
                !bytes.starts_with(b"-") && !bytes.contains(&b'=')
            })?;
            &rest[i..]
        }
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
    while let Some((&raw, rest)) = args.split_first() {
        args = rest;
        let (option, inline) = split_option(raw);
        if raw == "--" {
            break;
        }
        if agent == AgentKind::Codex && !matched && !option.starts_with(b"-") {
            if !matches!(raw.as_encoded_bytes(), b"exec" | b"e") {
                return None;
            }
            matched = true;
            continue;
        }
        if agent != AgentKind::Codex && matches!(option, b"-p" | b"--print") && inline.is_none() {
            matched = true;
            // agy supplies the prompt as this option's value. Even a prompt
            // that looks exactly like a metadata option must be skipped.
            if agent == AgentKind::Agy && !args.is_empty() {
                args = &args[1..];
            }
            continue;
        }
        let takes_value = if agent == AgentKind::Codex {
            codex_value(option)
                || (matched
                    && matches!(
                        option,
                        b"-o" | b"--output-last-message" | b"--output-schema"
                    ))
        } else {
            non_codex_value(option)
        };
        if !takes_value {
            continue;
        }
        let value = match inline {
            Some(value) => value,
            None => match args.split_first() {
                Some((&value, rest)) if !value.as_encoded_bytes().starts_with(b"-") => {
                    args = rest;
                    value
                }
                _ => continue,
            },
        };
        if value.is_empty() {
            continue;
        }
        match (agent, option) {
            (_, b"-m" | b"--model") => invocation.model = value.to_str(),
            (AgentKind::Codex, b"-c" | b"--config") => {
                if let Some(effort) = effort(value) {
                    invocation.effort = Some(effort);
                }
            }
            (AgentKind::Codex, b"-C" | b"--cd") => invocation.cd = Some(Path::new(value)),
            (AgentKind::Codex, b"-o" | b"--output-last-message") => {
                invocation.output = Some(Path::new(value));
            }
            (AgentKind::Claude | AgentKind::Agy, b"--effort") | (AgentKind::Pi, b"--thinking") => {
                invocation.effort = value.to_str();
            }
            _ => (),
        }
    }
    matched.then_some(invocation)
}

#[cfg(test)]
mod tests {
    use super::*;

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

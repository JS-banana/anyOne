//! Extract display fields and the minimum evidence for a one-shot invocation.

use crate::agents::AgentKind;
use anyoned::protocol::Uuid;
use std::{ffi::OsStr, os::unix::ffi::OsStrExt, path::Path};

pub(super) struct Invocation<'a> {
    pub agent: AgentKind,
    pub model: Option<&'a str>,
    pub effort: Option<&'a str>,
    pub cd: Option<&'a Path>,
    pub output: Option<&'a Path>,
    pub codex_run: Option<CodexRun>,
    pub agy_run: Option<AgyRun<'a>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CodexRun {
    New,
    Resume(Uuid),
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
    Optional,
    List,
}

// agy accepts one or two dashes for a named flag. Use this only to
// discover calls, skip their operands, and account for competing writers.
fn agy_flag(option: &[u8]) -> &[u8] {
    option
        .strip_prefix(b"--")
        .or_else(|| option.strip_prefix(b"-"))
        .unwrap_or_default()
}

// Startup flags from the CLI references and the captured --help facts in
// docs/03-architecture-spec.md §9. The lists model consumption, not display.
fn arity(agent: AgentKind, option: &[u8]) -> Option<Arity> {
    use AgentKind::*;
    use Arity::*;
    if agent == Agy {
        return Some(match agy_flag(option) {
            b"c"
            | b"continue"
            | b"dangerously-skip-permissions"
            | b"disable-slash-commands"
            | b"verbose"
            | b"sandbox"
            | b"remote-agent"
            | b"new-project"
            | b"remote-control" => Flag,
            b"p"
            | b"print"
            | b"prompt"
            | b"r"
            | b"resume"
            | b"conversation"
            | b"i"
            | b"prompt-interactive"
            | b"print-timeout"
            | b"project"
            | b"log-file"
            | b"m"
            | b"model"
            | b"effort"
            | b"agent"
            | b"add-dir"
            | b"settings"
            | b"mode"
            | b"input-format"
            | b"output-format"
            | b"json-schema"
            | b"mcp-config"
            | b"allowedTools"
            | b"allowed-tools"
            | b"disallowedTools"
            | b"disallowed-tools"
            | b"tools"
            | b"agents"
            | b"fallback-model"
            | b"system-prompt"
            | b"append-system-prompt"
            | b"system-prompt-file"
            | b"append-system-prompt-file"
            | b"session-id" => Value,
            _ => return None,
        });
    }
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
            Claude | Pi,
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
        (Claude, b"--effort" | b"--agent" | b"--agents" | b"--fallback-model") => Value,
        (Claude, b"-r" | b"--resume" | b"--from-pr" | b"--remote-control" | b"--rc") => Optional,
        (
            Claude,
            b"--advisor"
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
            Claude,
            b"-c"
            | b"--continue"
            | b"--dangerously-skip-permissions"
            | b"--disable-slash-commands"
            | b"--verbose",
        ) => Flag,
        (
            Claude,
            b"--allow-dangerously-skip-permissions"
            | b"--bare"
            | b"--debug"
            | b"-d"
            | b"--no-chrome"
            | b"--chrome"
            | b"--restricted"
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
        (Claude | Pi, b"-p" | b"--print") => Flag,
        (Pi, b"--list-models") => Optional,
        (
            Pi,
            b"--thinking" | b"--provider" | b"--api-key" | b"--models" | b"--session" | b"--fork"
            | b"--session-dir" | b"--agent-dir" | b"--tools" | b"-e" | b"--extension" | b"--skill"
            | b"--prompt-template" | b"--theme" | b"--use-theme" | b"--tui-mode" | b"--export"
            | b"--mcp-config",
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
    if bytes.len() > 80
        || !first.is_ascii_alphanumeric()
        || !rest
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || b"._:/@+-".contains(b))
    {
        return None;
    }
    let name = if let Some((provider, name)) = value.split_once('/') {
        if !provider
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            || name.contains('/')
        {
            return None;
        }
        name.as_bytes()
    } else {
        bytes
    };
    let known = [
        b"gpt".as_slice(),
        b"codex",
        b"claude",
        b"opus",
        b"sonnet",
        b"haiku",
        b"fable",
        b"gemini",
    ]
    .iter()
    .any(|prefix| {
        name.get(..prefix.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(prefix))
    }) || matches!(name, [b'o' | b'O', digit, ..] if digit.is_ascii_digit());
    known.then_some(value)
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

fn take_value<'arg>(
    arity: Arity,
    inline: Option<&'arg OsStr>,
    args: &mut &[&'arg OsStr],
) -> Option<&'arg OsStr> {
    if matches!(arity, Arity::Flag) {
        return None;
    }
    let value = if let Some(value) = inline {
        value
    } else {
        let (&value, rest) = args.split_first()?;
        if matches!(arity, Arity::Optional) && value.as_encoded_bytes().starts_with(b"-") {
            return None;
        }
        *args = rest;
        value
    };
    if matches!(arity, Arity::List) {
        while let Some((&value, rest)) = args.split_first()
            && !value.as_encoded_bytes().starts_with(b"-")
        {
            *args = rest;
        }
    }
    Some(value)
}

fn codex_exec(arg: &[u8]) -> bool {
    matches!(arg, b"exec" | b"e")
}

// Known operands are opaque to the marker search. Unknown options cannot
// prevent recognition, even when their arity blocks metadata extraction.
fn has_one_shot_marker(agent: AgentKind, mut args: &[&OsStr]) -> bool {
    let mut unknown_option = false;
    while let Some((&raw, rest)) = args.split_first() {
        args = rest;
        let (option, inline) = split_option(raw);
        if !option.starts_with(b"-") || raw == "-" {
            if agent == AgentKind::Codex {
                if codex_exec(raw.as_encoded_bytes()) {
                    return true;
                }
                if !unknown_option || raw == "exec-server" {
                    return false;
                }
            }
        } else if option == b"--" {
            return false;
        } else if match agent {
            AgentKind::Agy => matches!(agy_flag(option), b"p" | b"print" | b"prompt"),
            AgentKind::Claude | AgentKind::Pi => {
                matches!(option, b"-p" | b"--print") && inline.is_none()
            }
            _ => false,
        } {
            return true;
        } else if let Some(arity) = arity(agent, option) {
            take_value(arity, inline, &mut args);
        } else {
            unknown_option = true;
        }
    }
    false
}

pub(super) fn parse<'a>(
    args: &[&'a OsStr],
    executable: &Path,
    nonterminal_stdout: impl FnOnce() -> bool,
) -> Option<Invocation<'a>> {
    let (first, rest) = args.split_first()?;
    let first = Path::new(first).file_name()?.to_str()?;
    if let Some(agent) = AgentKind::parse(first).filter(|&agent| agent != AgentKind::Shell)
        && !rest.is_empty()
        && rest.iter().all(|arg| arg.is_empty())
    {
        return nonterminal_stdout().then(|| extract(agent, &[]));
    }
    let args = match first {
        "env" => env_command(rest)?,
        "node" | "bun" | "sh" | "bash" | "zsh" => rest,
        _ => args,
    };
    let (program, args) = args.split_first()?;
    let program = Path::new(program);
    let agent = match AgentKind::parse(program.file_name()?.to_str()?) {
        Some(agent) if agent != AgentKind::Shell => agent,
        _ if claude_version(program) || claude_version(executable) => AgentKind::Claude,
        _ => return None,
    };
    // agy can take "--" as a flag value. Its scans consume operands
    // before recognizing an end-of-options marker.
    let args = if agent == AgentKind::Agy {
        args
    } else {
        args.split(|&arg| arg == "--").next()?
    };
    has_one_shot_marker(agent, args).then(|| extract(agent, args))
}

pub(super) struct AgyRun<'a> {
    pub claims: Vec<Uuid>,
    pub prompt: Option<&'a str>,
}

fn agy_run<'a>(args: &[&'a OsStr]) -> Option<AgyRun<'a>> {
    // A command that cannot publish events can still be a competing
    // writer. Reserve an explicit UUID independently of body authorization.
    if let Some(run) = agy_print(args) {
        return Some(run);
    }
    let mut rest = args;
    let mut claims = Vec::new();
    while let Some((&raw, tail)) = rest.split_first() {
        rest = tail;
        if raw == "--" {
            break;
        }
        let (option, inline) = split_option(raw);
        let Some(shape) = arity(AgentKind::Agy, option) else {
            continue;
        };
        if let Some(value) = take_value(shape, inline, &mut rest)
            && matches!(agy_flag(option), b"r" | b"resume" | b"conversation")
            && let Ok(raw) = value.as_bytes().try_into()
            && let Some(id) = Uuid::new(raw)
        {
            claims.push(id);
        }
    }
    // Multiple spellings may be combined. Don't guess which one wins.
    claims.sort_unstable();
    claims.dedup();
    (!claims.is_empty()).then_some(AgyRun {
        claims,
        prompt: None,
    })
}

// Restrict event attribution to a direct local print invocation.
fn agy_print<'a>(mut args: &[&'a OsStr]) -> Option<AgyRun<'a>> {
    let mut resume = None;
    let mut prompt = None;
    let mut format = None;
    while let Some((&raw, rest)) = args.split_first() {
        args = rest;
        let (option, inline) = split_option(raw);
        match option {
            b"--sandbox" | b"--disable-slash-commands" | b"--verbose" if inline.is_none() => {
                continue;
            }
            b"-p" | b"--print" | b"--prompt" | b"--conversation" | b"-r" | b"--resume"
            | b"--output-format" | b"--print-timeout" | b"--model" | b"--effort"
            | b"--settings" | b"--mode" | b"--input-format" | b"--add-dir" => (),
            _ => return None,
        }
        let value = take_value(Arity::Value, inline, &mut args)?.to_str()?;
        if value.is_empty() || (inline.is_none() && value.starts_with('-')) {
            return None;
        }
        match option {
            b"-p" | b"--print" | b"--prompt" => {
                if prompt.replace(value).is_some()
                    || value.trim().is_empty()
                    || value.len() > 64 * 1024
                    || value.contains("</USER_REQUEST>")
                {
                    return None;
                }
            }
            b"--conversation" | b"-r" | b"--resume" => {
                let id = Uuid::new(value.as_bytes().try_into().ok()?)?;
                if resume.replace(id).is_some() {
                    return None;
                }
            }
            b"--input-format" if value != "text" => return None,
            b"--output-format" if format.replace(value).is_some() => return None,
            _ => (),
        }
    }
    let prompt = prompt.filter(|_| format == Some("json"));
    (resume.is_some() || prompt.is_some()).then(|| AgyRun {
        claims: resume.into_iter().collect(),
        prompt,
    })
}

// Only the actual foreground executable and a matching live protocol
// report may authorize a temporary identity. Never use argv[0] alone.
pub(super) fn interactive<'a>(args: &[&'a OsStr], executable: &Path) -> Option<Invocation<'a>> {
    let (argv0, rest) = args.split_first()?;
    let name = Path::new(argv0).file_name()?.to_str()?;
    let program = executable.file_name()?.to_str()?;
    let (agent, args) = match program {
        "codex" | "agy" | "pi" | "claude" if name == program => (AgentKind::parse(program)?, rest),
        _ if claude_version(executable) && (name == "claude" || name == program) => {
            (AgentKind::Claude, rest)
        }
        "node" | "bun" if name == "pi" && rest.iter().all(|arg| arg.is_empty()) => {
            (AgentKind::Pi, rest)
        }
        "node" | "bun" if name == program => {
            let (script, params) = rest.split_first()?;
            if Path::new(script).file_name()? != "pi" {
                return None;
            }
            (AgentKind::Pi, params)
        }
        _ => return None,
    };
    let end = args.iter().position(|&a| a == "--").unwrap_or(args.len());
    let args = &args[..end];
    if has_one_shot_marker(agent, args) {
        return None;
    }
    let mut tail = args;
    let mut first = true;
    while let Some((&arg, rest)) = tail.split_first() {
        tail = rest;
        let (name, inline) = split_option(arg);
        if !name.starts_with(b"-") {
            if first
                && match agent {
                    AgentKind::Codex => matches!(
                        name,
                        b"exec"
                            | b"e"
                            | b"app-server"
                            | b"exec-server"
                            | b"mcp"
                            | b"mcp-server"
                            | b"login"
                            | b"logout"
                            | b"review"
                            | b"app"
                            | b"cloud"
                            | b"completion"
                            | b"debug"
                            | b"sandbox"
                    ),
                    AgentKind::Claude => matches!(
                        name,
                        b"mcp" | b"doctor" | b"auth" | b"plugin" | b"install" | b"update"
                    ),
                    AgentKind::Agy => matches!(
                        name,
                        b"models" | b"usage" | b"conversations" | b"help" | b"install"
                    ),
                    AgentKind::Pi => matches!(name, b"install" | b"remove" | b"update" | b"list"),
                    AgentKind::Shell => true,
                }
            {
                return None;
            }
            first = false;
            continue;
        }
        if matches!(
            name,
            b"--help"
                | b"-h"
                | b"--version"
                | b"--remote"
                | b"--remote-agent"
                | b"--remote-control"
                | b"--print"
                | b"--output-format"
                | b"--input-format"
                | b"--list-models"
                | b"--export"
        ) || (agent == AgentKind::Agy && name == b"--prompt")
            || (agent == AgentKind::Pi && name == b"--mode")
        {
            return None;
        }
        if let Some(shape) = arity(agent, name) {
            take_value(shape, inline, &mut tail);
        }
    }
    Some(extract(agent, args))
}

// A process node can survive ambiguous flags. Reading a transcript requires
// an unambiguous local exec or an explicit resume UUID. Never retain prompts.
fn codex_run(mut args: &[&OsStr]) -> Option<CodexRun> {
    let mut positions = [None; 3];
    let mut next = positions.iter_mut();
    while let Some((&raw, rest)) = args.split_first() {
        args = rest;
        let (option, inline) = split_option(raw);
        if !option.starts_with(b"-") || raw == "-" {
            if let Some(slot) = next.next() {
                *slot = Some(raw.as_bytes());
            }
            continue;
        }
        if matches!(
            option,
            b"--ephemeral" | b"--remote" | b"--cloud" | b"--last" | b"--worktree"
        ) {
            return None;
        }
        let arity = arity(AgentKind::Codex, option)?;
        if !matches!(arity, Arity::Flag) {
            take_value(arity, inline, &mut args)?;
        }
    }
    if !codex_exec(positions[0]?) {
        return None;
    }
    match positions[1] {
        Some(b"resume") => Uuid::new(positions[2]?.try_into().ok()?).map(CodexRun::Resume),
        Some(b"fork" | b"review") => None,
        _ => Some(CodexRun::New),
    }
}

fn extract<'arg>(agent: AgentKind, mut args: &[&'arg OsStr]) -> Invocation<'arg> {
    let mut invocation = Invocation {
        agent,
        model: None,
        effort: None,
        cd: None,
        output: None,
        agy_run: (agent == AgentKind::Agy).then(|| agy_run(args)).flatten(),
        codex_run: (agent == AgentKind::Codex)
            .then(|| codex_run(args))
            .flatten(),
    };
    let mut past_exec = false;
    let mut pi_model_effort = None;
    let mut pi_explicit_effort = false;
    while let Some((&raw, rest)) = args.split_first() {
        args = rest;
        let (option, inline) = split_option(raw);
        if !option.starts_with(b"-") || raw == "-" {
            past_exec |= agent == AgentKind::Codex && codex_exec(raw.as_encoded_bytes());
            continue;
        }
        let Some(arity) = arity(agent, option) else {
            break;
        };
        let Some(value) = take_value(arity, inline, &mut args) else {
            continue;
        };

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
            (AgentKind::Codex, b"-o" | b"--output-last-message") if past_exec => {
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
    invocation
}

#[cfg(test)]
mod tests {
    use super::{parse as parse_with_stdout, *};

    fn parse<'a>(args: &[&'a OsStr], executable: &Path) -> Option<Invocation<'a>> {
        parse_with_stdout(args, executable, || {
            panic!("ordinary argv must not probe stdout")
        })
    }

    #[test]
    fn agy_equivalent_flags_reserve_the_uuid_without_authorizing_events() {
        let id = "12345678-1234-1234-1234-123456789abc";
        let claim = |flags: &[&str]| {
            let argv: Vec<_> = flags.iter().map(OsStr::new).collect();
            let run = parse(&argv, Path::new("/bin/agy"))?.agy_run?;
            assert!(run.prompt.is_none(), "noncanonical flags must be log-only");
            Some(run.claims)
        };
        let expected = Uuid::new(id.as_bytes().try_into().unwrap()).unwrap();
        for flags in [
            &["agy", "-conversation", id, "-p", "go"][..],
            &["agy", &format!("--r={id}"), "-p", "go"],
            &["agy", "-resume", id, "-prompt", "go"],
            &["agy", "--conversation", id, "--p=go"],
            &["agy", &format!("-conversation={id}"), "-print", "go"],
            &["agy", "--resume", id, "-r", id, "-p", "go"],
            &["agy", "-p", "--", "--r", id],
        ] {
            let mut args = flags.to_vec();
            args.push("--output-format=json");
            assert_eq!(claim(&args), Some(vec![expected]), "{args:?}");
        }
        let other = "23456789-1234-1234-1234-123456789abc";
        assert_eq!(
            claim(&["agy", "-r", other, "-conversation", id, "--p=go"]),
            Some(vec![
                expected,
                Uuid::new(other.as_bytes().try_into().unwrap()).unwrap()
            ])
        );
        let operand = format!("-conversation={id}");
        assert_eq!(claim(&["agy", "-settings", &operand, "-p", "go"]), None);
        assert_eq!(claim(&["agy", "--p", &operand]), None);
        assert_eq!(claim(&["agy", "-p", "go", "--", &operand]), None);
        assert_eq!(claim(&["agy", "---r", id, "-p", "go"]), None);
    }

    #[test]
    fn agy_single_print_requires_an_unambiguous_local_json_request() {
        let id = "12345678-1234-1234-1234-123456789abc";
        let run = |args: &[&str]| {
            let args: Vec<_> = args.iter().map(OsStr::new).collect();
            let p = parse(&args, Path::new("/bin/agy"))?;
            let request = p.agy_run?;
            assert!(request.claims.len() <= 1);
            Some((
                request.claims.first().copied(),
                request.prompt.map(str::to_owned),
            ))
        };
        assert_eq!(
            run(&[
                "agy",
                "--sandbox",
                "--settings",
                "{}",
                "--model",
                "gemini-4-neon-high",
                "--output-format",
                "json",
                "-p",
                "hi"
            ]),
            Some((None, Some("hi".into())))
        );
        for option in ["--conversation", "--resume", "-r"] {
            let uuid = Uuid::new(id.as_bytes().try_into().unwrap());
            for flags in [
                [
                    "agy",
                    "--dangerously-skip-permissions",
                    option,
                    id,
                    "--output-format=json",
                    "-p",
                    "again",
                ],
                ["agy", option, id, "--agent", "custom", "-p", "again"],
            ] {
                assert_eq!(run(&flags), Some((uuid, None)));
            }
            assert_eq!(
                run(&["agy", option, id, "--output-format=json", "--prompt=go"]),
                Some((uuid, Some("go".into())))
            );
            assert_eq!(
                run(&["agy", "--print", "hi", option, id]),
                Some((uuid, None))
            );
        }
        for tail in [
            &["--continue"][..],
            &["--project", "x"],
            &["--remote-agent"],
            &["--input-format", "stream-json"],
            &["--conversation", "unknown"],
            &["--output-format", "text"],
            &["-p", "another"],
            &["--weird"],
            &["other"],
        ] {
            let mut args = vec!["agy", "--output-format", "json", "-p", "go"];
            args.extend_from_slice(tail);
            assert_eq!(run(&args), None);
        }
        assert!(run(&["agy", "--output-format", "json", "-p", "-"]).is_none());
        assert!(run(&["agy", "--output-format", "json", "-p", "</USER_REQUEST>"]).is_none());
        assert!(run(&["agy", "--output-format", "json", "--", "-p", "anything"]).is_none());
    }

    #[test]
    fn rollout_reads_require_local_exec_or_explicit_resume() {
        let id = "12345678-1234-1234-1234-123456789abc";
        let run = |args: &[&str]| {
            let args: Vec<_> = args.iter().map(OsStr::new).collect();
            parse(&args, Path::new("/usr/bin/codex")).unwrap().codex_run
        };
        assert_eq!(run(&["codex", "exec", "--json", "-"]), Some(CodexRun::New));
        assert_eq!(
            run(&["node", "/bin/codex", "exec", "resume", "-m", "sol", id, "-"]),
            Some(CodexRun::Resume(
                Uuid::new(id.as_bytes().try_into().unwrap()).unwrap()
            ))
        );
        for option in [
            "--ephemeral",
            "--remote",
            "fork",
            "review",
            "resume",
            "--unknown",
        ] {
            assert_eq!(run(&["codex", "exec", option, "prompt"]), None);
        }
        assert_eq!(run(&["codex", "exec", "resume", "--last", "-"]), None);
        assert_eq!(run(&["claude", "-p", "prompt"]), None);
    }

    #[test]
    fn rewritten_title_requires_nonterminal_stdout_and_multiple_arguments() {
        let node = Path::new("/usr/local/bin/node");
        let argv = ["pi", "", "", ""].map(OsStr::new);
        let invocation = parse_with_stdout(&argv, node, || true).unwrap();
        assert_eq!(invocation.agent, AgentKind::Pi);
        assert!(invocation.model.is_none());
        assert!(invocation.effort.is_none());
        assert!(invocation.cd.is_none());
        assert!(invocation.output.is_none());
        assert!(parse_with_stdout(&argv, node, || false).is_none());
        assert!(parse(&argv[..1], node).is_none());
        assert!(parse(&["shell", ""].map(OsStr::new), node).is_none());
        assert!(parse(&["node", "pi", ""].map(OsStr::new), node).is_none());
    }

    #[test]
    fn prompt_and_opaque_option_values_never_become_metadata() {
        let cases: &[&[&str]] = &[
            &["claude", "-p", "--system-prompt", "--model=SECRET"],
            &[
                "claude",
                "-p",
                "--resume",
                "--system-prompt",
                "--model=SECRET",
            ],
            &[
                "claude",
                "-p",
                "--resume",
                "--system-prompt",
                "--model=gpt-SECRET",
            ],
            &[
                "claude",
                "-p",
                "--from-pr",
                "--system-prompt",
                "--model=gpt-SECRET",
            ],
            &[
                "claude",
                "-p",
                "--remote-control",
                "--system-prompt",
                "--model=gpt-SECRET",
            ],
            &[
                "pi",
                "-p",
                "--list-models",
                "--system-prompt",
                "--model=gpt-SECRET",
            ],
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
    fn recognizes_markers_after_an_unknown_option_without_extracting_its_payload() {
        let cases: &[&[&str]] = &[
            &["claude", "--future-option", "-p", "--model=gpt-SECRET"],
            &[
                "claude",
                "--future-option",
                "opaque",
                "--bare",
                "-p",
                "--model=gpt-SECRET",
            ],
            &[
                "codex",
                "--future-option",
                "opaque",
                "e",
                "--model=gpt-SECRET",
            ],
            &[
                "agy",
                "--future-option",
                "opaque",
                "--print",
                "--model=gpt-SECRET",
            ],
            &[
                "pi",
                "--future-option",
                "opaque",
                "-p",
                "--model=gpt-SECRET",
            ],
        ];
        for case in cases {
            let args = case.iter().map(OsStr::new).collect::<Vec<_>>();
            let call = parse(&args, Path::new("")).unwrap();
            assert_eq!(
                (call.model, call.effort, call.cd, call.output),
                (None, None, None, None)
            );
        }
        let positive = |args: &[&'static str]| {
            let args = args.iter().copied().map(OsStr::new).collect::<Vec<_>>();
            parse(&args, Path::new("")).unwrap().model
        };
        assert_eq!(
            positive(&[
                "claude",
                "--bare",
                "-p",
                "--resume",
                "session",
                "--model=gpt-SECRET"
            ]),
            Some("gpt-SECRET")
        );
        assert_eq!(
            positive(&["claude", "-p", "--from-pr=123", "--model=Sonnet"]),
            Some("Sonnet")
        );
        assert_eq!(
            positive(&["claude", "-p", "--resume", "--model=SECRET"]),
            None
        );
    }

    #[test]
    fn validates_model_ids_and_efforts_including_pi_suffixes() {
        let parse_fields = |args: &[&'static str]| {
            let args = args.iter().copied().map(OsStr::new).collect::<Vec<_>>();
            let call = parse(&args, Path::new("")).unwrap();
            (call.model, call.effort)
        };
        for value in [
            "gpt",
            "gpt-SECRET",
            "OPENAI-CODEX/GPT-5",
            "o3",
            "O4-mini",
            "Codex",
            "Anthropic/Claude-Sonnet-4.5",
            "Opus",
            "sonnet",
            "haiku",
            "fable",
            "Google/Gemini-3.1._:@+-",
        ] {
            assert_eq!(model_id(value), Some(value));
        }
        for value in [
            "SECRET",
            "OpenAI/SECRET",
            "open_ai/gpt-5",
            "google/gemini/more",
            "o",
            "openai",
            "gpt secret",
            "-openai/gpt",
            " /gpt-5",
            "gpt-🦀",
        ] {
            assert_eq!(model_id(value), None);
        }
        assert!(model_id(&format!("gpt{}", "a".repeat(77))).is_some());
        assert!(model_id(&format!("gpt{}", "a".repeat(78))).is_none());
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
            parse_fields(&["pi", "-p", "--model", "vendor/sonnet:SECRET:high"]),
            (Some("vendor/sonnet"), None)
        );
        assert_eq!(
            parse_fields(&["pi", "-p", "--model", "vendor/sonnet:high"]),
            (Some("vendor/sonnet"), Some("high"))
        );
        assert_eq!(
            parse_fields(&["pi", "-p", "--thinking=off", "--model", "sonnet:max"]),
            (Some("sonnet"), Some("off"))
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
                    "gpt-sol",
                    "-c",
                    "model_reasoning_effort=\"xhigh\"",
                    "-C",
                    "/project",
                    "-o",
                    "result",
                    "-",
                ][..],
                Codex,
                Some("gpt-sol"),
                Some("xhigh"),
                Some("/project"),
                Some("result"),
            ),
            (
                &[
                    "codex",
                    "--model=gpt-sol",
                    "--config=model_reasoning_effort='high'",
                    "e",
                    "--cd=project",
                    "--output-last-message=out",
                ],
                Codex,
                Some("gpt-sol"),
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
                    "--model=claude-x",
                ],
                Pi,
                Some("claude-x"),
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
                    "gemini-neon",
                    "-p",
                    "--model=private prompt",
                    "--effort",
                    "high",
                ],
                Agy,
                Some("gemini-neon"),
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
            &["node", "pi", "--model=claude-x"],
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

mod deliver;
mod payload;
mod settings;

use payload::{Delivery, Fields, VERSION};
use serde::Deserialize;
use serde_json::Value;
use settings::{MANAGED_CLAUDE, Settings};
use std::env;
use std::ffi::OsStr;
use std::io::{self, Read, Write};
use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::process::{Command, ExitCode, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_INPUT: usize = 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Claude,
    Agy,
}

fn main() -> ExitCode {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let [tap, kind, flag, home] = args.as_slice() else {
        return ExitCode::from(2);
    };
    let kind = match kind.to_str() {
        Some("claude") => Kind::Claude,
        Some("agy") => Kind::Agy,
        _ => return ExitCode::from(2),
    };
    let home = Path::new(home);
    if tap != "tap" || flag != "--home" || !home.is_absolute() {
        return ExitCode::from(2);
    }
    ExitCode::from(tap_status_line(kind, home, io::stdin().lock()) as u8)
}

fn tap_status_line(kind: Kind, home: &Path, mut input: impl Read) -> i32 {
    let mut bytes = Vec::with_capacity(4096);
    let complete = input
        .by_ref()
        .take((MAX_INPUT + 1) as u64)
        .read_to_end(&mut bytes)
        .is_ok()
        && bytes.len() <= MAX_INPUT;
    let json: Option<Value> = complete
        .then(|| serde_json::from_slice(&bytes).ok())
        .flatten();
    if let (Ok(id), Some(json)) = (env::var("ANYONE_SESSION_ID"), json.as_ref()) {
        let fields = match kind {
            Kind::Claude => payload::Claude::deserialize(json).map(Fields::Claude),
            Kind::Agy => payload::Agy::deserialize(json).map(Fields::Agy),
        };
        if let (Ok(fields), Ok(now)) = (fields, SystemTime::now().duration_since(UNIX_EPOCH)) {
            let delivery = Delivery {
                v: VERSION,
                at_ms: now.as_millis() as i64,
                fields,
            };
            let _ = deliver::write(home, &id, &delivery);
        }
    }
    let command = user_command(kind, json.as_ref());
    forward(command.as_deref(), &bytes, input)
}

fn project_dir(json: Option<&Value>) -> Option<&Path> {
    let json = json?;
    fn path(field: &Value) -> Option<&Path> {
        field
            .as_str()
            .filter(|value| !value.is_empty())
            .map(Path::new)
    }
    json.get("workspace")
        .and_then(|workspace| workspace.get("project_dir"))
        .and_then(path)
        .or_else(|| json.get("cwd").and_then(path))
}

fn user_command(kind: Kind, json: Option<&Value>) -> Option<String> {
    let home = env::var_os("HOME").filter(|value| !value.is_empty());
    let user_dir = match kind {
        Kind::Claude => env::var_os("CLAUDE_CONFIG_DIR")
            .filter(|value| !value.is_empty())
            .map(Into::into)
            .or_else(|| home.as_ref().map(|home| Path::new(home).join(".claude"))),
        Kind::Agy => home
            .as_ref()
            .map(|home| Path::new(home).join(".gemini/antigravity-cli")),
    };
    let user_dir = user_dir.as_deref();
    let settings = match kind {
        Kind::Claude => Settings::Claude {
            managed: Path::new(MANAGED_CLAUDE),
            project: project_dir(json).unwrap_or(Path::new(".")),
            user_dir,
        },
        Kind::Agy => Settings::Agy { user_dir },
    };
    status_command(kind, settings)
}

fn status_command(kind: Kind, settings: Settings<'_>) -> Option<String> {
    let mut status = settings.status_line()?;
    if status.get("type")?.as_str()? != "command"
        || (kind == Kind::Agy && status.get("enabled").and_then(Value::as_bool) == Some(false))
    {
        return None;
    }
    let Value::String(command) = status.remove("command")? else {
        return None;
    };
    (!command.trim().is_empty() && !is_tap(&command)).then_some(command)
}

fn is_tap(command: &str) -> bool {
    // Recognize a direct call including the adjacent quoted segments emitted by
    // sh escaping. Leave interpretation of arbitrary shell scripts to /bin/sh.
    fn word(input: &mut &str) -> Option<String> {
        *input = input.trim_start();
        let mut chars = input.char_indices();
        let mut word = String::new();
        let mut quote = None;
        while let Some((index, ch)) = chars.next() {
            match (quote, ch) {
                (None, ch) if ch.is_whitespace() || ";|&<>()".contains(ch) => {
                    *input = &input[index..];
                    return Some(word);
                }
                (None, '\'' | '"') => quote = Some(ch),
                (Some(open), ch) if open == ch => quote = None,
                (None | Some('"'), '\\') => word.push(chars.next()?.1),
                _ => word.push(ch),
            }
        }
        *input = "";
        quote.is_none().then_some(word)
    }

    let mut input = command;
    let Some(mut executable) = word(&mut input) else {
        return false;
    };
    if matches!(executable.as_str(), "exec" | "command") {
        let Some(next) = word(&mut input) else {
            return false;
        };
        executable = next;
    }
    Path::new(&executable).file_name() == Some(OsStr::new("anyone"))
        && word(&mut input).as_deref() == Some("tap")
}

fn forward(command: Option<&str>, bytes: &[u8], mut rest: impl Read) -> i32 {
    let Some(command) = command else {
        let _ = io::copy(&mut rest, &mut io::sink());
        return 0;
    };
    let Ok(mut child) = Command::new("/bin/sh")
        .args(["-c", command])
        .stdin(Stdio::piped())
        .spawn()
    else {
        let _ = io::copy(&mut rest, &mut io::sink());
        return 127;
    };
    if let Some(mut stdin) = child.stdin.take()
        && stdin
            .write_all(bytes)
            .and_then(|()| io::copy(&mut rest, &mut stdin))
            .is_err()
    {
        let _ = io::copy(&mut rest, &mut io::sink());
    }
    child.wait().map_or(127, |status| {
        status
            .code()
            .unwrap_or_else(|| 128 + status.signal().unwrap_or(0))
    })
}

#[cfg(test)]
mod tests;

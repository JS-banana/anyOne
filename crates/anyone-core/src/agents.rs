//! Agent launch/recovery specifications and read-only session metadata.
//! This module never spawns processes or writes vendor data.

mod identity;
#[cfg(test)]
mod tests;
mod title;
pub use identity::{VendorSession, probe_vendor_session, scan_vendor_session};
pub(crate) use identity::{same_cwd, scan_unclaimed_vendor_session};
pub use title::TitleScan;
pub(crate) use title::cleaned_title;

use crate::{env, store::Session};
use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::fs::{File, OpenOptions};
use std::io;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

const MAX_TRANSCRIPT_LINE: usize = 1024 * 1024;

fn open_transcript(path: &Path) -> Option<File> {
    checked_transcript(path).ok()
}

fn checked_transcript(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(file)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AgentKind {
    Claude,
    Codex,
    Agy,
    Pi,
    Shell,
}

impl AgentKind {
    pub fn parse(kind: &str) -> Option<Self> {
        match kind {
            "claude" => Some(Self::Claude),
            "codex" => Some(Self::Codex),
            "agy" => Some(Self::Agy),
            "pi" => Some(Self::Pi),
            "shell" => Some(Self::Shell),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Agy => "agy",
            Self::Pi => "pi",
            Self::Shell => "shell",
        }
    }

    pub(crate) fn from_process(arguments: &[OsString], executable: Option<&Path>) -> Self {
        fn from_path(path: &Path) -> Option<AgentKind> {
            let name = path.file_name()?.to_str()?;
            AgentKind::parse(name).or_else(|| {
                path.parent()?
                    .ends_with("claude/versions")
                    .then_some(AgentKind::Claude)
            })
        }
        if let Some(command) = arguments.first().map(Path::new) {
            if let Some(kind) = from_path(command) {
                return kind;
            }
            if matches!(
                command.file_name().and_then(OsStr::to_str),
                Some("node" | "nodejs" | "sh" | "bash" | "zsh")
            ) && let Some(script) = arguments.get(1).map(Path::new)
            {
                if let Some(kind) = from_path(script) {
                    return kind;
                }
                if script.ends_with("pi-coding-agent/dist/cli.js") {
                    return Self::Pi;
                }
            }
        }
        executable.and_then(from_path).unwrap_or(Self::Shell)
    }
}

pub struct DataDirectories {
    pub claude: PathBuf,
    pub codex: PathBuf,
    pub agy: PathBuf,
    pub pi: PathBuf,
}

impl DataDirectories {
    /// Resolve from the effective child environment, including profile overrides.
    /// Relative CODEX_HOME is relative to the session's working directory.
    pub fn from_environment(variables: &[(OsString, OsString)], cwd: &Path) -> Option<Self> {
        let get = |key: &str| {
            variables
                .iter()
                .rev()
                .find(|(name, _)| name == key)
                .map(|(_, value)| Path::new(value))
        };
        let home = get("HOME").filter(|path| path.is_absolute())?;
        let codex = match get("CODEX_HOME").filter(|path| !path.as_os_str().is_empty()) {
            Some(path) if path.is_absolute() => path.to_path_buf(),
            Some(path) if cwd.is_absolute() => cwd.join(path),
            Some(_) => return None,
            None => home.join(".codex"),
        };
        Some(Self {
            claude: home.join(".claude"),
            codex,
            agy: home.join(".gemini/antigravity-cli"),
            pi: home.join(".pi/agent"),
        })
    }

    fn agy_transcript(&self, id: &str) -> Option<PathBuf> {
        is_file_component(id).then(|| {
            self.agy
                .join("brain")
                .join(id)
                .join(".system_generated/logs/transcript.jsonl")
        })
    }
}

fn is_file_component(id: &str) -> bool {
    Path::new(id).file_name() == Some(OsStr::new(id)) && !id.contains('\0')
}

// Don't derive Debug: argv and the environment can contain private user data.
pub struct LaunchSpec {
    pub argv: Vec<OsString>,
    pub cwd: PathBuf,
    pub env: Vec<(OsString, OsString)>,
    pub ignored_env: Vec<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LaunchError {
    UnknownAgent,
    MissingCli(AgentKind),
    MissingNode,
    InvalidSnapshot,
    CwdUnavailable,
    TranscriptAccess(io::ErrorKind),
}

impl fmt::Display for LaunchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownAgent => f.write_str("未知的 Agent 类型"),
            Self::MissingCli(kind) => write!(f, "找不到 {}", kind.as_str()),
            Self::MissingNode => f.write_str("找不到 node，无法启动 codex"),
            Self::InvalidSnapshot => f.write_str("会话启动快照无效"),
            Self::CwdUnavailable => f.write_str("会话原来的工作目录不可用"),
            Self::TranscriptAccess(io::ErrorKind::PermissionDenied) => {
                f.write_str("没有读取原转录的权限，请恢复访问权限后再试")
            }
            Self::TranscriptAccess(_) => f.write_str("暂时无法确认原转录可读，请稍后再试"),
        }
    }
}

impl std::error::Error for LaunchError {}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NewReason {
    MissingVendorId,
    TranscriptUnavailable,
    TranscriptEmpty,
    Shell,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RecoveryMode {
    /// For pi, the CLI decides whether the ID continues or starts a session.
    Resume,
    New(NewReason),
}

pub struct RecoverySpec {
    pub mode: RecoveryMode,
    pub launch: LaunchSpec,
}

/// Build a fresh launch from the saved snapshot. `anyone_home` is read by env
/// to load hydrated variables, so call this on a background thread.
pub fn launch(
    session: &Session,
    detection: &env::Detection,
    anyone_home: &Path,
) -> Result<LaunchSpec, LaunchError> {
    launch_in_environment(
        session,
        detection,
        env::launch_environment(anyone_home, &session.id),
    )
}

pub(crate) fn launch_in_environment(
    session: &Session,
    detection: &env::Detection,
    variables: Vec<(OsString, OsString)>,
) -> Result<LaunchSpec, LaunchError> {
    let kind = AgentKind::parse(&session.agent_kind).ok_or(LaunchError::UnknownAgent)?;
    build(
        session,
        kind,
        detection,
        merge_environment(session, variables)?,
        None,
    )
}

/// Plan a recovery after the caller confirms the old process is gone.
/// Stats the original cwd and transcript; call only on a background thread.
pub fn recover(
    session: &Session,
    detection: &env::Detection,
    anyone_home: &Path,
    dirs: &DataDirectories,
) -> Result<RecoverySpec, LaunchError> {
    recover_in_environment(
        session,
        detection,
        env::launch_environment(anyone_home, &session.id),
        Some(dirs),
    )
}

pub(crate) fn recover_in_environment(
    session: &Session,
    detection: &env::Detection,
    variables: Vec<(OsString, OsString)>,
    dirs: Option<&DataDirectories>,
) -> Result<RecoverySpec, LaunchError> {
    let kind = AgentKind::parse(&session.agent_kind).ok_or(LaunchError::UnknownAgent)?;
    if !Path::new(&session.cwd).is_dir() {
        return Err(LaunchError::CwdUnavailable);
    }
    let environment = merge_environment(session, variables)?;
    let resolved = DataDirectories::from_environment(&environment.0, Path::new(&session.cwd));
    let target = recovery_target(session, kind, dirs.or(resolved.as_ref()))?;
    let mode = match target {
        Ok(_) => RecoveryMode::Resume,
        Err(reason) => RecoveryMode::New(reason),
    };
    let launch = build(session, kind, detection, environment, target.ok())?;
    Ok(RecoverySpec { mode, launch })
}

fn recovery_target<'a>(
    session: &'a Session,
    kind: AgentKind,
    dirs: Option<&DataDirectories>,
) -> Result<Result<&'a str, NewReason>, LaunchError> {
    if kind == AgentKind::Shell {
        return Ok(Err(NewReason::Shell));
    }
    let Some(id) = session
        .vendor_session_id
        .as_deref()
        .filter(|id| !id.is_empty())
    else {
        return Ok(Err(NewReason::MissingVendorId));
    };
    let invalid = LaunchError::TranscriptAccess(io::ErrorKind::InvalidData);
    let discovered;
    let path = match (kind, session.transcript_path.as_deref()) {
        (AgentKind::Agy, _) => {
            discovered = dirs
                .and_then(|dirs| dirs.agy_transcript(id))
                .ok_or(invalid)?;
            &discovered
        }
        (_, Some(path)) => Path::new(path),
        (AgentKind::Claude | AgentKind::Pi, None) => {
            let Some(path) = identity::find_uuid_transcript(kind, id, dirs.ok_or(invalid)?)
                .map_err(|error| LaunchError::TranscriptAccess(error.kind()))?
            else {
                return Ok(Err(NewReason::TranscriptUnavailable));
            };
            discovered = path;
            &discovered
        }
        _ => return Err(invalid),
    };
    if !path.is_absolute() {
        return Err(invalid);
    }
    match checked_transcript(path).and_then(|file| file.metadata()) {
        Ok(metadata) if metadata.len() == 0 => Ok(Err(NewReason::TranscriptEmpty)),
        Ok(_) => Ok(Ok(id)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            Ok(Err(NewReason::TranscriptUnavailable))
        }
        Err(error) => Err(LaunchError::TranscriptAccess(error.kind())),
    }
}

type Environment = (Vec<(OsString, OsString)>, Vec<String>);

pub(crate) fn session_directories(
    session: &Session,
    variables: Vec<(OsString, OsString)>,
) -> Option<DataDirectories> {
    let (variables, _) = merge_environment(session, variables).ok()?;
    DataDirectories::from_environment(&variables, Path::new(&session.cwd))
}

fn build(
    session: &Session,
    kind: AgentKind,
    detection: &env::Detection,
    (env, ignored_env): Environment,
    resume: Option<&str>,
) -> Result<LaunchSpec, LaunchError> {
    let executable = if kind == AgentKind::Shell {
        env.iter()
            .rev()
            .find(|(key, _)| key == "SHELL")
            .map(|(_, value)| Path::new(value))
            .filter(|path| path.is_absolute())
            .unwrap_or(Path::new("/bin/zsh"))
    } else {
        let agent = detection
            .agents
            .iter()
            .find(|agent| agent.kind == kind.as_str())
            .ok_or(LaunchError::MissingCli(kind))?;
        let path = agent
            .path
            .as_deref()
            .filter(|path| path.is_absolute())
            .ok_or(LaunchError::MissingCli(kind))?;
        if kind == AgentKind::Codex && !agent.node_ok {
            return Err(LaunchError::MissingNode);
        }
        path
    };

    let mut argv = vec![executable.as_os_str().to_owned()];
    if kind == AgentKind::Shell {
        argv.push("-l".into());
    } else {
        if kind == AgentKind::Codex && resume.is_some() {
            argv.push("resume".into());
        }
        if let Some(model) = session.launch.model.as_deref().filter(|m| !m.is_empty()) {
            argv.push(
                if kind == AgentKind::Codex {
                    "-m"
                } else {
                    "--model"
                }
                .into(),
            );
            argv.push(model.into());
        }
        if let Some(effort) = session.launch.effort.as_deref().filter(|e| !e.is_empty()) {
            match kind {
                AgentKind::Codex => {
                    // JSON string escaping is also TOML basic-string escaping
                    // for our input, except that TOML requires DEL to be escaped.
                    let quoted = serde_json::to_string(effort)
                        .map_err(|_| LaunchError::InvalidSnapshot)?
                        .replace('\u{7f}', "\\u007f");
                    argv.push("-c".into());
                    argv.push(format!("model_reasoning_effort={quoted}").into());
                }
                _ => {
                    argv.push(
                        if kind == AgentKind::Pi {
                            "--thinking"
                        } else {
                            "--effort"
                        }
                        .into(),
                    );
                    argv.push(effort.into());
                }
            }
        }
        let extra_args: Vec<String> = serde_json::from_str(&session.launch.extra_args_json)
            .map_err(|_| LaunchError::InvalidSnapshot)?;
        argv.extend(extra_args.into_iter().map(OsString::from));
        match (kind, resume) {
            (AgentKind::Claude, Some(id)) => argv.extend(["--resume".into(), id.into()]),
            (AgentKind::Agy, Some(id)) => argv.extend(["--conversation".into(), id.into()]),
            (AgentKind::Codex, Some(id)) => argv.push(id.into()),
            (AgentKind::Pi, Some(id)) => argv.extend(["--session-id".into(), id.into()]),
            (AgentKind::Claude | AgentKind::Pi, None) => {
                argv.extend(["--session-id".into(), session.id.as_str().into()]);
            }
            _ => (),
        }
    }

    Ok(LaunchSpec {
        argv,
        cwd: PathBuf::from(&session.cwd),
        env,
        ignored_env,
    })
}

fn merge_environment(
    session: &Session,
    mut env: Vec<(OsString, OsString)>,
) -> Result<Environment, LaunchError> {
    let extra_env: BTreeMap<String, String> = serde_json::from_str(&session.launch.extra_env_json)
        .map_err(|_| LaunchError::InvalidSnapshot)?;
    let (ignored_env, applied): (Vec<_>, Vec<_>) = extra_env.into_iter().partition(|(key, _)| {
        matches!(
            key.as_str(),
            "ANYONE_SESSION_ID" | "TERM" | "COLORTERM" | "TERM_PROGRAM"
        )
    });
    env.retain(|(key, _)| !applied.iter().any(|(name, _)| key == name.as_str()));
    env.extend(
        applied
            .into_iter()
            .map(|(key, value)| (key.into(), value.into())),
    );
    Ok((env, ignored_env.into_iter().map(|(key, _)| key).collect()))
}

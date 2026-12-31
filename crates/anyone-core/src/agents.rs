//! Agent launch/recovery specifications and read-only session metadata.
//! This module never spawns processes or writes vendor data.

pub(crate) mod excerpt;
mod identity;
pub(crate) mod lines;
#[path = "../../anyone/src/settings.rs"]
mod settings;
mod tap;
#[cfg(test)]
mod tests;
mod title;
pub(crate) mod usage;
pub(crate) use identity::TranscriptLookup;
pub use identity::{VendorSession, probe_vendor_session, scan_vendor_session};
pub(crate) use identity::{
    matches_recovery, probe_vendor_in_directory, rollout_id, same_cwd, scan_vendor_in_directory,
};
pub(crate) use tap::{TapInvocation, tap_executable};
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

pub(crate) const MAX_TRANSCRIPT_LINE: usize = 1024 * 1024;

fn open_transcript(path: &Path) -> Option<File> {
    checked_transcript(path).ok()
}

pub(crate) fn checked_transcript(path: &Path) -> io::Result<File> {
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
    pub fn from_environment(variables: &[(OsString, OsString)], cwd: &Path) -> Option<Self> {
        let directory = |kind| data_directory(kind, variables, cwd);
        Some(Self {
            claude: directory(AgentKind::Claude)?,
            codex: directory(AgentKind::Codex)?,
            agy: directory(AgentKind::Agy)?,
            pi: directory(AgentKind::Pi)?,
        })
    }

    pub(super) fn for_kind(&self, kind: AgentKind) -> Option<&Path> {
        Some(match kind {
            AgentKind::Claude => &self.claude,
            AgentKind::Codex => &self.codex,
            AgentKind::Agy => &self.agy,
            AgentKind::Pi => &self.pi,
            AgentKind::Shell => return None,
        })
    }

    #[cfg(test)]
    fn agy_transcript(&self, id: &str) -> Option<PathBuf> {
        agy_transcript(&self.agy, id)
    }
}

pub(crate) fn data_directory(
    kind: AgentKind,
    variables: &[(OsString, OsString)],
    cwd: &Path,
) -> Option<PathBuf> {
    let get = |key: &str| {
        variables
            .iter()
            .rev()
            .find(|(name, _)| name == key)
            .map(|(_, value)| Path::new(value))
            .filter(|path| !path.as_os_str().is_empty())
    };
    let (override_key, default) = match kind {
        AgentKind::Claude => (Some("CLAUDE_CONFIG_DIR"), ".claude"),
        AgentKind::Codex => (Some("CODEX_HOME"), ".codex"),
        AgentKind::Agy => (None, ".gemini/antigravity-cli"),
        AgentKind::Pi => (Some("PI_CODING_AGENT_DIR"), ".pi/agent"),
        AgentKind::Shell => return None,
    };
    let absolute = |path: &Path| {
        if path.is_absolute() {
            Some(path.to_path_buf())
        } else {
            cwd.is_absolute().then(|| cwd.join(path))
        }
    };
    match override_key.and_then(get) {
        Some(path) => absolute(path),
        None => Some(absolute(get("HOME")?)?.join(default)),
    }
}

pub(crate) fn agy_transcript(directory: &Path, id: &str) -> Option<PathBuf> {
    is_file_component(id).then(|| {
        directory
            .join("brain")
            .join(id)
            .join(".system_generated/logs/transcript.jsonl")
    })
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
    TranscriptDirectoryConflict,
    TranscriptUnverified,
    UnknownLaunch,
}

impl fmt::Display for LaunchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownAgent => f.write_str("未知的 Agent 类型"),
            Self::MissingCli(kind) => write!(f, "找不到 {}", kind.as_str()),
            Self::MissingNode => f.write_str("找不到 node，无法启动 codex"),
            Self::InvalidSnapshot => f.write_str("会话启动快照无效"),
            Self::CwdUnavailable => f.write_str("会话原来的工作目录不可用"),
            Self::UnknownLaunch => f.write_str("原启动参数无法核实，请重新选择预设"),
            Self::TranscriptDirectoryConflict => f.write_str("原转录与当前启动的数据目录不一致"),
            Self::TranscriptUnverified => f.write_str("无法核实原对话，已保留原记录"),
            Self::TranscriptAccess(io::ErrorKind::NotFound) => {
                f.write_str("找不到原转录，可能已移动或压缩。已保留原记录")
            }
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
    Shell,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RecoveryMode {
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
        None,
    )
}

pub(crate) fn launch_in_environment(
    session: &Session,
    detection: &env::Detection,
    variables: Vec<(OsString, OsString)>,
    tap: Option<TapInvocation<'_>>,
) -> Result<LaunchSpec, LaunchError> {
    let kind = AgentKind::parse(&session.agent_kind).ok_or(LaunchError::UnknownAgent)?;
    build(
        session,
        kind,
        detection,
        merge_environment(session, variables)?,
        None,
        tap,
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
        None,
    )
}

pub(crate) fn recover_in_environment(
    session: &Session,
    detection: &env::Detection,
    variables: Vec<(OsString, OsString)>,
    dirs: Option<&DataDirectories>,
    tap: Option<TapInvocation<'_>>,
) -> Result<RecoverySpec, LaunchError> {
    let kind = AgentKind::parse(&session.agent_kind).ok_or(LaunchError::UnknownAgent)?;
    if !Path::new(&session.cwd).is_dir() {
        return Err(LaunchError::CwdUnavailable);
    }
    let environment = merge_environment(session, variables)?;
    let target = recovery_target(
        session,
        kind,
        &environment.0,
        dirs,
        identity::find_uuid_transcript,
    )?;
    let mode = match target {
        Ok(_) => RecoveryMode::Resume,
        Err(reason) => RecoveryMode::New(reason),
    };
    let launch = build(session, kind, detection, environment, target.ok(), tap)?;
    Ok(RecoverySpec { mode, launch })
}

pub(crate) fn inspect_recovery(
    session: &Session,
    variables: Vec<(OsString, OsString)>,
    transcripts: &mut TranscriptLookup,
    checkpoint: Option<lines::Position>,
) -> Result<RecoveryMode, LaunchError> {
    if !Path::new(&session.cwd).is_dir() {
        return Err(LaunchError::CwdUnavailable);
    }
    if let (Some(position), Some(path)) = (checkpoint, session.transcript_path.as_deref())
        && std::fs::symlink_metadata(path).is_ok_and(|meta| !position.matches(&meta))
    {
        return Err(LaunchError::TranscriptUnverified);
    }
    let kind = AgentKind::parse(&session.agent_kind).ok_or(LaunchError::UnknownAgent)?;
    let (variables, _) = merge_environment(session, variables)?;
    let target = recovery_target(session, kind, &variables, None, |kind, id, directory| {
        transcripts.find(kind, id, directory)
    })?;
    Ok(match target {
        Ok(_) => RecoveryMode::Resume,
        Err(reason) => RecoveryMode::New(reason),
    })
}

fn recovery_target<'a>(
    session: &'a Session,
    kind: AgentKind,
    variables: &[(OsString, OsString)],
    dirs: Option<&DataDirectories>,
    find_transcript: impl FnOnce(AgentKind, &str, &Path) -> io::Result<Option<PathBuf>>,
) -> Result<Result<&'a str, NewReason>, LaunchError> {
    if session.adopted {
        return Err(LaunchError::UnknownLaunch);
    }
    if kind == AgentKind::Shell {
        return Ok(Err(NewReason::Shell));
    }
    let invalid = LaunchError::TranscriptUnverified;
    let access = |error: io::Error| LaunchError::TranscriptAccess(error.kind());
    let Some(id) = session
        .vendor_session_id
        .as_deref()
        .filter(|id| !id.is_empty())
    else {
        if session.transcript_path.is_some()
            || session.vendor_data_dir.is_some()
            || session.observed_model.is_some()
            || session.tap_model.is_some()
            || session.seen_program_status
            || session.context_tokens.is_some()
            || session.cost_usd.is_some()
            || session.retired_usage != Default::default()
            || (session.title.is_some() && !session.title_is_manual)
        {
            return Err(invalid);
        }
        return Ok(Err(NewReason::MissingVendorId));
    };
    if !is_file_component(id) || id.starts_with('-') {
        return Err(invalid);
    }
    let resolved = data_directory(kind, variables, Path::new(&session.cwd));
    let current_dir = dirs
        .and_then(|dirs| dirs.for_kind(kind))
        .or(resolved.as_deref());
    let original_dir = session.vendor_data_dir.as_deref().or(current_dir);
    let discovered;
    let path = if let Some(path) = session.transcript_path.as_deref() {
        Path::new(path)
    } else {
        let directory = original_dir.ok_or(invalid)?;
        discovered = match kind {
            AgentKind::Agy => agy_transcript(directory, id).ok_or(invalid)?,
            AgentKind::Claude | AgentKind::Pi => find_transcript(kind, id, directory)
                .map_err(access)?
                .ok_or(LaunchError::TranscriptAccess(io::ErrorKind::NotFound))?,
            _ => return Err(invalid),
        };
        &discovered
    };
    if !path.is_absolute() {
        return Err(invalid);
    }
    let file = checked_transcript(path).map_err(access)?;
    let path = path.canonicalize().map_err(access)?;
    let directory = current_dir
        .ok_or(invalid)?
        .canonicalize()
        .map_err(|_| LaunchError::TranscriptDirectoryConflict)?;
    let original_matches = session.vendor_data_dir.as_deref().is_none_or(|original| {
        original
            .canonicalize()
            .is_ok_and(|saved| saved == directory)
    });
    let belongs = match kind {
        AgentKind::Agy => agy_transcript(&directory, id).as_ref() == Some(&path),
        AgentKind::Claude => path.starts_with(directory.join("projects")),
        AgentKind::Codex | AgentKind::Pi => path.starts_with(directory.join("sessions")),
        AgentKind::Shell => false,
    };
    if !original_matches || !belongs {
        return Err(LaunchError::TranscriptDirectoryConflict);
    }
    if !identity::matches_recovery(kind, &path, file, id, &session.cwd) {
        return Err(invalid);
    }
    if kind == AgentKind::Agy {
        // The log is only a record of the conversation. The CLI resumes
        // the matching local database, which can be removed separately.
        let db = directory.join("conversations").join(format!("{id}.db"));
        let file = checked_transcript(&db).map_err(access)?;
        if db.canonicalize().map_err(access)? != db || file.metadata().map_err(access)?.len() == 0 {
            return Err(invalid);
        }
    }
    Ok(Ok(id))
}

type Environment = (Vec<(OsString, OsString)>, Vec<String>);

fn build(
    session: &Session,
    kind: AgentKind,
    detection: &env::Detection,
    (env, ignored_env): Environment,
    resume: Option<&str>,
    tap: Option<TapInvocation<'_>>,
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

    let (options, extra) = launch_args(kind, &session.launch)?;
    let mut argv = vec![executable.as_os_str().to_owned()];
    if kind == AgentKind::Codex
        && let Some(id) = resume
    {
        // Codex resume takes [SESSION_ID] [PROMPT]. A preset's optional
        // prompt or variadic --image option must not consume the saved ID.
        argv.extend(["resume".into(), id.into()]);
    }
    argv.extend(options.into_iter().map(OsString::from));
    if let Some(tap) = tap {
        tap.add_settings(&mut argv, kind, &extra, &env, Path::new(&session.cwd));
    }
    argv.extend(extra.into_iter().map(OsString::from));
    if kind != AgentKind::Shell {
        match (kind, resume) {
            (AgentKind::Claude, Some(id)) => argv.extend(["--resume".into(), id.into()]),
            (AgentKind::Agy, Some(id)) => argv.extend(["--conversation".into(), id.into()]),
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

/// Generated options and user arguments, in launch order. Tap injection, when
/// enabled, goes between the two lists and sees the original user arguments.
pub(crate) fn launch_args(
    kind: AgentKind,
    launch: &crate::store::LaunchOptions,
) -> Result<(Vec<String>, Vec<String>), LaunchError> {
    if kind == AgentKind::Shell {
        return Ok((vec!["-l".into()], Vec::new()));
    }
    let mut options = Vec::new();
    if let Some(model) = launch.model.as_ref().filter(|m| !m.is_empty()) {
        let flag = if kind == AgentKind::Codex {
            "-m"
        } else {
            "--model"
        };
        options.extend([flag.into(), model.clone()]);
    }
    if let Some(effort) = launch.effort.as_ref().filter(|e| !e.is_empty()) {
        match kind {
            AgentKind::Codex => {
                // TOML basic strings also require DEL to be escaped.
                let quoted = serde_json::to_string(effort)
                    .map_err(|_| LaunchError::InvalidSnapshot)?
                    .replace('\u{7f}', "\\u007f");
                options.extend(["-c".into(), format!("model_reasoning_effort={quoted}")]);
            }
            _ => {
                let flag = if kind == AgentKind::Pi {
                    "--thinking"
                } else {
                    "--effort"
                };
                options.extend([flag.into(), effort.clone()]);
            }
        }
    }
    let extra =
        serde_json::from_str(&launch.extra_args_json).map_err(|_| LaunchError::InvalidSnapshot)?;
    Ok((options, extra))
}

/// Use the same effective arguments as the launcher, including one-time
/// overrides and saved sessions whose original preset may no longer exist.
pub(crate) fn launch_risks(
    kind: AgentKind,
    launch: &crate::store::LaunchOptions,
) -> Result<u32, LaunchError> {
    use crate::ffi::{
        ANYONE_LAUNCH_ACCEPT_EDITS as EDITS, ANYONE_LAUNCH_ALLOW_TOOLS as TOOLS,
        ANYONE_LAUNCH_AUTO_REVIEW as AUTO, ANYONE_LAUNCH_BYPASS as BYPASS,
        ANYONE_LAUNCH_NO_PROMPT as NO_PROMPT, ANYONE_LAUNCH_NO_SANDBOX as NO_SANDBOX,
        ANYONE_LAUNCH_TRUST_HOOKS as HOOKS, ANYONE_LAUNCH_TRUST_PROJECT as PROJECT,
    };
    if kind == AgentKind::Shell {
        return Ok(0);
    }
    // Generated model and effort options never set permissions. Their values
    // (including a model named like a flag) are not independently parsed.
    let args: Vec<String> =
        serde_json::from_str(&launch.extra_args_json).map_err(|_| LaunchError::InvalidSnapshot)?;
    let claude_mode = |mode: &str| match mode {
        "bypassPermissions" => BYPASS,
        "auto" => AUTO,
        "dontAsk" => NO_PROMPT,
        "acceptEdits" => EDITS,
        _ => 0,
    };
    let mut risks = 0;
    let mut args = args.iter().map(String::as_str).take_while(|s| *s != "--");
    while let Some(arg) = args.next() {
        let (flag, inline) = arg
            .split_once('=')
            .map_or((arg, None), |(flag, value)| (flag, Some(value)));
        let mut value = || inline.or_else(|| args.next()).unwrap_or("");
        match kind {
            AgentKind::Agy if flag.starts_with('-') => match flag.trim_start_matches('-') {
                "dangerously-skip-permissions" => {
                    if matches!(inline, Some("false" | "False" | "FALSE" | "f" | "F" | "0")) {
                        risks &= !BYPASS;
                    } else {
                        risks |= BYPASS;
                    }
                }
                "mode" => match value() {
                    "auto" => risks |= AUTO,
                    "accept-edits" => risks |= EDITS,
                    _ => (),
                },
                _ => (),
            },
            AgentKind::Claude => match flag {
                "-p" | "--print" => risks |= PROJECT,
                "--dangerously-skip-permissions" => risks |= BYPASS,
                "--permission-mode" => risks |= claude_mode(value()),
                "--allowed-tools" | "--allowedTools" => risks |= TOOLS,
                "--settings" => {
                    if let Ok(settings) = serde_json::from_str::<serde_json::Value>(value()) {
                        let permissions = &settings["permissions"];
                        if let Some(mode) = permissions["defaultMode"].as_str() {
                            risks |= claude_mode(mode);
                        }
                        if permissions["allow"]
                            .as_array()
                            .is_some_and(|a| !a.is_empty())
                        {
                            risks |= TOOLS;
                        }
                    }
                }
                _ => (),
            },
            AgentKind::Codex => match flag {
                "--dangerously-bypass-approvals-and-sandbox" | "--yolo" => {
                    risks |= BYPASS | NO_SANDBOX
                }
                "--dangerously-bypass-hook-trust" => risks |= HOOKS,
                "--approve-for-me" => risks |= AUTO,
                "--ask-for-approval" | "-a" if value() == "never" => risks |= NO_PROMPT,
                "--sandbox" | "-s" if value() == "danger-full-access" => risks |= NO_SANDBOX,
                "-anever" => risks |= NO_PROMPT,
                "-sdanger-full-access" => risks |= NO_SANDBOX,
                _ if flag == "--config" || arg.starts_with("-c") => {
                    let setting = if flag == "--config" || flag == "-c" {
                        value()
                    } else {
                        &arg[2..]
                    };
                    if let Some((key, val)) = setting.split_once('=')
                        && matches!(key.trim(), "approval_policy" | "sandbox_mode")
                    {
                        // Codex parses -c values as TOML, with a literal
                        // fallback. Comments and escapes can change the value.
                        let key = key.trim();
                        let config = setting.parse::<toml::Table>().ok();
                        let effective = config
                            .as_ref()
                            .and_then(|table| table.get(key))
                            .and_then(toml::Value::as_str)
                            .unwrap_or(val.trim());
                        match (key, effective) {
                            ("approval_policy", "never") => risks |= NO_PROMPT,
                            ("sandbox_mode", "danger-full-access") => risks |= NO_SANDBOX,
                            _ => (),
                        }
                    }
                }
                _ => (),
            },
            AgentKind::Pi => match flag {
                "--approve" | "-a" => risks |= PROJECT,
                "--no-approve" | "-na" => risks &= !PROJECT,
                _ => (),
            },
            AgentKind::Shell | AgentKind::Agy => (),
        }
    }
    Ok(risks)
}

pub(crate) fn reserved_environment_key(key: &str) -> bool {
    key.starts_with("ANYONE_") || matches!(key, "TERM" | "COLORTERM" | "TERM_PROGRAM")
}

fn merge_environment(
    session: &Session,
    mut env: Vec<(OsString, OsString)>,
) -> Result<Environment, LaunchError> {
    let extra_env: BTreeMap<String, String> = serde_json::from_str(&session.launch.extra_env_json)
        .map_err(|_| LaunchError::InvalidSnapshot)?;
    let (ignored_env, applied): (Vec<_>, Vec<_>) = extra_env
        .into_iter()
        .partition(|(key, _)| reserved_environment_key(key));
    env.retain(|(key, _)| {
        key != env::TAP_ACTIVE && !applied.iter().any(|(name, _)| key == name.as_str())
    });
    env.extend(
        applied
            .into_iter()
            .map(|(key, value)| (key.into(), value.into())),
    );
    Ok((env, ignored_env.into_iter().map(|(key, _)| key).collect()))
}

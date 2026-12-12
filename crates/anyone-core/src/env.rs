use serde::{Deserialize, Serialize};
use std::env;
use std::ffi::{CString, OsString, c_char, c_int};
use std::fs::{self, DirBuilder, OpenOptions, Permissions};
use std::io::{self, Read};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

const MARKER: &[u8] = b"\0anyOne-env-v1\0";
const SHELL_COMMAND: &str = "printf '\\000anyOne-env-v1\\000'; command env -0";
const CACHE_NAME: &str = "env-cache.json";
const MAX_OUTPUT: usize = 8 * 1024 * 1024;
const POLL_INTERVAL: Duration = Duration::from_millis(5);

// Darwin SDK: sys/fcntl.h, sys/signal.h, sys/stat.h and unistd.h.
const F_SETFL: c_int = 4;
const O_NONBLOCK: c_int = 4;
const O_NOFOLLOW: c_int = 0x100;
const SIGKILL: c_int = 9;
const X_OK: c_int = 1;
unsafe extern "C" {
    fn fcntl(fd: c_int, cmd: c_int, ...) -> c_int;
    fn kill(pid: c_int, signal: c_int) -> c_int;
    fn access(path: *const c_char, mode: c_int) -> c_int;
    fn geteuid() -> u32;
    fn lchmod(path: *const c_char, mode: u16) -> c_int;
}

// Preserve Unix environment bytes (not all values are necessarily UTF-8).
type Variables = Vec<(OsString, OsString)>;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(super) enum Mode {
    #[serde(rename = "-lc")]
    Login,
    #[serde(rename = "-ilc")]
    Interactive,
}

impl Mode {
    pub(super) fn arg(self) -> &'static str {
        match self {
            Self::Login => "-lc",
            Self::Interactive => "-ilc",
        }
    }

    fn timeout(self) -> Duration {
        Duration::from_secs(match self {
            Self::Login => 5,
            Self::Interactive => 8,
        })
    }

    fn alternate(self) -> Self {
        match self {
            Self::Login => Self::Interactive,
            Self::Interactive => Self::Login,
        }
    }
}

#[derive(Deserialize, Serialize)]
struct Cache {
    mode: Mode,
    variables: Variables,
}

pub(super) const AGENT_COUNT: usize = 4;
const AGENTS: [&str; AGENT_COUNT] = ["claude", "codex", "agy", "pi"];

pub struct Agent {
    pub kind: &'static str,
    pub path: Option<PathBuf>,
    pub node_ok: bool,
}

pub struct Detection {
    pub(super) mode: Mode,
    pub agents: [Agent; AGENT_COUNT],
}

// Error variants intentionally do not carry paths, shell output or parser errors.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Error {
    MissingHome,
    HomeConflict,
    MissingShell,
    NoMarker,
    MalformedOutput,
    ShellIo,
    ShellFailed,
    Timeout,
    Cancelled,
    CacheWrite,
}

fn is_foreign(name: &[u8]) -> bool {
    const PREFIXES: &[&[u8]] = &[
        b"OTTY_",
        b"WEZTERM_",
        b"KITTY_",
        b"GHOSTTY_",
        b"ITERM_",
        b"WARP_",
        b"ALACRITTY_",
        b"VSCODE_",
        b"TERM_PROGRAM",
        b"LC_TERMINAL",
        b"CLAUDE_CODE_",
    ];
    matches!(
        name,
        b"TERM_SESSION_ID" | b"CLAUDECODE" | b"PWD" | b"OLDPWD" | b"SHLVL" | b"_"
    ) || PREFIXES.iter().any(|prefix| name.starts_with(prefix))
}

fn clean(variables: Variables) -> Variables {
    variables
        .into_iter()
        .filter(|(key, _)| !is_foreign(key.as_bytes()))
        .collect()
}

fn parse(bytes: &[u8]) -> Result<Variables, Error> {
    let start = bytes
        .windows(MARKER.len())
        .position(|part| part == MARKER)
        .ok_or(Error::NoMarker)?;
    let payload = &bytes[start + MARKER.len()..];
    if payload.is_empty() {
        return Ok(Vec::new());
    }
    let payload = payload.strip_suffix(&[0]).ok_or(Error::MalformedOutput)?;
    payload
        .split(|byte| *byte == 0)
        .map(|item| {
            let eq = item
                .iter()
                .position(|b| *b == b'=')
                .filter(|index| *index > 0)
                .ok_or(Error::MalformedOutput)?;
            Ok((
                OsString::from_vec(item[..eq].to_vec()),
                OsString::from_vec(item[eq + 1..].to_vec()),
            ))
        })
        .collect()
}

fn run_shell(
    shell: &Path,
    mode: Mode,
    inherited: &Variables,
    timeout: Duration,
    cancelled: &dyn Fn() -> bool,
) -> Result<Variables, Error> {
    if cancelled() {
        return Err(Error::Cancelled);
    }
    if timeout.is_zero() {
        return Err(Error::Timeout);
    }
    let deadline = Instant::now() + timeout;
    let (mut reader, writer) = io::pipe().map_err(|_| Error::ShellIo)?;
    // SAFETY: the new pipe reader is live, and F_SETFL takes one int argument.
    if unsafe { fcntl(reader.as_raw_fd(), F_SETFL, O_NONBLOCK) } < 0 {
        return Err(Error::ShellIo);
    }
    // Drop the Command (and its parent copy of the pipe writer) after spawning.
    let mut child = Command::new(shell)
        .args([mode.arg(), SHELL_COMMAND])
        .env_clear()
        .envs(inherited.iter().map(|(k, v)| (k, v)))
        .stdin(Stdio::null())
        .stdout(writer)
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .map_err(|_| Error::ShellIo)?;
    let mut output = Vec::new();
    let mut buffer = [0; 16 * 1024];
    let mut eof = false;
    let error = loop {
        if cancelled() {
            break Error::Cancelled;
        }
        if Instant::now() >= deadline {
            break Error::Timeout;
        }
        if !eof {
            match reader.read(&mut buffer) {
                Ok(0) => eof = true,
                Ok(n) if output.len() + n <= MAX_OUTPUT => {
                    output.extend_from_slice(&buffer[..n]);
                    continue;
                }
                Ok(_) => break Error::MalformedOutput,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => (),
                Err(_) => break Error::ShellIo,
            }
        }
        // Don't reap the group leader while descendants still hold stdout open.
        // Keeping its pid reserved lets us signal the group safely on timeout.
        if eof {
            match child.try_wait() {
                Ok(Some(status)) if status.success() => return parse(&output).map(clean),
                Ok(Some(_)) => return Err(Error::ShellFailed),
                Ok(None) => (),
                Err(_) => break Error::ShellIo,
            }
        }
        std::thread::sleep(POLL_INTERVAL.min(deadline.saturating_duration_since(Instant::now())));
    };
    // SAFETY: process_group(0) created a group with this unreaped child's pid.
    unsafe { kill(-(child.id() as c_int), SIGKILL) };
    let _ = child.wait();
    Err(error)
}

fn find_executable(paths: &[PathBuf], name: &str) -> Option<PathBuf> {
    paths.iter().find_map(|dir| {
        let path = dir.join(name);
        if !path.is_file() {
            return None;
        }
        let c_path = CString::new(path.as_os_str().as_bytes()).ok()?;
        // SAFETY: access only borrows the C string; no executable is launched.
        (unsafe { access(c_path.as_ptr(), X_OK) } == 0).then_some(path)
    })
}

impl Cache {
    fn detect(&self) -> Detection {
        let paths: Vec<_> = self
            .variables
            .iter()
            .rev()
            .find(|(key, _)| key == "PATH")
            .map(|(_, value)| {
                env::split_paths(value)
                    .filter_map(|dir| {
                        std::path::absolute(if dir.as_os_str().is_empty() {
                            Path::new(".")
                        } else {
                            &dir
                        })
                        .ok()
                    })
                    .collect()
            })
            .unwrap_or_default();
        Detection {
            mode: self.mode,
            agents: AGENTS.map(|kind| Agent {
                kind,
                path: find_executable(&paths, kind),
                node_ok: kind == "codex" && find_executable(&paths, "node").is_some(),
            }),
        }
    }
}

impl Detection {
    fn score(&self) -> usize {
        let found = self
            .agents
            .iter()
            .filter(|agent| agent.path.is_some())
            .count();
        let node_ok = self.agents.iter().any(|a| a.kind == "codex" && a.node_ok);
        found + usize::from(node_ok)
    }

    fn complete(&self) -> bool {
        self.score() == AGENT_COUNT + 1
    }
}

pub(super) fn custom_home() -> Option<PathBuf> {
    env::var_os("ANYONE_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

pub(super) fn home() -> Result<PathBuf, Error> {
    resolve_home(&env::home_dir().ok_or(Error::MissingHome)?, custom_home())
}

fn resolve_home(user: &Path, custom: Option<PathBuf>) -> Result<PathBuf, Error> {
    let default = user.join(".anyone");
    let Some(path) = custom else {
        return Ok(default);
    };
    // On macOS a firmlink can give the same directory two different realpaths.
    // Compare directory identities. For a new home, compare its parent before
    // creating anything. absolute() also gives ".anyone" a nonempty parent.
    let path = std::path::absolute(path).map_err(|_| Error::MissingHome)?;
    let conflict = if let Some(id) = directory_id(&path)? {
        directory_id(&default)? == Some(id)
    } else {
        if path
            .components()
            .any(|part| part == std::path::Component::ParentDir)
        {
            return Err(Error::MissingHome);
        }
        path.file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case(".anyone"))
            && directory_id(path.parent().ok_or(Error::MissingHome)?)? == directory_id(user)?
    };
    if conflict {
        return Err(Error::HomeConflict);
    }
    Ok(path)
}

fn directory_id(path: &Path) -> Result<Option<(u64, u64)>, Error> {
    match fs::metadata(path) {
        Ok(meta) if meta.is_dir() => Ok(Some((meta.dev(), meta.ino()))),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        _ => Err(Error::MissingHome),
    }
}

fn is_private_dir(home: &Path) -> bool {
    fs::symlink_metadata(home).is_ok_and(|m| m.is_dir() && m.permissions().mode() & 0o777 == 0o700)
}

fn read_cache(home: &Path) -> Option<Cache> {
    if !is_private_dir(home) {
        return None;
    }
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(O_NOFOLLOW | O_NONBLOCK)
        .open(home.join(CACHE_NAME))
        .ok()?;
    let metadata = file.metadata().ok()?;
    if !metadata.is_file() || metadata.permissions().mode() & 0o777 != 0o600 {
        return None;
    }
    // Serde's detailed errors can contain raw environment values; never expose them.
    serde_json::from_reader(io::BufReader::new(file)).ok()
}

fn write_cache(home: &Path, cache: &Cache) -> Result<(), Error> {
    (|| -> io::Result<()> {
        // Remove trailing separators and `/.` so lstat checks the final entry itself.
        let home: PathBuf = home.components().collect();
        DirBuilder::new()
            .mode(0o700)
            .recursive(true)
            .create(&home)?;
        let metadata = fs::symlink_metadata(&home)?;
        // SAFETY: geteuid has no arguments and no memory preconditions.
        let uid = unsafe { geteuid() };
        if !metadata.is_dir() || metadata.uid() != uid {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        if metadata.mode() & 0o7777 != 0o700 {
            let path = CString::new(home.as_os_str().as_bytes())?;
            // SAFETY: path is a live C string; lchmod never follows a final symlink.
            if unsafe { lchmod(path.as_ptr(), 0o700) } != 0 {
                return Err(io::Error::last_os_error());
            }
            let repaired = fs::symlink_metadata(&home)?;
            if !repaired.is_dir() || repaired.uid() != uid || repaired.mode() & 0o7777 != 0o700 {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
        }
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let (temp, file) = loop {
            let counter = NEXT.fetch_add(1, Ordering::Relaxed);
            let temp = home.join(format!(".{CACHE_NAME}.{}.{counter}", std::process::id()));
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&temp)
            {
                Ok(file) => break (temp, file),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        };
        let result = (|| -> io::Result<()> {
            file.set_permissions(Permissions::from_mode(0o600))?;
            serde_json::to_writer(&file, cache)?;
            file.sync_all()?;
            fs::rename(&temp, home.join(CACHE_NAME))
        })();
        if result.is_err() {
            let _ = fs::remove_file(temp);
        }
        result
    })()
    .map_err(|_| Error::CacheWrite)
}

/// Read the cached login environment, or use the inherited environment if unavailable.
/// Call on a background thread; `home` is ANYONE_HOME, not the user's home.
pub fn launch_environment(home: &Path, session_uuid: &str) -> Variables {
    for_session(
        read_cache(home).map_or_else(|| env::vars_os().collect(), |cache| cache.variables),
        session_uuid,
    )
}

pub(crate) const TAP_ACTIVE: &str = "ANYONE_TAP_ACTIVE";

fn for_session(variables: Variables, session_uuid: &str) -> Variables {
    let mut vars = clean(variables);
    let overrides = [
        ("TERM", "xterm-256color"),
        ("COLORTERM", "truecolor"),
        ("TERM_PROGRAM", "anyOne"),
        ("TERM_PROGRAM_VERSION", env!("CARGO_PKG_VERSION")),
        ("ANYONE_SESSION_ID", session_uuid),
    ];
    vars.retain(|(key, _)| key != TAP_ACTIVE && !overrides.iter().any(|(name, _)| key == *name));
    vars.extend(overrides.map(|(key, value)| (key.into(), value.into())));
    if !vars.iter().any(|(key, _)| {
        ["LC_ALL", "LC_CTYPE", "LANG"]
            .iter()
            .any(|name| key == *name)
    }) {
        vars.push(("LANG".into(), "en_US.UTF-8".into()));
    }
    vars
}

/// Detect executables from the cached environment on a background thread.
pub fn cached_detection() -> Option<Detection> {
    read_cache(&home().ok()?).map(|cache| cache.detect())
}

pub(crate) struct Hydrated {
    pub detection: Detection,
    variables: Variables,
}

impl Hydrated {
    pub fn for_session(&self, uuid: &str) -> Variables {
        for_session(self.variables.clone(), uuid)
    }
}

pub(crate) fn cached_at(home: &Path) -> Option<Hydrated> {
    let cache = read_cache(home)?;
    Some(Hydrated {
        detection: cache.detect(),
        variables: cache.variables,
    })
}

pub(super) fn refresh(budget: Option<Duration>) -> Result<Detection, Error> {
    refresh_at(&home()?, budget, &|| false).map(|hydrated| hydrated.detection)
}

pub(crate) fn refresh_at(
    home: &Path,
    budget: Option<Duration>,
    cancelled: &dyn Fn() -> bool,
) -> Result<Hydrated, Error> {
    let shell = env::var_os("SHELL")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .ok_or(Error::MissingShell)?;
    refresh_from(home, &shell, env::vars_os().collect(), budget, cancelled)
}

pub(crate) fn refresh_from(
    home: &Path,
    shell: &Path,
    inherited: Variables,
    budget: Option<Duration>,
    cancelled: &dyn Fn() -> bool,
) -> Result<Hydrated, Error> {
    let start = Instant::now();
    let inherited = clean(inherited);
    let preferred = read_cache(home).map_or(Mode::Login, |cache| cache.mode);
    let attempt = |mode: Mode| {
        let timeout = budget.map_or(mode.timeout(), |total| {
            total.saturating_sub(start.elapsed()).min(mode.timeout())
        });
        let variables = run_shell(shell, mode, &inherited, timeout, cancelled)?;
        let cache = Cache { mode, variables };
        let detection = cache.detect();
        Ok((cache, detection))
    };
    let first = attempt(preferred);
    let (cache, detection) = match first {
        Ok(result) if result.1.complete() => result,
        first => match (first, attempt(preferred.alternate())) {
            (Ok(first), Ok(second)) => {
                let rank =
                    |detection: &Detection| (detection.score(), detection.mode == Mode::Login);
                if rank(&second.1) > rank(&first.1) {
                    second
                } else {
                    first
                }
            }
            (Ok(result), Err(_)) | (Err(_), Ok(result)) => result,
            (Err(first), Err(_)) => return Err(first),
        },
    };
    if cancelled() {
        return Err(Error::Cancelled);
    }
    write_cache(home, &cache)?;
    Ok(Hydrated {
        detection,
        variables: cache.variables,
    })
}

#[cfg(test)]
mod tests;

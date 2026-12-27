//! Read-only Git probes for the background workers; no runtime scheduling.

mod changes;
pub(crate) use changes::collect_worktree;
pub use changes::{Change, ChangeKind, GitSummary, collect_changes, preview};

use std::env;
use std::ffi::{CString, OsStr, OsString};
use std::io::{self, Read};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

const TIMEOUT: Duration = Duration::from_secs(2);
const POLL_INTERVAL: Duration = Duration::from_millis(5);
const MAX_OUTPUT: usize = 64 * 1024;
const APPLE_GIT_SHIM: &str = "/usr/bin/git";

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProjectIdentity {
    pub key: PathBuf,
    pub name: String,
    pub root_path: PathBuf,
    pub git_common_dir: Option<PathBuf>,
    /// The checkout containing the selected directory, not the project root.
    pub worktree: Option<PathBuf>,
    pub branch: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct DirectoryStamp {
    canonical: PathBuf,
    dev: u64,
    inode: u64,
    marker: Option<CheckoutMarker>,
    has_head: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct CheckoutMarker {
    top: PathBuf,
    top_identity: (u64, u64),
    dev: u64,
    inode: u64,
    admin: PathBuf,
    common: PathBuf,
    common_identity: (u64, u64),
    head: (u64, u64, std::time::SystemTime),
}

// Git can redirect twice: .git -> per-worktree gitdir -> commondir.
// Resolve both links at selection and again when consuming the selection.
fn git_pointer(path: &Path, prefix: &[u8]) -> io::Result<PathBuf> {
    use std::os::unix::fs::OpenOptionsExt;
    let invalid = || io::Error::from(io::ErrorKind::InvalidData);
    if !path.symlink_metadata()?.is_file() {
        return Err(invalid());
    }
    let input = std::fs::File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW_ANY | libc::O_NONBLOCK)
        .open(path)?;
    if !input.metadata()?.is_file() {
        return Err(invalid());
    }
    let mut bytes = Vec::new();
    input.take(4097).read_to_end(&mut bytes)?;
    if bytes.len() > 4096 {
        return Err(invalid());
    }
    let bytes = bytes.strip_prefix(prefix).ok_or_else(invalid)?;
    let bytes = bytes.strip_suffix(b"\n").unwrap_or(bytes);
    let bytes = bytes.strip_suffix(b"\r").unwrap_or(bytes);
    if bytes.is_empty() {
        return Err(invalid());
    }
    path.parent()
        .ok_or_else(invalid)?
        .join(OsStr::from_bytes(bytes))
        .canonicalize()
}

impl DirectoryStamp {
    pub(crate) fn read(path: &Path) -> io::Result<Self> {
        let canonical = path.canonicalize()?;
        let metadata = canonical.metadata()?;
        if !metadata.is_dir() {
            return Err(io::ErrorKind::NotADirectory.into());
        }
        let mut marker = None;
        for top in canonical.ancestors() {
            let dot_git = top.join(".git");
            let entry = match dot_git.symlink_metadata() {
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                result => result?,
            };
            let admin = if entry.is_dir() {
                dot_git
            } else {
                git_pointer(&dot_git, b"gitdir: ")?
            };
            let link = admin.join("commondir");
            let common = match link.symlink_metadata() {
                Err(e) if e.kind() == io::ErrorKind::NotFound => admin.clone(),
                Err(e) => return Err(e),
                Ok(_) => git_pointer(&link, b"")?,
            };
            let root = top.symlink_metadata()?;
            let shared = common.symlink_metadata()?;
            if !root.is_dir() || !shared.is_dir() {
                return Err(io::ErrorKind::NotADirectory.into());
            }
            // The common directory has its own HEAD for the main checkout.
            // A linked checkout is bound only to its own administrative HEAD.
            let head = admin.join("HEAD").symlink_metadata()?;
            marker = Some(CheckoutMarker {
                top: top.to_owned(),
                top_identity: (root.dev(), root.ino()),
                dev: entry.dev(),
                inode: entry.ino(),
                admin,
                common,
                common_identity: (shared.dev(), shared.ino()),
                head: (head.dev(), head.ino(), head.modified()?),
            });
            break;
        }
        Ok(Self {
            has_head: marker.is_none() && canonical.join("HEAD").try_exists()?,
            canonical,
            dev: metadata.dev(),
            inode: metadata.ino(),
            marker,
        })
    }

    pub(crate) fn matches(&self, path: &Path) -> bool {
        Self::read(path).is_ok_and(|current| current == *self)
    }

    pub(crate) fn path(&self) -> &Path {
        &self.canonical
    }

    pub(crate) fn plain_root(&self) -> bool {
        self.marker.is_none() && !self.has_head
    }
}

/// Preserve the user's path for exec; use canonical paths only to prove
/// membership and detect a replacement before dispatch.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct LaunchDirectory {
    pub cwd: PathBuf,
    pub project: ProjectIdentity,
    selected: DirectoryStamp,
}

impl LaunchDirectory {
    pub(crate) fn plain(cwd: PathBuf, selected: DirectoryStamp) -> io::Result<Self> {
        let project = plain_project(selected.canonical.clone());
        Self::checked(cwd, selected, project)
    }

    pub(crate) fn checked(
        cwd: PathBuf,
        selected: DirectoryStamp,
        project: ProjectIdentity,
    ) -> io::Result<Self> {
        // Failed probes cannot turn a nested or unreadable repository into
        // a plain folder. Bare repositories have only their common root.
        let top = selected.marker.as_ref().map(|marker| &marker.top);
        if top != project.worktree.as_ref()
            || selected
                .marker
                .as_ref()
                .is_some_and(|marker| project.git_common_dir.as_ref() != Some(&marker.common))
            || (top.is_none()
                && project
                    .git_common_dir
                    .as_ref()
                    .is_some_and(|repo| *repo != selected.canonical))
            || !selected.matches(&cwd)
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(Self {
            cwd,
            project,
            selected,
        })
    }

    pub(crate) fn belongs_to(&self, root: &Path, common: Option<&Path>) -> bool {
        match common {
            Some(common) => self.project.git_common_dir.as_deref() == Some(common),
            // The stored root was canonical at registration. Resolving it
            // again would follow a replacement symlink into a different tree.
            None => {
                self.project.git_common_dir.is_none() && self.selected.canonical.starts_with(root)
            }
        }
    }

    pub(crate) fn current(&self) -> bool {
        self.selected.matches(&self.cwd)
    }
}

/// Blocking, read-only probe. Call it on a background worker, never on the main
/// or PTY I/O thread. Pass the hydrated environment (including PATH) from `env`.
/// If Git cannot be run, fails or times out, use the canonical directory itself.
/// An invalid input directory is an I/O error rather than a new project identity.
pub fn discover_project(
    directory: &Path,
    hydrated_env: &[(OsString, OsString)],
) -> io::Result<ProjectIdentity> {
    discover(directory, hydrated_env, false)
}

pub(crate) fn discover(
    directory: &Path,
    hydrated_env: &[(OsString, OsString)],
    reject_timeout: bool,
) -> io::Result<ProjectIdentity> {
    let directory = directory.canonicalize()?;
    if !directory.is_dir() {
        return Err(io::ErrorKind::NotADirectory.into());
    }
    let probe = Probe {
        env: hydrated_env,
        deadline: Instant::now() + TIMEOUT,
        max_output: MAX_OUTPUT,
    };
    if let Some(identity) = probe
        .git_path()
        .and_then(|git| probe.identity(&git, &directory))
    {
        return Ok(identity);
    }
    if reject_timeout && Instant::now() >= probe.deadline {
        return Err(io::ErrorKind::TimedOut.into());
    }
    Ok(plain_project(directory))
}

fn plain_project(directory: PathBuf) -> ProjectIdentity {
    ProjectIdentity {
        key: directory.clone(),
        name: project_name(&directory),
        root_path: directory,
        git_common_dir: None,
        worktree: None,
        branch: None,
    }
}

struct Probe<'a> {
    env: &'a [(OsString, OsString)],
    deadline: Instant,
    max_output: usize,
}

impl Probe<'_> {
    fn git_path(&self) -> Option<PathBuf> {
        let (_, path) = self.env.iter().rev().find(|(key, _)| key == "PATH")?;
        env::split_paths(path).find_map(|dir| {
            let mut git = executable(&dir.join("git"))?;
            if is_apple_git_shim(&git) {
                // Never execute Apple's PATH shim: it can display the CLT installer.
                // `xcode-select -p` only reports the selected installed tool location.
                let selected = self.capture(
                    Command::new("/usr/bin/xcode-select")
                        .arg("-p")
                        .stdin(Stdio::null())
                        .env_clear()
                        .envs(self.env.iter().map(|(key, value)| (key, value))),
                )?;
                let [selected] = lines(&selected)?;
                let selected = Path::new(OsStr::from_bytes(selected));
                if !selected.is_absolute() {
                    return None;
                }
                git = executable(&selected.join("usr/bin/git"))?;
                if is_apple_git_shim(&git) {
                    return None;
                }
            }
            Some(git)
        })
    }

    fn identity(&self, git: &Path, dir: &Path) -> Option<ProjectIdentity> {
        let probe = self.git(
            git,
            dir,
            &[
                "rev-parse",
                "--path-format=absolute",
                "--git-common-dir",
                "--show-toplevel",
                "--abbrev-ref",
                "HEAD",
            ],
        );
        let (common, top, branch) = if let Some(output) = probe {
            let [common, top, branch] = lines(&output)?;
            let branch = if branch == b"HEAD" {
                self.short_head(git, dir)?
            } else {
                branch_name(branch)
            };
            (canonical_path(common)?, Some(canonical_path(top)?), branch)
        } else {
            // The combined probe fails on bare repositories (no toplevel) and
            // unborn HEADs (no commit). Recover the identity without assuming a commit.
            let output = self.git(
                git,
                dir,
                &[
                    "rev-parse",
                    "--path-format=absolute",
                    "--git-common-dir",
                    "--is-bare-repository",
                ],
            )?;
            let [common, bare] = lines(&output)?;
            let top = match bare {
                b"true" => None,
                b"false" => {
                    let output = self.git(
                        git,
                        dir,
                        &["rev-parse", "--path-format=absolute", "--show-toplevel"],
                    )?;
                    let [top] = lines(&output)?;
                    Some(canonical_path(top)?)
                }
                _ => return None,
            };
            let branch = self
                .git(git, dir, &["symbolic-ref", "--short", "HEAD"])
                .and_then(|output| lines(&output).map(|[branch]| branch_name(branch)))
                .or_else(|| self.short_head(git, dir))?;
            (canonical_path(common)?, top, branch)
        };
        let root_path = match top.clone() {
            Some(top) if common.ends_with(".git") => common.parent().map_or(top, Path::to_path_buf),
            Some(top) => top,
            // A bare repository has no worktree; its canonical common dir is its root.
            None => common.clone(),
        };
        Some(ProjectIdentity {
            key: common.clone(),
            name: project_name(&root_path),
            root_path,
            git_common_dir: Some(common),
            worktree: top,
            branch: Some(branch),
        })
    }

    fn short_head(&self, git: &Path, dir: &Path) -> Option<String> {
        let output = self.git(git, dir, &["rev-parse", "--short", "HEAD"])?;
        let [branch] = lines(&output)?;
        Some(branch_name(branch))
    }

    fn git(&self, git: &Path, dir: &Path, args: &[&str]) -> Option<Vec<u8>> {
        let (status, output) = self.git_output(git, dir, args)?;
        status.success().then_some(output)
    }

    fn git_output(&self, git: &Path, dir: &Path, args: &[&str]) -> Option<(ExitStatus, Vec<u8>)> {
        self.capture_output(self.git_command(git, dir).args(args))
    }

    fn git_command(&self, git: &Path, dir: &Path) -> Command {
        let mut command = Command::new(git);
        command
            .stdin(Stdio::null())
            .arg("--no-optional-locks")
            .args([
                "-c",
                "core.fsmonitor=false",
                "-c",
                "diff.autoRefreshIndex=false",
            ])
            .arg("-C")
            .arg(dir)
            .env_clear()
            // Git tracing (including Trace2) can write to inherited file paths.
            .envs(
                self.env
                    .iter()
                    .filter(|(key, _)| !key.as_bytes().starts_with(b"GIT_TRACE"))
                    .map(|(key, value)| (key, value)),
            )
            // Identify `dir`, not a repository selected by an ambient override.
            .env_remove("GIT_DIR")
            .env_remove("GIT_COMMON_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .env_remove("GIT_OBJECT_DIRECTORY")
            .env_remove("GIT_ALTERNATE_OBJECT_DIRECTORIES")
            .env_remove("GIT_NAMESPACE")
            .env_remove("GIT_LITERAL_PATHSPECS")
            .env_remove("GIT_GLOB_PATHSPECS")
            .env_remove("GIT_NOGLOB_PATHSPECS")
            .env_remove("GIT_ICASE_PATHSPECS")
            .env("GIT_NO_LAZY_FETCH", "1")
            .env("GIT_NO_REPLACE_OBJECTS", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env("GIT_ALLOW_PROTOCOL", "");
        command
    }

    fn capture(&self, command: &mut Command) -> Option<Vec<u8>> {
        let (status, output) = self.capture_output(command)?;
        status.success().then_some(output)
    }

    fn capture_output(&self, command: &mut Command) -> Option<(ExitStatus, Vec<u8>)> {
        let mut output = Vec::new();
        let status = self.read_output(command, |chunk| {
            if output.len() + chunk.len() > self.max_output {
                return false;
            }
            output.extend_from_slice(chunk);
            true
        })?;
        Some((status, output))
    }

    // A bounded consumer can stop the process at a byte or line boundary.
    // Identity, status and list commands require a successful full read.
    fn read_output(
        &self,
        command: &mut Command,
        mut accept: impl FnMut(&[u8]) -> bool,
    ) -> Option<ExitStatus> {
        if Instant::now() >= self.deadline {
            return None;
        }
        let (mut reader, writer) = io::pipe().ok()?;
        // SAFETY: the pipe reader is live and F_SETFL accepts an integer flag.
        if unsafe { libc::fcntl(reader.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK) } < 0 {
            return None;
        }
        let child = command
            .stdout(writer)
            .stderr(Stdio::null())
            .process_group(0)
            .spawn();
        // Command retains its stdio handles after spawn. Close its copy of the writer.
        command.stdout(Stdio::null());
        let mut child = child.ok()?;
        let mut buffer = [0; 4096];
        let mut eof = false;
        while Instant::now() < self.deadline {
            if !eof {
                match reader.read(&mut buffer) {
                    Ok(0) => eof = true,
                    Ok(n) if accept(&buffer[..n]) => continue,
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => (),
                    _ => break,
                }
            }
            // Reserve the leader's PID until descendants have closed stdout so a
            // timeout can still kill the process group without signaling a reused PID.
            if eof {
                match child.try_wait() {
                    Ok(Some(status)) => return Some(status),
                    Ok(None) => (),
                    Err(_) => break,
                }
            }
            std::thread::sleep(
                POLL_INTERVAL.min(self.deadline.saturating_duration_since(Instant::now())),
            );
        }
        // SAFETY: process_group(0) created this group with the unreaped child's PID.
        unsafe { libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL) };
        let _ = child.wait();
        None
    }
}

fn is_apple_git_shim(path: &Path) -> bool {
    path.canonicalize()
        .is_ok_and(|path| path == Path::new(APPLE_GIT_SHIM))
}

fn executable(path: &Path) -> Option<PathBuf> {
    // Keep the PATH entry's invocation name for symlinked shims and multi-call tools.
    let path = std::path::absolute(path).ok()?;
    if !path.is_file() {
        return None;
    }
    let c_path = CString::new(path.as_os_str().as_bytes()).ok()?;
    // SAFETY: access only borrows this live NUL-terminated path.
    (unsafe { libc::access(c_path.as_ptr(), libc::X_OK) } == 0).then_some(path)
}

fn lines<const N: usize>(output: &[u8]) -> Option<[&[u8]; N]> {
    let mut lines = output.strip_suffix(b"\n")?.split(|byte| *byte == b'\n');
    let fields = std::array::from_fn(|_| lines.next().unwrap_or_default());
    (fields.iter().all(|part| !part.is_empty()) && lines.next().is_none()).then_some(fields)
}

fn canonical_path(bytes: &[u8]) -> Option<PathBuf> {
    let path = Path::new(OsStr::from_bytes(bytes));
    if !path.is_absolute() {
        return None;
    }
    path.canonicalize().ok()
}

fn project_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

fn branch_name(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

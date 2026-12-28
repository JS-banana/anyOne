use super::*;
use std::collections::BTreeMap;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Component;

pub mod preview;

const MAX_FILES: usize = 500;
// Status may need to describe far more files than the list can retain.
const MAX_CHANGE_OUTPUT: usize = 8 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum ChangeKind {
    Added,
    Copied,
    Deleted,
    Modified,
    Renamed,
    Conflicted,
    Untracked,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Change {
    pub path: PathBuf,
    pub kind: ChangeKind,
    pub lines: Option<(u64, u64)>,
    pub available: bool,
    stamp: Option<FileStamp>,
    base: Option<BaseBlob>,
}

// The OID and the rename source are from the same raw HEAD-to-worktree
// record as the list entry. Never resolve an editable display path here.
#[derive(Clone, Debug, Eq, PartialEq)]
struct BaseBlob {
    oid: Vec<u8>,
    previous: Option<PathBuf>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct FileStamp {
    dev: u64,
    inode: u64,
    size: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}

impl FileStamp {
    // The root is already canonical. Refuse links in any component, including
    // a directory swapped after Git produced the list. Never read a device.
    fn read(path: &Path) -> Option<Self> {
        let file = std::fs::File::options()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW_ANY | libc::O_NONBLOCK | libc::O_EVTONLY)
            .open(path)
            .ok()?;
        Self::from_metadata(&file.metadata().ok()?)
    }

    fn from_metadata(meta: &std::fs::Metadata) -> Option<Self> {
        meta.is_file().then(|| Self {
            dev: meta.dev(),
            inode: meta.ino(),
            size: meta.len(),
            modified: (meta.mtime(), meta.mtime_nsec()),
            changed: (meta.ctime(), meta.ctime_nsec()),
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GitSummary {
    pub branch: String,
    pub changed_files: usize,
    pub lines_added: u64,
    pub lines_removed: u64,
    pub files: Vec<Change>,
    directory: Box<LaunchDirectory>,
    head: Option<String>,
}

impl GitSummary {
    pub fn worktree(&self) -> &Path {
        self.directory
            .project
            .worktree
            .as_deref()
            .expect("checked worktree")
    }

    pub(crate) fn cwd(&self) -> &Path {
        &self.directory.cwd
    }

    pub(crate) fn has_head(&self) -> bool {
        self.head.is_some()
    }

    pub(crate) fn current(&self) -> bool {
        self.directory.current()
    }

    pub(crate) fn can_open(&self, relative: &Path) -> bool {
        self.files
            .iter()
            .find(|file| file.path.as_os_str() == relative.as_os_str())
            .is_some_and(|file| {
                file.available
                    && self.current()
                    && file.stamp.is_some()
                    && FileStamp::read(&self.worktree().join(&file.path)) == file.stamp
            })
    }
}

/// Collect one working-tree summary. None means this path is not a worktree root.
/// All commands, including binary comparisons, share the same deadline.
pub fn collect_changes(
    root: &Path,
    hydrated_env: &[(OsString, OsString)],
) -> io::Result<Option<GitSummary>> {
    collect_worktree(root, None, hydrated_env)
}

/// A workspace lookup accepts any subdirectory of a checkout whose common
/// directory matches the registered project. Standalone probes require a root.
pub(crate) fn collect_worktree(
    cwd: &Path,
    common: Option<&Path>,
    hydrated_env: &[(OsString, OsString)],
) -> io::Result<Option<GitSummary>> {
    let probe = Probe {
        env: hydrated_env,
        deadline: Instant::now() + TIMEOUT,
        max_output: MAX_CHANGE_OUTPUT,
    };
    probe
        .changes(cwd, common)
        .ok_or_else(|| io::Error::other("Git is unavailable or the working-tree probe failed"))
}

impl Probe<'_> {
    // A read-only status/diff can run clean or process filters even with
    // --no-ext-diff and --no-textconv. Only inspect names, never commands.
    fn filter_overrides(&self, git: &Path, root: &Path) -> Option<Vec<OsString>> {
        let (status, keys) = self.git_output(
            git,
            root,
            &[
                "config",
                "--null",
                "--name-only",
                "--get-regexp",
                r"^filter\..*\.(clean|process|required)$",
            ],
        )?;
        if !status.success() && !(status.code() == Some(1) && keys.is_empty()) {
            return None;
        }
        let mut overrides = Vec::new();
        for name in records(&keys)? {
            if name.contains(&b'=') || name.contains(&b'\n') {
                return None;
            }
            let mut arg = OsStr::from_bytes(name).to_owned();
            arg.push(if name.ends_with(b".required") {
                "=false"
            } else {
                "="
            });
            overrides.push("-c".into());
            overrides.push(arg);
        }
        Some(overrides)
    }

    fn changes(&self, cwd: &Path, common: Option<&Path>) -> Option<Option<GitSummary>> {
        let selected = DirectoryStamp::read(cwd).ok()?;
        let git = self.git_path()?;
        let Some(identity) = self.identity(&git, selected.path()) else {
            return (common.is_none() && Instant::now() < self.deadline).then_some(None);
        };
        let Some(root) = identity.worktree.clone() else {
            return Some(None);
        };
        if let Some(common) = common {
            if identity.git_common_dir.as_deref() != Some(common) {
                return None;
            }
        } else if root != selected.path() {
            return Some(None);
        }
        root.to_str()?;
        let directory = LaunchDirectory::checked(cwd.to_owned(), selected, identity).ok()?;
        let config = self.filter_overrides(&git, &root)?;
        let run =
            |args: &[&str]| self.capture(self.git_command(&git, &root).args(&config).args(args));
        let status_output = run(&[
            "status",
            "--porcelain=v2",
            "-z",
            "--branch",
            "--no-ahead-behind",
            "--no-renames",
            "--ignore-submodules=dirty",
            "--untracked-files=all",
        ])?;
        let mut status = parse_status(&status_output)?;
        let branch = if status.head == b"(detached)" {
            self.short_head(&git, &root)?
        } else {
            branch_name(status.head)
        };
        let empty;
        let base = if status.oid == b"(initial)" {
            empty = run(&["hash-object", "-t", "tree", "--stdin"])?;
            lines::<1>(&empty)?[0]
        } else {
            status.oid
        };
        if base.is_empty() || !base.iter().all(u8::is_ascii_hexdigit) {
            return None;
        }
        let mut command = self.git_command(&git, &root);
        command.args(&config).args([
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            "--ignore-submodules=dirty",
            "--raw",
            "--numstat",
            "--no-abbrev",
            "--find-renames",
            "-z",
            std::str::from_utf8(base).ok()?,
            "--",
        ]);
        // A path removed from the index but present again in the worktree
        // must not be paired with an addition as a rename. Exclude just those
        // original paths, including names that contain pathspec characters.
        for restored in &status.restored {
            let mut exclude = OsString::from(":(top,exclude,literal)");
            exclude.push(restored.path);
            command.arg(exclude);
        }
        let diff = self.capture(&mut command)?;
        let binary = apply_diff(&diff, &mut status)?;
        for check in status.restored.into_iter().chain(binary) {
            // A binary edit can cancel its staged version, and a staged
            // deletion can have a new file at the same path. Compare the
            // regular file with the original blob without writing an index.
            let path = root.join(check.path);
            let change = status.files.get_mut(check.path)?;
            change.base = Some(BaseBlob {
                oid: check.oid.to_vec(),
                previous: None,
            });
            if !path.symlink_metadata().ok()?.is_file() {
                change.available = false;
                continue;
            }
            let input = std::fs::File::options()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW_ANY | libc::O_NONBLOCK)
                .open(&path)
                .ok()?;
            let metadata = input.metadata().ok()?;
            if !metadata.is_file() || !check.oid.iter().all(u8::is_ascii_hexdigit) {
                return None;
            }
            let output = self.capture(
                self.git_command(&git, &root)
                    .args(["hash-object", "--no-filters", "--stdin"])
                    .stdin(input),
            )?;
            if lines::<1>(&output)?[0] == check.oid {
                if (metadata.mode() & 0o100 != 0) == (check.mode == b"100755") {
                    status.files.remove(check.path);
                } else {
                    change.kind = ChangeKind::Modified;
                    change.lines = Some((0, 0));
                }
            } else if change.kind == ChangeKind::Untracked {
                let net = self.capture(
                    self.git_command(&git, &root)
                        .args(&config)
                        .args([
                            "--literal-pathspecs",
                            "diff",
                            "--no-ext-diff",
                            "--no-textconv",
                            "--numstat",
                            "-z",
                        ])
                        .arg(OsStr::from_bytes(check.oid))
                        .arg("--")
                        .arg(check.path),
                )?;
                let mut rows = records(&net)?;
                let mut fields = rows.next()?.splitn(3, |&ch| ch == b'\t');
                change.lines = counts(fields.next()?, fields.next()?)?;
                if fields.next()? != check.path.as_os_str().as_bytes() || rows.next().is_some() {
                    return None;
                }
                change.kind = ChangeKind::Modified;
            }
        }
        let mut files: Vec<_> = status.files.into_values().collect();
        let (lines_added, lines_removed) = files.iter().filter_map(|change| change.lines).fold(
            (0u64, 0u64),
            |(added, removed), (plus, minus)| {
                (added.saturating_add(plus), removed.saturating_add(minus))
            },
        );
        files.sort_unstable_by(|a, b| a.kind.cmp(&b.kind).then_with(|| a.path.cmp(&b.path)));
        let changed_files = files.len();
        files.truncate(MAX_FILES);
        files.shrink_to_fit();
        for file in &mut files {
            if file.available {
                file.stamp = FileStamp::read(&root.join(&file.path));
                file.available = file.stamp.is_some();
            }
        }
        let head =
            (status.oid != b"(initial)").then(|| String::from_utf8_lossy(status.oid).into_owned());
        if self.head(&git, &root)? != head
            || !directory.current()
            || Instant::now() >= self.deadline
        {
            return None;
        }
        Some(Some(GitSummary {
            directory: Box::new(directory),
            head,
            branch,
            changed_files,
            lines_added,
            lines_removed,
            files,
        }))
    }

    fn head(&self, git: &Path, root: &Path) -> Option<Option<String>> {
        let (status, output) =
            self.git_output(git, root, &["rev-parse", "--verify", "--quiet", "HEAD"])?;
        if status.code() == Some(1) && output.is_empty() {
            return Some(None);
        }
        let [oid] = lines(&output)?;
        status
            .success()
            .then(|| String::from_utf8_lossy(oid).into_owned())
            .map(Some)
    }
}

struct Status<'a> {
    head: &'a [u8],
    oid: &'a [u8],
    tracked: BTreeMap<PathBuf, &'a [u8]>,
    restored: Vec<BlobCheck<'a>>,
    files: BTreeMap<PathBuf, Change>,
}

fn records(output: &[u8]) -> Option<impl Iterator<Item = &[u8]>> {
    (output.is_empty() || output.ends_with(b"\0")).then(|| {
        output
            .split_inclusive(|&byte| byte == 0)
            .map(|record| &record[..record.len() - 1])
    })
}

fn relative_path(path: &[u8]) -> Option<&Path> {
    let path = Path::new(OsStr::from_bytes(path));
    if path.as_os_str().is_empty()
        || !path
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
    {
        return None;
    }
    Some(path)
}

fn parse_status(output: &[u8]) -> Option<Status<'_>> {
    let mut status = Status {
        head: b"",
        oid: b"",
        tracked: BTreeMap::new(),
        restored: Vec::new(),
        files: BTreeMap::new(),
    };
    for entry in records(output)? {
        let (kind, path, available) = match entry.first()? {
            b'#' => {
                if let Some(head) = entry.strip_prefix(b"# branch.head ") {
                    status.head = head;
                } else if let Some(oid) = entry.strip_prefix(b"# branch.oid ") {
                    status.oid = oid;
                }
                continue;
            }
            b'1' => {
                let mut fields = entry.splitn(9, |&byte| byte == b' ');
                let xy = fields.nth(1)?;
                let mode = fields.nth(1)?;
                let oid = fields.nth(2)?;
                let path = relative_path(fields.nth(1)?)?;
                if xy.starts_with(b"D") && mode.starts_with(b"100") {
                    status.restored.push(BlobCheck { path, mode, oid });
                }
                status.tracked.insert(path.to_owned(), xy);
                continue;
            }
            b'u' => {
                let mut fields = entry.splitn(11, |&byte| byte == b' ');
                let mode = fields.nth(6)?;
                (
                    ChangeKind::Conflicted,
                    relative_path(fields.nth(3)?)?,
                    mode != b"000000",
                )
            }
            b'?' => (
                ChangeKind::Untracked,
                relative_path(entry.strip_prefix(b"? ")?)?,
                true,
            ),
            b'!' => continue,
            _ => return None,
        };
        status.files.insert(
            path.to_owned(),
            Change {
                path: path.to_owned(),
                kind,
                lines: Some((0, 0)),
                available,
                stamp: None,
                base: None,
            },
        );
    }
    status.restored.retain(|entry| {
        status
            .files
            .get(entry.path)
            .is_some_and(|file| file.kind == ChangeKind::Untracked)
    });
    (!status.head.is_empty() && !status.oid.is_empty()).then_some(status)
}

struct BlobCheck<'a> {
    path: &'a Path,
    mode: &'a [u8],
    oid: &'a [u8],
}

fn counts(plus: &[u8], minus: &[u8]) -> Option<Option<(u64, u64)>> {
    if (plus, minus) == (b"-", b"-") {
        return Some(None);
    }
    let number = |bytes| std::str::from_utf8(bytes).ok()?.parse::<u64>().ok();
    Some(Some((number(plus)?, number(minus)?)))
}

// Raw records describe the final file kind, but can include timestamp-only
// edits. Only an explicit numstat row (including 0/0) proves a net change.
// The raw section precedes numstat; the two sections need not have equal length.
fn apply_diff<'a>(output: &'a [u8], status: &mut Status<'_>) -> Option<Vec<BlobCheck<'a>>> {
    let mut raw = BTreeMap::new();
    let mut checks = Vec::new();
    let mut entries = records(output)?;
    while let Some(entry) = entries.next() {
        if let Some(header) = entry.strip_prefix(b":") {
            let mut fields = header.split(|&byte| byte == b' ');
            let (before, after) = (fields.next()?, fields.next()?);
            let (old, new) = (fields.next()?, fields.next()?);
            let kind = match fields.next()?.first()? {
                b'A' => ChangeKind::Added,
                b'D' => ChangeKind::Deleted,
                b'C' => ChangeKind::Copied,
                b'R' => ChangeKind::Renamed,
                b'M' | b'T' => ChangeKind::Modified,
                b'U' => ChangeKind::Conflicted,
                _ => return None,
            };
            let original = relative_path(entries.next()?)?;
            let (path, previous) = if matches!(kind, ChangeKind::Renamed | ChangeKind::Copied) {
                (relative_path(entries.next()?)?, Some(original))
            } else {
                (original, None)
            };
            let check_binary = kind == ChangeKind::Modified
                && before == after
                && after.starts_with(b"100")
                && new.iter().all(|&ch| ch == b'0');
            raw.insert(
                path,
                (
                    kind,
                    after.starts_with(b"100"),
                    check_binary,
                    before,
                    old,
                    previous,
                ),
            );
            continue;
        }
        let mut fields = entry.splitn(3, |&byte| byte == b'\t');
        let (plus, minus, path) = (fields.next()?, fields.next()?, fields.next()?);
        let path = if path.is_empty() {
            relative_path(entries.next()?)?;
            relative_path(entries.next()?)?
        } else {
            relative_path(path)?
        };
        let (kind, available, check_binary, mode, oid, previous) = raw.remove(path)?;
        // Porcelain keeps unmerged entries even when the file now matches
        // HEAD. It can also report a staged deletion plus a new untracked file.
        if status.files.contains_key(path) {
            continue;
        }
        let lines = counts(plus, minus)?;
        if check_binary && lines.is_none() {
            match status.tracked.get(path).copied() {
                None => continue,
                Some(b"MM") => checks.push(BlobCheck { path, mode, oid }),
                _ => (),
            }
        }
        status.files.insert(
            path.to_owned(),
            Change {
                path: path.to_owned(),
                kind,
                lines,
                available,
                stamp: None,
                base: mode.starts_with(b"100").then(|| BaseBlob {
                    oid: oid.to_vec(),
                    previous: previous.map(Path::to_owned),
                }),
            },
        );
    }
    Some(checks)
}

#[cfg(test)]
mod tests;

use super::*;
use std::collections::BTreeMap;
use std::path::Component;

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
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GitSummary {
    pub branch: String,
    pub changed_files: usize,
    pub lines_added: u64,
    pub lines_removed: u64,
    pub files: Vec<Change>,
}

/// Collect one working-tree summary. None means this path is not a worktree root.
/// All commands, including binary comparisons, share the same deadline.
pub fn collect_changes(
    root: &Path,
    hydrated_env: &[(OsString, OsString)],
) -> io::Result<Option<GitSummary>> {
    let probe = Probe {
        env: hydrated_env,
        deadline: Instant::now() + TIMEOUT,
        max_output: MAX_CHANGE_OUTPUT,
    };
    probe
        .changes(root)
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

    fn changes(&self, root: &Path) -> Option<Option<GitSummary>> {
        let git = self.git_path()?;
        let (status, worktree) = self.git_output(
            &git,
            root,
            &["rev-parse", "--is-inside-work-tree", "--show-prefix"],
        )?;
        if !status.success() || worktree != b"true\n\n" {
            return Some(None);
        }
        let root = root.canonicalize().ok()?;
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
        let diff = run(&[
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
        ])?;
        apply_diff(&diff, &mut status, |path, old| {
            // Git can report -/- for a binary whose unstaged edit undoes the
            // staged one. Supply an already opened regular file, never a path
            // Git could follow elsewhere. hash-object without -w writes nothing.
            use std::os::unix::fs::OpenOptionsExt;
            let path = root.join(path);
            if !path.symlink_metadata().ok()?.is_file() {
                return None;
            }
            let input = std::fs::File::options()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW_ANY | libc::O_NONBLOCK)
                .open(path)
                .ok()?;
            if !input.metadata().ok()?.is_file() {
                return None;
            }
            let output = self.capture(
                self.git_command(&git, &root)
                    .args(["hash-object", "--no-filters", "--stdin"])
                    .stdin(input),
            )?;
            Some(lines::<1>(&output)?[0] == old)
        })?;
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
        if Instant::now() >= self.deadline {
            return None;
        }
        Some(Some(GitSummary {
            branch,
            changed_files,
            lines_added,
            lines_removed,
            files,
        }))
    }
}

struct Status<'a> {
    head: &'a [u8],
    oid: &'a [u8],
    tracked: BTreeMap<PathBuf, &'a [u8]>,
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
                let path = relative_path(fields.nth(6)?)?;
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
            },
        );
    }
    (!status.head.is_empty() && !status.oid.is_empty()).then_some(status)
}

// Raw records describe the final file kind, but can include timestamp-only
// edits. Only an explicit numstat row (including 0/0) proves a net change.
// The raw section precedes numstat; the two sections need not have equal length.
fn apply_diff(
    output: &[u8],
    status: &mut Status<'_>,
    original_binary: impl Fn(&Path, &[u8]) -> Option<bool>,
) -> Option<()> {
    let mut raw = BTreeMap::new();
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
            let mut path = relative_path(entries.next()?)?;
            if matches!(kind, ChangeKind::Renamed | ChangeKind::Copied) {
                path = relative_path(entries.next()?)?;
            }
            let check_binary = (kind == ChangeKind::Modified
                && before == after
                && after.starts_with(b"100")
                && new.iter().all(|&ch| ch == b'0'))
            .then_some(old);
            raw.insert(path, (kind, after.starts_with(b"100"), check_binary));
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
        let (kind, available, check_binary) = raw.remove(path)?;
        // Porcelain keeps unmerged entries even when the file now matches
        // HEAD. It can also report a staged deletion plus a new untracked file.
        if status.files.contains_key(path) {
            continue;
        }
        let lines = if (plus, minus) == (b"-", b"-") {
            if let Some(old) = check_binary {
                match status.tracked.get(path).copied() {
                    None => continue,
                    Some(b"MM") if original_binary(path, old)? => continue,
                    _ => (),
                }
            }
            None
        } else {
            let number = |bytes| std::str::from_utf8(bytes).ok()?.parse::<u64>().ok();
            Some((number(plus)?, number(minus)?))
        };
        status.files.insert(
            path.to_owned(),
            Change {
                path: path.to_owned(),
                kind,
                lines,
                available,
            },
        );
    }
    Some(())
}

#[cfg(test)]
mod tests;

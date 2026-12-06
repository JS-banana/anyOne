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
/// Both commands, and any fallback probes, share the same deadline.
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
    fn changes(&self, root: &Path) -> Option<Option<GitSummary>> {
        let git = self.git_path()?;
        // Git reports status paths from the top level even when invoked in a
        // subdirectory. A previously added non-Git project can become one.
        let (status, worktree) = self.git_output(
            &git,
            root,
            &["rev-parse", "--is-inside-work-tree", "--show-prefix"],
        )?;
        if !status.success() || worktree != b"true\n\n" {
            return Some(None);
        }
        let status_output = self.git(
            &git,
            root,
            &[
                "status",
                "--porcelain=v2",
                "-z",
                "--branch",
                "--untracked-files=normal",
            ],
        )?;
        let mut status = parse_status(&status_output)?;
        if status.folded_untracked {
            // "normal" folds whole directories. Expand them with the same
            // standard excludes so K and the list reflect individual files.
            let untracked = self.git(
                &git,
                root,
                &["ls-files", "--others", "--exclude-standard", "-z"],
            )?;
            status
                .files
                .retain(|_, change| change.kind != ChangeKind::Untracked);
            for path in records(&untracked)? {
                add_untracked(&mut status.files, path)?;
            }
        }
        let branch = if status.head == b"(detached)" {
            self.short_head(&git, root)?
        } else {
            branch_name(status.head)
        };
        let empty_tree;
        let base = if status.unborn {
            let hash = self.git(&git, root, &["hash-object", "-t", "tree", "--stdin"])?;
            let [hash] = lines(&hash)?;
            empty_tree = std::str::from_utf8(hash).ok()?.to_owned();
            &empty_tree
        } else {
            "HEAD"
        };
        let numstat = self.git(
            &git,
            root,
            &[
                "-c",
                "diff.autoRefreshIndex=false",
                "diff",
                "--no-ext-diff",
                "--no-textconv",
                "--numstat",
                "-z",
                base,
                "--",
            ],
        )?;
        let (lines_added, lines_removed) = apply_numstat(&numstat, &mut status.files)?;
        let mut files: Vec<_> = status.files.into_values().collect();
        files.sort_unstable_by(|a, b| a.kind.cmp(&b.kind).then_with(|| a.path.cmp(&b.path)));
        let changed_files = files.len();
        files.truncate(MAX_FILES);
        files.shrink_to_fit();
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
    unborn: bool,
    folded_untracked: bool,
    files: BTreeMap<PathBuf, Change>,
}

fn records(output: &[u8]) -> Option<impl Iterator<Item = &[u8]>> {
    (output.is_empty() || output.ends_with(b"\0")).then(|| {
        output
            .split_inclusive(|&byte| byte == 0)
            .map(|record| &record[..record.len() - 1])
    })
}

fn relative_path(path: &[u8]) -> Option<PathBuf> {
    let path = Path::new(OsStr::from_bytes(path));
    if path.as_os_str().is_empty()
        || !path
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
    {
        return None;
    }
    Some(path.to_path_buf())
}

fn add_untracked(files: &mut BTreeMap<PathBuf, Change>, path: &[u8]) -> Option<()> {
    let path = relative_path(path)?;
    files
        .entry(path.clone())
        .and_modify(|change| change.available = true)
        .or_insert(Change {
            path,
            kind: ChangeKind::Untracked,
            lines: Some((0, 0)),
            available: true,
        });
    Some(())
}

fn parse_status(output: &[u8]) -> Option<Status<'_>> {
    let mut status = Status {
        head: b"",
        unborn: false,
        folded_untracked: false,
        files: BTreeMap::new(),
    };
    let mut entries = records(output)?;
    while let Some(entry) = entries.next() {
        match entry.first()? {
            b'#' => {
                if let Some(head) = entry.strip_prefix(b"# branch.head ") {
                    status.head = head;
                } else if entry == b"# branch.oid (initial)" {
                    status.unborn = true;
                }
            }
            b'?' => {
                let path = entry.strip_prefix(b"? ")?;
                status.folded_untracked |= path.ends_with(b"/");
                add_untracked(&mut status.files, path)?;
            }
            b'!' => (),
            kind @ (b'1' | b'2' | b'u') => {
                let (mode_field, path_field) = match kind {
                    b'1' => (5, 8),
                    b'2' => (5, 9),
                    _ => (6, 10),
                };
                let mut fields = entry.splitn(path_field + 1, |&byte| byte == b' ');
                let xy = fields.nth(1)?;
                let mode = fields.nth(mode_field - 2)?;
                let path = relative_path(fields.nth(path_field - mode_field - 1)?)?;
                let kind = match kind {
                    b'u' => ChangeKind::Conflicted,
                    b'2' => {
                        relative_path(entries.next()?)?;
                        if xy.contains(&b'C') {
                            ChangeKind::Copied
                        } else {
                            ChangeKind::Renamed
                        }
                    }
                    _ if xy.contains(&b'D') => ChangeKind::Deleted,
                    _ if xy.contains(&b'A') => ChangeKind::Added,
                    _ => ChangeKind::Modified,
                };
                status.files.insert(
                    path.clone(),
                    Change {
                        path,
                        kind,
                        lines: Some((0, 0)),
                        available: mode != b"000000",
                    },
                );
            }
            _ => return None,
        }
    }
    (!status.head.is_empty()).then_some(status)
}

fn apply_numstat(output: &[u8], files: &mut BTreeMap<PathBuf, Change>) -> Option<(u64, u64)> {
    let mut added = 0u64;
    let mut removed = 0u64;
    let mut entries = records(output)?;
    while let Some(entry) = entries.next() {
        let mut fields = entry.splitn(3, |&byte| byte == b'\t');
        let (plus, minus, path) = (fields.next()?, fields.next()?, fields.next()?);
        let path = if path.is_empty() {
            relative_path(entries.next()?)?;
            entries.next()?
        } else {
            path
        };
        let number = |bytes| std::str::from_utf8(bytes).ok()?.parse::<u64>().ok();
        let lines = if (plus, minus) == (b"-", b"-") {
            None
        } else {
            let (plus, minus) = (number(plus)?, number(minus)?);
            added = added.saturating_add(plus);
            removed = removed.saturating_add(minus);
            Some((plus, minus))
        };
        if let Some(file) = files.get_mut(Path::new(OsStr::from_bytes(path)))
            && file.kind != ChangeKind::Untracked
        {
            file.lines = lines;
        }
    }
    Some((added, removed))
}

#[cfg(test)]
mod tests;

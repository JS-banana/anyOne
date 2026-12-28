//! Read one listed entry on a utility worker. Only the metadata in Request
//! can survive a visit. Bodies have no Debug or persistence representation.
use super::*;
use similar::{ChangeTag, TextDiff};

const MAX_BYTES: usize = 1024 * 1024;
const MAX_LINES: usize = 5000;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mode {
    Diff,
    Source,
    Base,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LineKind {
    Text,
    Context,
    Added,
    Removed,
    Hunk,
    Note,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Problem {
    Changed,
    Missing,
    Unsafe,
    Denied,
    Conflict,
    Binary,
    Encoding,
    Unavailable,
}

pub struct Line {
    pub kind: LineKind,
    /// One-based. Zero denotes an absent side.
    pub old: usize,
    pub new: usize,
    pub text: String,
}

pub struct Document {
    pub mode: Mode,
    pub head: Option<String>,
    pub previous_path: Option<PathBuf>,
    pub allows_diff: bool,
    pub truncated: bool,
    pub lines: Vec<Line>,
    remaining: usize,
}

#[derive(Clone, Eq, PartialEq)]
pub struct Request {
    directory: Box<LaunchDirectory>,
    head: Option<String>,
    branch: String,
    file: Change,
}

impl GitSummary {
    pub fn preview_request(&self, relative: &Path) -> Result<Request, Problem> {
        // Path's component equality normalizes repeated slashes. A row ID
        // from the caller has to be byte-for-byte identical, not normalized.
        let file = self
            .files
            .iter()
            .find(|entry| entry.path.as_os_str() == relative.as_os_str())
            .ok_or(Problem::Missing)?;
        if file.kind == ChangeKind::Conflicted {
            return Err(Problem::Conflict);
        }
        if file.kind != ChangeKind::Deleted && file.stamp.is_none() {
            return Err(Problem::Unsafe);
        }
        if !matches!(file.kind, ChangeKind::Added | ChangeKind::Untracked) && file.base.is_none() {
            return Err(Problem::Unsafe);
        }
        Ok(Request {
            directory: self.directory.clone(),
            head: self.head.clone(),
            branch: self.branch.clone(),
            file: file.clone(),
        })
    }
}

impl Request {
    pub fn read(&self, mode: Mode, env: &[(OsString, OsString)]) -> Result<Document, Problem> {
        let probe = Probe {
            env,
            deadline: Instant::now() + TIMEOUT,
            max_output: MAX_OUTPUT,
        };
        let git = probe.git_path().ok_or(Problem::Unavailable)?;
        let root = self
            .directory
            .project
            .worktree
            .as_deref()
            .ok_or(Problem::Changed)?;
        let check = || {
            if !self.directory.current() {
                return Err(Problem::Changed);
            }
            let identity = probe.identity(&git, root).ok_or(Problem::Unavailable)?;
            if identity != self.directory.project
                || identity.branch.as_ref() != Some(&self.branch)
                || probe.head(&git, root).ok_or(Problem::Unavailable)? != self.head
            {
                return Err(Problem::Changed);
            }
            Ok(())
        };
        check()?;
        let path = root.join(&self.file.path);
        let deleted = self.file.kind == ChangeKind::Deleted;
        let mut doc = Document::new(
            if deleted { Mode::Base } else { Mode::Source },
            self.head.clone(),
            self.file
                .base
                .as_ref()
                .and_then(|base| base.previous.clone()),
            !deleted && self.file.kind != ChangeKind::Untracked,
        );
        if deleted {
            ensure_absent(&path)?;
            let old = self.base_text(&probe, &git, root)?;
            doc.source(&old);
        } else {
            let current = self.working_text(&path)?;
            if current.truncated {
                doc.allows_diff = false;
            }
            if mode == Mode::Diff && doc.allows_diff {
                let old = self.base_text(&probe, &git, root)?;
                if old.truncated {
                    doc.allows_diff = false;
                    doc.push(LineKind::Note, 0, 0, "基准文件过大，显示当前文件");
                    doc.source(&current);
                } else {
                    doc.diff(&old.body, &current.body, probe.deadline);
                }
            } else {
                doc.source(&current);
            }
        }
        // The pathname, checkout and base can all change during cat-file
        // or diff computation. Never publish the previous version as current.
        check()?;
        if deleted {
            ensure_absent(&path)?;
        } else if FileStamp::read(&path) != self.file.stamp {
            return Err(Problem::Changed);
        }
        if !self.directory.current() || Instant::now() >= probe.deadline {
            return Err(Problem::Changed);
        }
        Ok(doc)
    }

    fn working_text(&self, path: &Path) -> Result<Source, Problem> {
        let stamp = self.file.stamp.as_ref().ok_or(Problem::Unsafe)?;
        // Opening a FIFO, even with O_NONBLOCK, can wake a waiting writer.
        // Check the name without opening it, then validate the actual handle.
        let current = path.symlink_metadata().map_err(read_error)?;
        if !current.is_file() {
            return Err(Problem::Unsafe);
        }
        if FileStamp::from_metadata(&current).as_ref() != Some(stamp) {
            return Err(Problem::Changed);
        }
        // Do not follow a link in *any* component and do not block if a
        // writer replaced the entry with a pipe after listing.
        let file = std::fs::File::options()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW_ANY | libc::O_NONBLOCK | libc::O_NOCTTY)
            .open(path)
            .map_err(read_error)?;
        let validate = || {
            let metadata = file.metadata().map_err(read_error)?;
            if FileStamp::from_metadata(&metadata).as_ref() != Some(stamp) {
                return Err(Problem::Changed);
            }
            Ok(())
        };
        validate()?;
        let mut prefix = Prefix::default();
        let mut chunk = [0; 8192];
        loop {
            let len = (&file).read(&mut chunk).map_err(read_error)?;
            if len == 0 || !prefix.extend(&chunk[..len]) {
                break;
            }
        }
        validate()?;
        if !prefix.truncated && prefix.bytes.len() as u64 != stamp.size {
            return Err(Problem::Changed);
        }
        prefix.decode()
    }

    fn base_text(&self, probe: &Probe<'_>, git: &Path, root: &Path) -> Result<Source, Problem> {
        if self.file.kind == ChangeKind::Added {
            return Prefix::default().decode();
        }
        let base = self.file.base.as_ref().ok_or(Problem::Unsafe)?;
        if !matches!(base.oid.len(), 40 | 64) || !base.oid.iter().all(u8::is_ascii_hexdigit) {
            return Err(Problem::Unsafe);
        }
        // Only a raw, regular-file blob OID reaches git. No pathspec,
        // replacement objects, textconv, external diff or worktree filter.
        let mut prefix = Prefix::default();
        let status = probe.read_output(
            probe
                .git_command(git, root)
                .args(["cat-file", "blob"])
                .arg(OsStr::from_bytes(&base.oid)),
            |chunk| prefix.extend(chunk),
        );
        if !prefix.truncated && !status.is_some_and(|s| s.success()) {
            return Err(Problem::Unavailable);
        }
        prefix.decode()
    }
}

fn read_error(error: io::Error) -> Problem {
    match error.kind() {
        io::ErrorKind::NotFound => Problem::Missing,
        io::ErrorKind::PermissionDenied => Problem::Denied,
        _ if error.raw_os_error() == Some(libc::ELOOP) => Problem::Unsafe,
        _ => Problem::Unavailable,
    }
}

fn ensure_absent(path: &Path) -> Result<(), Problem> {
    match std::fs::File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW_ANY | libc::O_NONBLOCK | libc::O_EVTONLY)
        .open(path)
    {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(read_error(error)),
        Ok(_) => Err(Problem::Changed),
    }
}

struct Source {
    body: String,
    truncated: bool,
}

#[derive(Default)]
struct Prefix {
    bytes: Vec<u8>,
    breaks: usize,
    truncated: bool,
}

impl Prefix {
    // Leave an exact-size file complete. Only a subsequent byte proves
    // truncation. Never inspect invalid data past the chosen boundary.
    fn extend(&mut self, chunk: &[u8]) -> bool {
        let mut count = 0;
        for &byte in chunk {
            if self.bytes.len() + count == MAX_BYTES || self.breaks == MAX_LINES {
                self.truncated = true;
                break;
            }
            count += 1;
            self.breaks += usize::from(byte == b'\n');
        }
        self.bytes.extend_from_slice(&chunk[..count]);
        !self.truncated
    }

    fn decode(self) -> Result<Source, Problem> {
        let Self {
            mut bytes,
            truncated,
            ..
        } = self;
        if bytes.contains(&0) {
            return Err(Problem::Binary);
        }
        if let Err(error) = std::str::from_utf8(&bytes) {
            if truncated && error.error_len().is_none() {
                bytes.truncate(error.valid_up_to());
            } else {
                return Err(Problem::Encoding);
            }
        }
        Ok(Source {
            body: String::from_utf8(bytes).map_err(|_| Problem::Encoding)?,
            truncated,
        })
    }
}

impl Document {
    pub(crate) fn new(
        mode: Mode,
        head: Option<String>,
        previous_path: Option<PathBuf>,
        allows_diff: bool,
    ) -> Self {
        Self {
            mode,
            head,
            previous_path,
            allows_diff,
            truncated: false,
            lines: Vec::new(),
            remaining: MAX_BYTES,
        }
    }

    fn push(&mut self, kind: LineKind, old: usize, new: usize, value: &str) -> bool {
        if self.lines.len() == MAX_LINES || self.remaining == 0 {
            self.truncated = true;
            return false;
        }
        let value = value
            .strip_suffix("\r\n")
            .or_else(|| value.strip_suffix('\n'))
            .unwrap_or(value);
        // TextKit also interprets these control characters as paragraph
        // boundaries. Do not let a control introduce phantom numbered rows.
        let mut text = value
            .replace('\r', "␍")
            .replace(['\u{b}', '\u{c}', '\u{85}', '\u{2028}', '\u{2029}'], "↵");
        if text.len() > self.remaining {
            text.truncate(text.floor_char_boundary(self.remaining));
            self.truncated = true;
        }
        self.remaining = self.remaining.saturating_sub(text.len() + 1);
        self.lines.push(Line {
            kind,
            old,
            new,
            text,
        });
        !self.truncated
    }

    fn source(&mut self, source: &Source) {
        for (idx, line) in source.body.split_inclusive('\n').enumerate() {
            let (old, new) = if self.mode == Mode::Base {
                (idx + 1, 0)
            } else {
                (0, idx + 1)
            };
            if !self.push(LineKind::Text, old, new, line) {
                break;
            }
        }
        self.truncated |= source.truncated;
    }

    fn diff(&mut self, old: &str, new: &str, deadline: Instant) {
        self.mode = Mode::Diff;
        let changes = TextDiff::configure()
            .deadline(deadline.min(Instant::now() + Duration::from_millis(200)))
            .diff_lines(old, new);
        for group in changes.grouped_ops(3) {
            let (Some(first), Some(last)) = (group.first(), group.last()) else {
                continue;
            };
            let range = |start: usize, end: usize| {
                let count = end - start;
                let first = if count == 0 { start } else { start + 1 };
                format!("{first},{count}")
            };
            let before = range(first.old_range().start, last.old_range().end);
            let after = range(first.new_range().start, last.new_range().end);
            if !self.push(LineKind::Hunk, 0, 0, &format!("@@ -{before} +{after} @@")) {
                return;
            }
            for op in group {
                for change in changes.iter_changes(&op) {
                    let kind = match change.tag() {
                        ChangeTag::Equal => LineKind::Context,
                        ChangeTag::Insert => LineKind::Added,
                        ChangeTag::Delete => LineKind::Removed,
                    };
                    let number = |idx: Option<usize>| idx.map_or(0, |idx| idx + 1);
                    if !self.push(
                        kind,
                        number(change.old_index()),
                        number(change.new_index()),
                        change.value(),
                    ) {
                        return;
                    }
                    if !change.value().ends_with('\n')
                        && !self.push(LineKind::Note, 0, 0, "文件末尾没有换行符")
                    {
                        return;
                    }
                }
            }
        }
        if self.lines.is_empty() {
            self.push(LineKind::Note, 0, 0, "文本内容没有变化");
        }
    }
}

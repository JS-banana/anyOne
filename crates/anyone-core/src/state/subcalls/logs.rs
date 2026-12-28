use crate::{observe::processes::OutputFile, text::is_display_char};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, SeekFrom},
    os::unix::{fs::MetadataExt, fs::OpenOptionsExt},
    path::Path,
};

pub(super) const TAIL_LIMIT: usize = 64 * 1024;
const LINE_LIMIT: usize = 4 * 1024;
const WARNING_LIMIT: usize = 256 * 1024;
const KEYWORDS: [&str; 4] = [
    "usage limit",
    "not supported",
    "unauthorized",
    "not logged in",
];

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) struct FileStamp {
    device: u64,
    inode: u64,
    pub len: u64,
}

impl FileStamp {
    fn regular(meta: fs::Metadata) -> io::Result<Self> {
        if !meta.is_file() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(Self {
            device: meta.dev(),
            inode: meta.ino(),
            len: meta.len(),
        })
    }

    pub(super) fn read(path: &Path) -> io::Result<Self> {
        Self::regular(fs::metadata(path)?)
    }

    pub(super) fn same_file(self, other: Self) -> bool {
        self.device == other.device && self.inode == other.inode
    }

    pub(super) fn matches_fd(self, file: &OutputFile) -> bool {
        self.device == file.device && self.inode == file.inode
    }
}

#[derive(Clone, Copy)]
pub(super) enum LogSource<'a> {
    Descriptor(&'a OutputFile),
    Explicit(&'a Path),
}

impl<'a> LogSource<'a> {
    pub(super) fn path(self) -> &'a Path {
        match self {
            Self::Descriptor(file) => &file.path,
            Self::Explicit(path) => path,
        }
    }

    pub(super) fn matches(self, stamp: FileStamp) -> bool {
        match self {
            Self::Descriptor(file) => stamp.matches_fd(file),
            Self::Explicit(_) => true,
        }
    }
}

// Ok(None) means the opened vnode differs from the remembered descriptor.
fn open_regular(source: LogSource<'_>) -> io::Result<Option<(File, FileStamp)>> {
    let path = source.path().canonicalize()?;
    // Check before open, as even a read-only open of a special file can have
    // effects. NONBLOCK and the second check cover concurrent replacement.
    FileStamp::read(&path)?;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(path)?;
    let stamp = FileStamp::regular(file.metadata()?)?;
    Ok(source.matches(stamp).then_some((file, stamp)))
}

#[derive(Default)]
struct Cursor {
    stamp: Option<FileStamp>,
    offset: u64,
}

impl Cursor {
    fn seek_tail(&mut self, file: &mut File, stamp: FileStamp, limit: usize) -> io::Result<bool> {
        self.offset = stamp.len.saturating_sub(limit as u64);
        let Some(before) = self.offset.checked_sub(1) else {
            return Ok(false);
        };
        let mut previous = [0];
        file.seek(SeekFrom::Start(before))?;
        file.read_exact(&mut previous)?;
        Ok(previous[0] != b'\n')
    }

    fn needs_reset(&self, stamp: FileStamp) -> bool {
        self.stamp
            .is_none_or(|old| !old.same_file(stamp) || stamp.len < old.len)
            || stamp.len < self.offset
    }

    fn read(&mut self, mut file: File, stamp: FileStamp, limit: usize) -> io::Result<Vec<u8>> {
        let len = (stamp.len.saturating_sub(self.offset)).min(limit as u64);
        let mut bytes = Vec::with_capacity(len as usize);
        if len != 0 {
            file.seek(SeekFrom::Start(self.offset))?;
            file.take(len).read_to_end(&mut bytes)?;
        }
        self.stamp = Some(stamp);
        self.offset += bytes.len() as u64;
        Ok(bytes)
    }
}

#[derive(Default)]
struct WarningLog {
    cursor: Cursor,
    line: Vec<u8>,
    sanitize: Sanitize,
}

impl WarningLog {
    fn update(
        &mut self,
        source: Option<LogSource<'_>>,
        budget: usize,
        ended: bool,
    ) -> (usize, Option<(&'static str, String)>) {
        let mut used = 0;
        if let Some((mut file, stamp)) =
            source.and_then(|source| open_regular(source).ok().flatten())
        {
            if self.cursor.needs_reset(stamp) {
                *self = Self::default();
            }
            let skip_partial =
                if ended && stamp.len.saturating_sub(self.cursor.offset) > budget as u64 {
                    // No more observation rounds will run for this process. Check
                    // the most recent complete lines, including its final errors.
                    *self = Self::default();
                    match self.cursor.seek_tail(&mut file, stamp, budget) {
                        Ok(skip) => skip,
                        Err(_) => return (0, None),
                    }
                } else {
                    false
                };
            if let Ok(bytes) = self.cursor.read(file, stamp, budget) {
                used = bytes.len();
                let bytes = if skip_partial {
                    bytes
                        .iter()
                        .position(|&byte| byte == b'\n')
                        .map_or(&[][..], |position| &bytes[position + 1..])
                } else {
                    &bytes
                };
                for chunk in bytes.split_inclusive(|&b| b == b'\n') {
                    let read = chunk.len().min(LINE_LIMIT - self.line.len());
                    self.line.extend_from_slice(&chunk[..read]);
                    if chunk.ends_with(b"\n")
                        && let Some(line) = self.finish_line()
                    {
                        return (used, Some(line));
                    }
                }
            }
        } else if !ended {
            // Disappearance before the next read is also a file boundary.
            *self = Self::default();
        }
        let at_end = self
            .cursor
            .stamp
            .is_none_or(|stamp| self.cursor.offset >= stamp.len);
        (
            used,
            (ended && at_end).then(|| self.finish_line()).flatten(),
        )
    }

    fn finish_line(&mut self) -> Option<(&'static str, String)> {
        let mut line = String::new();
        self.sanitize.decode(&self.line, true, &mut line);
        self.line.clear();
        let lower = line.to_ascii_lowercase();
        // The matched keyword can lie past the abbreviated line. Keep a
        // separate static label for views that may not show any log text.
        let keyword = KEYWORDS.into_iter().find(|key| lower.contains(key))?;
        let excerpt = line
            .chars()
            .filter(|&c| is_display_char(c))
            .take(200)
            .collect();
        Some((keyword, excerpt))
    }
}

#[derive(Default)]
pub(super) struct WarningLogs([WarningLog; 2]);

impl WarningLogs {
    pub(super) fn update(
        &mut self,
        stdout: Option<&OutputFile>,
        stderr: Option<&OutputFile>,
        ended: bool,
    ) -> Option<(&'static str, String)> {
        let stderr = stderr
            .filter(|file| {
                stdout.is_none_or(|out| {
                    file.path != out.path || file.device != out.device || file.inode != out.inode
                })
            })
            .map(LogSource::Descriptor);
        let stdout = stdout.map(LogSource::Descriptor);
        if ended {
            return self.0[0]
                .update(stdout, WARNING_LIMIT, true)
                .1
                .or_else(|| self.0[1].update(stderr, WARNING_LIMIT, true).1);
        }
        let stdout_budget = if stderr.is_some() {
            WARNING_LIMIT / 2
        } else {
            WARNING_LIMIT
        };
        let (used, line) = self.0[0].update(stdout, stdout_budget, false);
        line.or_else(|| self.0[1].update(stderr, WARNING_LIMIT - used, false).1)
    }
}

#[derive(Default)]
pub(super) struct Tail {
    cursor: Cursor,
    sanitize: Sanitize,
    started: bool,
    skip_partial: bool,
}

pub(super) enum TailUpdate {
    Text { reset: bool, text: String },
    Replaced,
}

impl Tail {
    /// The first update is a reset even if the file does not yet exist.
    pub(super) fn update(
        &mut self,
        source: Option<LogSource<'_>>,
        ended: bool,
    ) -> Option<TailUpdate> {
        let first = !self.started;
        let (mut file, stamp) = match source.map(open_regular) {
            Some(Ok(Some(opened))) => opened,
            Some(Ok(None)) => return Some(TailUpdate::Replaced),
            _ => {
                let reset = first || self.cursor.stamp.is_some();
                *self = Self {
                    started: true,
                    ..Self::default()
                };
                return reset.then(|| TailUpdate::Text {
                    reset: true,
                    text: String::new(),
                });
            }
        };
        let reset = self.cursor.needs_reset(stamp);
        if reset {
            self.skip_partial = self.cursor.seek_tail(&mut file, stamp, TAIL_LIMIT).ok()?;
            self.sanitize = Sanitize::default();
        }
        let bytes = self.cursor.read(file, stamp, TAIL_LIMIT).ok()?;
        let bytes = if self.skip_partial {
            if let Some(i) = bytes.iter().position(|&b| b == b'\n') {
                self.skip_partial = false;
                &bytes[i + 1..]
            } else {
                &[]
            }
        } else {
            &bytes
        };
        let mut text = String::new();
        self.sanitize
            .decode(bytes, ended && self.cursor.offset == stamp.len, &mut text);
        self.started = true;
        if reset && text.len() > TAIL_LIMIT {
            // UTF-8 replacement can expand the raw bytes. The delivered
            // suffix still starts on a line boundary and fits the same cap.
            let bytes = text.as_bytes();
            let cut = bytes.len() - TAIL_LIMIT;
            let start = if bytes[cut - 1] == b'\n' {
                Some(cut)
            } else {
                bytes[cut..]
                    .iter()
                    .position(|&b| b == b'\n')
                    .map(|i| cut + i + 1)
            };
            text = start.map_or_else(String::new, |start| text.split_off(start));
        }
        (reset || !text.is_empty()).then_some(TailUpdate::Text { reset, text })
    }
}

// Handle escape sequences and a split UTF-8 scalar across incremental reads.
#[derive(Default)]
struct Sanitize {
    state: Escape,
    utf8: Vec<u8>,
}

#[derive(Default)]
enum Escape {
    #[default]
    Text,
    Start,
    Intermediate,
    SingleShift,
    Csi,
    String {
        osc: bool,
        esc: bool,
    },
}

impl Sanitize {
    fn decode(&mut self, bytes: &[u8], end: bool, out: &mut String) {
        let mut pending = std::mem::take(&mut self.utf8);
        pending.extend_from_slice(bytes);
        let mut rest = pending.as_slice();
        while !rest.is_empty() {
            match std::str::from_utf8(rest) {
                Ok(text) => {
                    self.filter(text, out);
                    break;
                }
                Err(err) => {
                    let (valid, after) = rest.split_at(err.valid_up_to());
                    self.filter(std::str::from_utf8(valid).expect("valid UTF-8 prefix"), out);
                    match err.error_len() {
                        Some(n) => {
                            self.filter("\u{fffd}", out);
                            rest = &after[n..];
                        }
                        None => {
                            if end {
                                self.filter("\u{fffd}", out);
                            } else {
                                self.utf8.extend_from_slice(after);
                            }
                            break;
                        }
                    }
                }
            }
        }
    }

    fn filter(&mut self, text: &str, out: &mut String) {
        use Escape::*;
        for c in text.chars() {
            self.state = match (&self.state, c) {
                (_, '\x18' | '\x1a') => Text,
                (String { osc: true, .. }, '\u{7}') => Text,
                (String { esc: true, .. }, '\\') | (String { .. }, '\u{9c}') => Text,
                (String { osc, .. }, _) => String {
                    osc: *osc,
                    esc: c == '\x1b',
                },
                (_, '\x1b') => Start,
                (_, '\u{9b}') | (Start, '[') => Csi,
                (_, '\u{8e}' | '\u{8f}') | (Start, 'N' | 'O') => SingleShift,
                (_, '\u{9d}') | (Start, ']') => String {
                    osc: true,
                    esc: false,
                },
                (_, '\u{90}' | '\u{98}' | '\u{9e}' | '\u{9f}') | (Start, 'P' | 'X' | '^' | '_') => {
                    String {
                        osc: false,
                        esc: false,
                    }
                }
                (Csi, '\x20'..='\x3f') => Csi,
                (Start | Intermediate, '\x20'..='\x2f') => Intermediate,
                (Text, c) => {
                    if matches!(c, '\n' | '\t') || is_display_char(c) {
                        out.push(c);
                    }
                    Text
                }
                _ => Text,
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn warning_lines_are_incremental_bounded_and_reset_at_file_boundaries() {
        let dir = tempfile::tempdir_in("/tmp").unwrap();
        let path = dir.path().join("stderr");
        let mut content = vec![b'x'; LINE_LIMIT];
        content.extend_from_slice(b" unauthorized\n");
        content.extend_from_slice(b"no match\n");
        fs::write(&path, content).unwrap();
        let source = Some(LogSource::Explicit(&path));
        let mut log = WarningLog::default();
        assert_eq!(log.update(source, WARNING_LIMIT, false).1, None);
        fs::write(&path, b"NOT SUP").unwrap();
        assert_eq!(log.update(source, WARNING_LIMIT, false).1, None);
        let mut writer = OpenOptions::new().append(true).open(&path).unwrap();
        writer.write_all(b"PORTED\n").unwrap();
        assert_eq!(
            log.update(source, WARNING_LIMIT, false).1,
            Some(("not supported", "NOT SUPPORTED".into()))
        );

        let replacement = dir.path().join("replacement");
        let line = format!("\x1b[31munauthorized\x1b[0m\t{}", "文".repeat(400));
        fs::write(&replacement, line).unwrap();
        fs::rename(replacement, &path).unwrap();
        assert_eq!(log.update(source, WARNING_LIMIT, false).1, None);
        let (keyword, line) = log.update(source, WARNING_LIMIT, true).1.unwrap();
        assert_eq!(keyword, "unauthorized");
        assert_eq!(line, format!("unauthorized{}", "文".repeat(188)));

        let mut content = vec![b'\n'; WARNING_LIMIT];
        content.extend_from_slice(b"usage limit\n");
        let replacement = dir.path().join("replacement");
        fs::write(&replacement, content).unwrap();
        fs::rename(replacement, &path).unwrap();
        assert_eq!(
            log.update(source, WARNING_LIMIT, false),
            (WARNING_LIMIT, None)
        );
        assert_eq!(
            log.update(source, WARNING_LIMIT, false).1,
            Some(("usage limit", "usage limit".into()))
        );
        let mut writer = OpenOptions::new().append(true).open(&path).unwrap();
        writeln!(writer, "{}NOT LOGGED IN", "文".repeat(320)).unwrap();
        assert_eq!(
            log.update(source, WARNING_LIMIT, false).1,
            Some(("not logged in", "文".repeat(200)))
        );
    }

    #[test]
    fn decoded_initial_tail_fits_the_byte_cap_and_keeps_complete_line_starts() {
        let dir = tempfile::tempdir_in("/tmp").unwrap();
        let path = dir.path().join("log");
        let line = [0xff; 1023];
        let mut file = File::create(&path).unwrap();
        for _ in 0..32 {
            file.write_all(&line).unwrap();
            file.write_all(b"\n").unwrap();
        }
        file.write_all(b"end\x1bOA\n").unwrap();
        let Some(TailUpdate::Text { reset, text }) =
            Tail::default().update(Some(LogSource::Explicit(&path)), true)
        else {
            panic!("expected initial text");
        };
        assert!(reset && text.len() <= TAIL_LIMIT);
        assert!(text.ends_with("end\n"));
        for line in text.lines().filter(|&line| line != "end") {
            assert_eq!(line.chars().count(), 1023);
        }
    }
}

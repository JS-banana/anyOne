use std::{
    fs,
    io::{self, BufRead, BufReader, ErrorKind, Read, Seek, SeekFrom},
    ops::ControlFlow,
    os::unix::fs::MetadataExt,
    path::Path,
    time::Instant,
};

pub(crate) enum LineEvent<'a> {
    Reset,
    Skipped,
    Line(&'a [u8]),
}

/// Only newline-terminated lines advance the restorable offset.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Position {
    pub dev: u64,
    pub inode: u64,
    pub offset: u64,
}

impl Position {
    pub(crate) fn matches(self, metadata: &fs::Metadata) -> bool {
        metadata.is_file()
            && (metadata.dev(), metadata.ino()) == (self.dev, self.inode)
            && metadata.len() >= self.offset
    }
}

pub(crate) struct Batch<B> {
    pub consumed: u64,
    pub read: u64,
    pub more: bool,
    pub failed: bool,
    pub result: Option<B>,
}

impl<B> Default for Batch<B> {
    fn default() -> Self {
        Self {
            consumed: 0,
            read: 0,
            more: false,
            failed: false,
            result: None,
        }
    }
}

/// Follow complete, bounded lines in a regular transcript. A missing file
/// leaves the cursor alone. Replacement and truncation discard the partial line.
#[derive(Default)]
pub(crate) struct Lines {
    identity: Option<(u64, u64)>,
    offset: u64,
    complete_offset: u64,
    line: Vec<u8>,
    skipping: bool,
    skipped: u64,
}

impl Lines {
    /// Includes the partial line, unlike the checkpoint used for persistence.
    pub(crate) fn read_offset(&self, end: Position) -> u64 {
        if self.identity == Some((end.dev, end.inode)) && self.offset <= end.offset {
            self.offset
        } else {
            0
        }
    }

    pub(crate) fn resume(position: Option<Position>) -> Self {
        position.map_or_else(Self::default, |p| Self {
            identity: Some((p.dev, p.inode)),
            offset: p.offset,
            complete_offset: p.offset,
            ..Self::default()
        })
    }

    pub(crate) fn position(&self) -> Option<Position> {
        let (dev, inode) = self.identity?;
        Some(Position {
            dev,
            inode,
            offset: self.complete_offset,
        })
    }

    /// Inspect restored files without recounting an unrelated replacement.
    /// Live polling can still handle rotation after the process is attached.
    pub(crate) fn needs_read(&self, path: &Path, checkpoint: Option<Position>) -> io::Result<bool> {
        let meta = match fs::symlink_metadata(path) {
            Ok(meta) => meta,
            Err(error) if unavailable(&error) => return Ok(false),
            Err(error) => return Err(error),
        };
        Ok(meta.is_file()
            && checkpoint.is_none_or(|position| position.matches(&meta))
            && meta.len() > self.offset)
    }

    #[cfg(test)]
    fn read<B>(
        &mut self,
        path: &Path,
        budget: u64,
        line_limit: usize,
        deadline: Option<Instant>,
        visit: impl FnMut(LineEvent<'_>) -> ControlFlow<B>,
    ) -> Batch<B> {
        let file = match super::checked_transcript(path) {
            Ok(file) => file,
            Err(error) => {
                return Batch {
                    failed: !unavailable(&error),
                    ..Batch::default()
                };
            }
        };
        self.read_file(&file, budget, line_limit, deadline, visit)
    }

    /// Read the exact descriptor whose identity the caller already verified.
    pub(crate) fn read_file<B>(
        &mut self,
        mut file: &fs::File,
        budget: u64,
        line_limit: usize,
        deadline: Option<Instant>,
        mut visit: impl FnMut(LineEvent<'_>) -> ControlFlow<B>,
    ) -> Batch<B> {
        let Ok(metadata) = file.metadata() else {
            return Batch {
                failed: true,
                ..Batch::default()
            };
        };
        let identity = (metadata.dev(), metadata.ino());
        if self.identity != Some(identity) || metadata.len() < self.offset {
            let replaced = self.identity.is_some();
            *self = Self {
                identity: Some(identity),
                ..Self::default()
            };
            if replaced && let ControlFlow::Break(value) = visit(LineEvent::Reset) {
                return Batch {
                    result: Some(value),
                    ..Batch::default()
                };
            }
        }
        if file.seek(SeekFrom::Start(self.offset)).is_err() {
            return Batch {
                failed: true,
                ..Batch::default()
            };
        }
        let start = self.offset;
        let budget = budget.min(metadata.len().saturating_sub(start));
        let mut reader = BufReader::new(file.take(budget));
        let mut failed = false;
        let result = loop {
            if reader.buffer().is_empty() && deadline.is_some_and(|until| Instant::now() >= until) {
                break None;
            }
            let bytes = match reader.fill_buf() {
                Ok([]) => break None,
                Ok(bytes) => bytes,
                Err(error) if error.kind() == ErrorKind::Interrupted => continue,
                Err(_) => {
                    failed = true;
                    break None;
                }
            };
            let newline = find_byte(bytes, b'\n');
            let end = newline.unwrap_or(bytes.len());
            let mut result = ControlFlow::Continue(());
            if !self.skipping {
                if self.line.len() + end > line_limit {
                    self.line = Vec::new();
                    self.skipping = true;
                } else if newline.is_some() && self.line.is_empty() {
                    result = visit(LineEvent::Line(&bytes[..end]));
                } else {
                    self.line.extend_from_slice(&bytes[..end]);
                    if newline.is_some() {
                        result = visit(LineEvent::Line(&self.line));
                        self.line = Vec::new();
                    }
                }
            }
            if newline.is_some() && self.skipping {
                self.skipping = false;
                self.skipped += 1;
                result = visit(LineEvent::Skipped);
            }
            let consumed = end + usize::from(newline.is_some());
            reader.consume(consumed);
            self.offset += consumed as u64;
            if newline.is_some() {
                self.complete_offset = self.offset;
            }
            if let ControlFlow::Break(value) = result {
                break Some(value);
            }
        };
        Batch {
            consumed: self.offset - start,
            read: budget - reader.get_ref().limit(),
            more: !failed && self.offset < metadata.len(),
            failed,
            result,
        }
    }
}

pub(crate) fn unavailable(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        ErrorKind::NotFound | ErrorKind::NotADirectory | ErrorKind::InvalidData
    ) || error.raw_os_error() == Some(libc::ELOOP)
}

pub(super) fn find_byte(bytes: &[u8], byte: u8) -> Option<usize> {
    // SAFETY: memchr reads at most bytes.len() bytes from the live slice and
    // returns either null or a pointer within it.
    let found = unsafe { libc::memchr(bytes.as_ptr().cast(), byte.into(), bytes.len()) };
    (!found.is_null()).then(|| found as usize - bytes.as_ptr() as usize)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, io::Write};

    #[test]
    fn follows_complete_lines_with_budget_and_discards_oversize_across_reads() {
        let dir = tempfile::tempdir_in("/tmp").unwrap();
        let path = dir.path().join("transcript");
        fs::write(&path, b"ab\nlong line\nok\npa").unwrap();
        let mut lines = Lines::default();
        let mut seen = Vec::new();
        let mut read = |lines: &mut Lines, budget| {
            lines
                .read::<()>(&path, budget, 4, None, |event| {
                    match event {
                        LineEvent::Line(line) => seen.push(line.to_vec()),
                        LineEvent::Reset => panic!("unexpected replacement"),
                        LineEvent::Skipped => seen.push(b"skipped".to_vec()),
                    }
                    ControlFlow::Continue(())
                })
                .read
        };
        assert_eq!(read(&mut lines, 1), 1);
        assert_eq!(read(&mut lines, 6), 6);
        assert_eq!(read(&mut lines, 2), 2);
        assert_eq!(lines.skipped, 0);
        assert_eq!(read(&mut lines, 100), 9);
        assert_eq!(lines.skipped, 1);
        fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(b"rt\n")
            .unwrap();
        assert_eq!(read(&mut lines, 100), 3);
        assert_eq!(seen, [b"ab".as_slice(), b"skipped", b"ok", b"part"]);
    }

    #[test]
    fn resets_on_replacement_and_truncation_and_preserves_position_while_missing() {
        let dir = tempfile::tempdir_in("/tmp").unwrap();
        let path = dir.path().join("transcript");
        let original = dir.path().join("original");
        fs::write(&path, b"one\npartial").unwrap();
        let mut lines = Lines::default();
        let mut seen = Vec::new();
        let mut read = || {
            lines
                .read::<()>(&path, 100, 32, None, |event| {
                    seen.push(match event {
                        LineEvent::Reset => None,
                        LineEvent::Skipped => panic!("unexpected oversized line"),
                        LineEvent::Line(line) => Some(line.to_vec()),
                    });
                    ControlFlow::Continue(())
                })
                .read
        };
        assert_eq!(read(), 11);
        fs::rename(&path, &original).unwrap();
        assert_eq!(read(), 0);
        fs::rename(&original, &path).unwrap();
        assert_eq!(read(), 0);
        fs::write(&path, b"two\n").unwrap();
        assert_eq!(read(), 4);
        fs::write(&original, b"three\n").unwrap();
        fs::rename(&original, &path).unwrap();
        assert_eq!(read(), 6);
        assert_eq!(
            seen,
            [
                Some(b"one".to_vec()),
                None,
                Some(b"two".to_vec()),
                None,
                Some(b"three".to_vec())
            ]
        );
    }
}

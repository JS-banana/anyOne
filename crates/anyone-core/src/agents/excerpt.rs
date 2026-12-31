//! Bounded, explicit reads of a single bound primary transcript.
//! Never derive Debug for the path, records or result bodies.

mod records;
#[cfg(test)]
mod tests;

use super::{AgentKind, MAX_TRANSCRIPT_LINE, agy_transcript, lines::Position, matches_recovery};
use anyoned::protocol::Uuid;
use std::{
    fs::{File, Metadata, OpenOptions},
    io::{self, BufRead, BufReader, Read},
    os::unix::fs::{FileExt, MetadataExt, OpenOptionsExt},
    path::{Component, Path, PathBuf},
};

const TAIL: usize = 2 * 1024 * 1024;
const MAX_TEXT: usize = 32 * 1024;
const MAX_TURNS: usize = 3;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Problem {
    Missing,
    Denied,
    Changed,
    Invalid,
    TooLong,
    Cancelled,
    Unavailable,
}

impl From<io::Error> for Problem {
    fn from(error: io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::NotFound => Self::Missing,
            io::ErrorKind::PermissionDenied => Self::Denied,
            _ if error.raw_os_error() == Some(libc::ELOOP) => Self::Changed,
            _ => Self::Unavailable,
        }
    }
}

pub struct Turn {
    pub time_ms: Option<i64>,
    pub prompt: String,
    pub reply: Option<String>,
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Source {
    pub kind: AgentKind,
    pub vendor: String,
    pub cwd: String,
    pub directory: PathBuf,
    pub path: PathBuf,
    pub position: Position,
    pub database: Option<(i64, Position)>,
}

#[derive(PartialEq, Eq)]
struct Stamp {
    position: Position,
    modified: (i64, i64),
    changed: (i64, i64),
}

impl Stamp {
    fn checked(meta: Metadata) -> Result<Self, Problem> {
        if !meta.is_file() || meta.nlink() != 1 {
            return Err(Problem::Changed);
        }
        // SAFETY: geteuid takes no pointers and has no preconditions.
        if meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o400 == 0 {
            return Err(Problem::Denied);
        }
        Ok(Self {
            position: Position {
                dev: meta.dev(),
                inode: meta.ino(),
                offset: meta.len(),
            },
            modified: (meta.mtime(), meta.mtime_nsec()),
            changed: (meta.ctime(), meta.ctime_nsec()),
        })
    }
}

fn open(path: &Path) -> Result<(File, Stamp), Problem> {
    // Reject redirects in intermediate components as well as the leaf.
    // A FIFO cannot stall the reader before its type is checked.
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW_ANY | libc::O_NONBLOCK)
        .open(path)?;
    let stamp = Stamp::checked(file.metadata()?)?;
    Ok((file, stamp))
}

impl Source {
    fn primary(&self) -> Result<&Path, Problem> {
        if !self.directory.is_absolute()
            || self
                .directory
                .components()
                .any(|part| matches!(part, Component::ParentDir))
            || !Path::new(&self.cwd).is_absolute()
            || self
                .vendor
                .as_bytes()
                .try_into()
                .ok()
                .and_then(Uuid::new)
                .is_none()
        {
            return Err(Problem::Invalid);
        }
        let relative = self
            .path
            .strip_prefix(&self.directory)
            .map_err(|_| Problem::Invalid)?;
        if relative
            .components()
            .any(|part| !matches!(part, Component::Normal(_)))
        {
            return Err(Problem::Invalid);
        }
        let primary = match self.kind {
            AgentKind::Claude => {
                relative.starts_with("projects") && relative.components().count() == 3
            }
            AgentKind::Codex | AgentKind::Pi => relative.starts_with("sessions"),
            AgentKind::Agy => {
                agy_transcript(&self.directory, &self.vendor).as_ref() == Some(&self.path)
            }
            AgentKind::Shell => false,
        };
        primary
            .then_some(self.path.as_path())
            .ok_or(Problem::Invalid)
    }

    pub(crate) fn read(
        &self,
        cancelled: impl Fn() -> bool,
        mut watch: impl FnMut(File) -> Result<(), Problem>,
    ) -> Result<Vec<Turn>, Problem> {
        let check = || {
            if cancelled() {
                Err(Problem::Cancelled)
            } else {
                Ok(())
            }
        };
        check()?;
        // Start from the configured spelling. Resolving a vendor-directory
        // symlink up front would leave that redirect outside the watch.
        let directory = &self.directory;
        let path = self.primary()?;
        // An ancestor rename or a revoked directory permission also
        // invalidates a view. Directory watches never enumerate children.
        for (depth, parent) in path.ancestors().skip(1).enumerate() {
            check()?;
            if depth >= 32 {
                return Err(Problem::Invalid);
            }
            watch(
                OpenOptions::new()
                    .read(true)
                    .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW_ANY | libc::O_EVTONLY)
                    .open(parent)?,
            )?;
        }
        let (file, before) = open(path)?;
        if !self.position.matches(&file.metadata()?) {
            return Err(Problem::Changed);
        }
        watch(file.try_clone()?)?;
        let database = if self.kind == AgentKind::Agy {
            let path = directory
                .join("conversations")
                .join(format!("{}.db", self.vendor));
            let (run, expected) = self.database.ok_or(Problem::Invalid)?;
            watch(
                OpenOptions::new()
                    .read(true)
                    .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW_ANY | libc::O_EVTONLY)
                    .open(directory.join("conversations"))?,
            )?;
            let (db, stamp) = open(&path)?;
            let created = file
                .metadata()?
                .created()?
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(|_| Problem::Invalid)?
                .as_micros();
            if !expected.matches(&db.metadata()?)
                || created < u128::try_from(run).map_err(|_| Problem::Invalid)?
            {
                return Err(Problem::Changed);
            }
            watch(db)?;
            if stamp.position.offset == 0 {
                return Err(Problem::Invalid);
            }
            Some((path, stamp.position))
        } else {
            None
        };
        check()?;
        let length = before.position.offset;
        if length == 0 {
            return Ok(Vec::new());
        }
        // Use the same descriptor for identity and tail. Never infer a new
        // file by recency, or fall back to a secondary transcript.
        let mut header = Vec::new();
        BufReader::new((&file).take((MAX_TRANSCRIPT_LINE + 1) as u64))
            .read_until(b'\n', &mut header)?;
        if !header.ends_with(b"\n") {
            return Err(if header.len() > MAX_TRANSCRIPT_LINE {
                Problem::TooLong
            } else {
                Problem::Invalid
            });
        }
        if !matches_recovery(self.kind, path, header.as_slice(), &self.vendor, &self.cwd) {
            return Err(Problem::Invalid);
        }
        records::header(self, &header)?;
        let offset = length.saturating_sub(TAIL as u64);
        let mut bytes = vec![0u8; (length - offset) as usize];
        for (index, chunk) in bytes.chunks_mut(64 * 1024).enumerate() {
            check()?;
            file.read_exact_at(chunk, offset + (index * 64 * 1024) as u64)?;
        }
        let tail = if offset > 0 {
            let first = bytes
                .iter()
                .position(|b| *b == b'\n')
                .ok_or(Problem::TooLong)?;
            &bytes[first + 1..]
        } else {
            &bytes[..]
        };
        let result = records::read(self, tail, offset > 0, check)?;
        check()?;
        if Stamp::checked(file.metadata()?)? != before || open(path)?.1 != before {
            return Err(Problem::Changed);
        }
        if let Some((database, original)) = database
            && !original.matches(&open(&database)?.0.metadata()?)
        {
            return Err(Problem::Changed);
        }
        check()?;
        Ok(result)
    }
}

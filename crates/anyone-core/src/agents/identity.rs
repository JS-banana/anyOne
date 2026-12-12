use super::{
    AgentKind, DataDirectories, MAX_TRANSCRIPT_LINE, agy_transcript, is_file_component,
    open_transcript,
};
use crate::{observe, store::Session};
use anyoned::protocol::Uuid;
use serde_json::Value;
use std::collections::HashMap;
use std::fs::{self, DirEntry};
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

#[derive(Debug, Eq, PartialEq)]
pub struct VendorSession {
    pub id: String,
    /// Claude/pi know their ID before a unique transcript path becomes available.
    pub transcript_path: Option<PathBuf>,
}

/// Observe one session's root process once. Call on a background thread with
/// the PID of the current launch; a PID alone is not a process fingerprint.
pub fn probe_vendor_session(
    session: &Session,
    pid: i32,
    dirs: &DataDirectories,
) -> io::Result<Option<VendorSession>> {
    let Some(directory) =
        AgentKind::parse(&session.agent_kind).and_then(|kind| dirs.for_kind(kind))
    else {
        return Ok(None);
    };
    probe_vendor_in_directory(session, pid, directory)
}

pub(crate) fn probe_vendor_in_directory(
    session: &Session,
    pid: i32,
    directory: &Path,
) -> io::Result<Option<VendorSession>> {
    let found = match AgentKind::parse(&session.agent_kind) {
        Some(AgentKind::Claude | AgentKind::Pi) => {
            return Ok(scan_vendor_in_directory(session, directory, |_| true));
        }
        Some(kind @ (AgentKind::Codex | AgentKind::Agy)) => {
            let root = match kind {
                AgentKind::Codex => search_root(directory, "sessions"),
                _ => search_root(directory, "conversations"),
            };
            let Some(root) = root else { return Ok(None) };
            let Some(mut paths) = observe::open_files(pid)? else {
                return Ok(None);
            };
            // The same file may be held by multiple descriptors.
            paths.sort_unstable();
            paths.dedup();
            only_one(paths.into_iter().filter_map(|path| match kind {
                AgentKind::Codex if path.starts_with(&root) => codex_binding(path, None),
                AgentKind::Agy if path.parent() == Some(root.as_path()) => {
                    agy_binding(&path, directory).filter(|_| {
                        fs::symlink_metadata(&path).is_ok_and(|metadata| metadata.is_file())
                    })
                }
                _ => None,
            }))
        }
        _ => None,
    };
    Ok(found)
}

/// Scan once, without a PID, on a background thread. For codex and agy this
/// is the exit-time fallback; for Claude/pi it also resolves a known UUID.
pub fn scan_vendor_session(session: &Session, dirs: &DataDirectories) -> Option<VendorSession> {
    let directory = dirs.for_kind(AgentKind::parse(&session.agent_kind)?)?;
    scan_vendor_in_directory(session, directory, |_| true)
}

pub(crate) fn scan_vendor_in_directory(
    session: &Session,
    directory: &Path,
    unclaimed: impl Fn(&VendorSession) -> bool,
) -> Option<VendorSession> {
    let kind = AgentKind::parse(&session.agent_kind)?;
    match kind {
        AgentKind::Claude | AgentKind::Pi => {
            let id = session.vendor_session_id.as_deref().unwrap_or(&session.id);
            if !is_file_component(id) {
                return None;
            }
            Some(VendorSession {
                id: id.into(),
                transcript_path: find_uuid_transcript(kind, id, directory).ok().flatten(),
            })
        }
        AgentKind::Codex | AgentKind::Agy => {
            let launch = Duration::from_micros(session.dispatched_at?.try_into().ok()?);
            let created = UNIX_EPOCH.checked_add(launch)?;
            match kind {
                AgentKind::Codex => {
                    let root = search_root(directory, "sessions")?;
                    scan_unique(&root, true, |entry| {
                        (entry.metadata().ok()?.created().ok()? >= created)
                            .then(|| codex_binding(entry.path(), Some(&session.cwd)))?
                            .filter(&unclaimed)
                    })
                }
                _ => {
                    let root = search_root(directory, "conversations")?;
                    scan_unique(&root, false, |entry| {
                        if entry.metadata().ok()?.created().ok()? < created {
                            return None;
                        }
                        let binding = agy_binding(&entry.path(), directory)?;
                        cwd_matches(
                            &transcript_header(binding.transcript_path.as_deref()?)?["cwd"],
                            &session.cwd,
                        )
                        .then_some(binding)
                        .filter(&unclaimed)
                    })
                }
            }
        }
        AgentKind::Shell => None,
    }
}

fn only_one<T>(mut matches: impl Iterator<Item = T>) -> Option<T> {
    let first = matches.next()?;
    matches.next().is_none().then_some(first)
}

pub(super) fn find_uuid_transcript(
    kind: AgentKind,
    id: &str,
    directory: &Path,
) -> io::Result<Option<PathBuf>> {
    let claude = kind == AgentKind::Claude;
    let Some(root) = transcript_lookup_root(id, directory, claude)? else {
        return Ok(None);
    };
    let suffix = transcript_suffix(id, claude);
    let mut found = None;
    visit_transcript_paths(&root, claude, |path| {
        match_transcript(&path, &suffix, claude, &mut found)
    })?;
    Ok(found)
}

#[derive(Default)]
pub(crate) struct TranscriptLookup {
    roots: HashMap<PathBuf, io::Result<Vec<PathBuf>>>,
    #[cfg(test)]
    pub(super) traversals: usize,
}

impl TranscriptLookup {
    pub(super) fn find(
        &mut self,
        kind: AgentKind,
        id: &str,
        directory: &Path,
    ) -> io::Result<Option<PathBuf>> {
        let claude = kind == AgentKind::Claude;
        let Some(root) = transcript_lookup_root(id, directory, claude)? else {
            return Ok(None);
        };
        let paths = self.roots.entry(root).or_insert_with_key(|root| {
            #[cfg(test)]
            {
                self.traversals += 1;
            }
            let mut paths = Vec::new();
            visit_transcript_paths(root, claude, |path| {
                paths.push(path);
                Ok(())
            })?;
            Ok(paths)
        });
        let paths = match paths {
            Ok(paths) => paths,
            Err(error) => return Err(error.kind().into()),
        };
        let suffix = transcript_suffix(id, claude);
        let mut found = None;
        for entry in paths {
            match_transcript(entry, &suffix, claude, &mut found)?;
        }
        Ok(found)
    }
}

fn transcript_lookup_root(id: &str, directory: &Path, claude: bool) -> io::Result<Option<PathBuf>> {
    if !is_file_component(id) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    match directory.canonicalize() {
        Ok(home) => Ok(Some(home.join(if claude {
            "projects"
        } else {
            "sessions"
        }))),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn transcript_suffix(id: &str, claude: bool) -> String {
    if claude {
        format!("{id}.jsonl")
    } else {
        format!("_{id}.jsonl")
    }
}

fn match_transcript(
    entry: &Path,
    suffix: &str,
    claude: bool,
    found: &mut Option<PathBuf>,
) -> io::Result<()> {
    let path = if claude {
        let path = entry.join(suffix);
        match fs::symlink_metadata(&path) {
            Ok(_) => path,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
        }
    } else if entry
        .file_name()
        .is_some_and(|name| name.as_encoded_bytes().ends_with(suffix.as_bytes()))
    {
        entry.to_owned()
    } else {
        return Ok(());
    };
    if found.replace(path).is_some() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(())
}

fn visit_transcript_paths(
    root: &Path,
    claude: bool,
    mut visit: impl FnMut(PathBuf) -> io::Result<()>,
) -> io::Result<()> {
    let projects = match fs::symlink_metadata(root).and_then(|metadata| {
        if !metadata.is_dir() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        fs::read_dir(root)
    }) {
        Ok(projects) => projects,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    for project in projects {
        let project = project?;
        if !project.file_type()?.is_dir() {
            continue;
        }
        if claude {
            // Claude names transcripts by exact ID, so keep one list of
            // project directories and stat only the requested filenames.
            visit(project.path())?;
        } else {
            for entry in fs::read_dir(project.path())? {
                visit(entry?.path())?;
            }
        }
    }
    Ok(())
}

// libproc reports real paths (including /private/tmp for /tmp). Canonicalize
// the configured home, without following symlinks found during scans below it.
fn search_root(home: &Path, child: &str) -> Option<PathBuf> {
    let root = home.canonicalize().ok()?.join(child);
    fs::symlink_metadata(&root).ok()?.is_dir().then_some(root)
}

fn scan_unique(
    root: &Path,
    recurse: bool,
    mut candidate: impl FnMut(DirEntry) -> Option<VendorSession>,
) -> Option<VendorSession> {
    let mut found = None;
    let mut dirs = vec![fs::read_dir(root).ok()?];
    while let Some(dir) = dirs.last_mut() {
        let Some(entry) = dir.next() else {
            dirs.pop();
            continue;
        };
        let entry = entry.ok()?;
        let kind = entry.file_type().ok()?;
        if recurse && kind.is_dir() {
            dirs.push(fs::read_dir(entry.path()).ok()?);
        } else if kind.is_file()
            && let Some(binding) = candidate(entry)
            && found.replace(binding).is_some()
        {
            return None;
        }
    }
    found
}

fn transcript_header(path: &Path) -> Option<Value> {
    let mut line = Vec::new();
    BufReader::new(open_transcript(path)?.take((MAX_TRANSCRIPT_LINE + 1) as u64))
        .read_until(b'\n', &mut line)
        .ok()?;
    if line.strip_suffix(b"\n").unwrap_or(&line).len() > MAX_TRANSCRIPT_LINE {
        return None;
    }
    serde_json::from_slice(&line).ok()
}

fn cwd_matches(record: &Value, cwd: &str) -> bool {
    let Some(record) = record.as_str() else {
        return false;
    };
    same_cwd(record, cwd)
}

pub(crate) fn same_cwd(record: &str, cwd: &str) -> bool {
    Path::new(record).is_absolute()
        && (record == cwd
            || std::fs::canonicalize(record)
                .is_ok_and(|path| std::fs::canonicalize(cwd).is_ok_and(|cwd| path == cwd)))
}

pub(crate) fn rollout_id(path: &Path) -> Option<&str> {
    // Rollout IDs are UUIDs, not just the portion after the last hyphen.
    let name = path.file_name()?.to_str()?.strip_suffix(".jsonl")?;
    let (prefix, id) = name.split_at_checked(name.len().checked_sub(36)?)?;
    let timestamp = prefix.strip_prefix("rollout-")?.strip_suffix('-')?;
    if timestamp.is_empty() || Uuid::new(id.as_bytes().try_into().ok()?).is_none() {
        return None;
    }
    Some(id)
}

fn codex_binding(path: PathBuf, cwd: Option<&str>) -> Option<VendorSession> {
    let id = rollout_id(&path)?;
    let meta = transcript_header(&path)?;
    if meta["type"].as_str()? != "session_meta"
        || meta["payload"]["id"].as_str()? != id
        || cwd.is_some_and(|cwd| !cwd_matches(&meta["payload"]["cwd"], cwd))
    {
        return None;
    }
    Some(VendorSession {
        id: id.into(),
        transcript_path: Some(path),
    })
}

fn agy_binding(path: &Path, directory: &Path) -> Option<VendorSession> {
    let id = path.file_name()?.to_str()?.strip_suffix(".db")?;
    let transcript_path = agy_transcript(directory, id)?;
    Some(VendorSession {
        id: id.into(),
        transcript_path: Some(transcript_path),
    })
}

//! Bind one local Codex invocation while its own process still has the
//! rollout open. Remember only file identity and a cursor, never the prompt.
use super::{Call, Fingerprint, Observer, OutputFile, SCAN_INTERVAL, Uuid};
use crate::{
    agents::{self, lines::Position, usage::iso_timestamp},
    observe::{
        self,
        processes::{CodexRun, RolloutHint, writable_rollouts},
    },
    state::transcripts,
};
use serde_json::Value;
use std::{
    collections::HashSet,
    fs::{self, File},
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    os::unix::fs::MetadataExt,
    path::Path,
    time::Instant,
};

const HEADER: u64 = 128 * 1024;
const SEARCH: u64 = 256 * 1024;
const ATTEMPTS: u8 = 10;

pub(super) struct Turn {
    pub file: OutputFile,
    pub thread: Uuid,
    pub id: Uuid,
    pub start: Position,
}

#[derive(Default)]
pub(super) enum Link {
    #[default]
    Unavailable,
    Seeking(Box<Probe>),
    Bound(Turn),
    Conflict(Option<Uuid>),
}

pub(super) struct Probe {
    hint: RolloutHint,
    due: Instant,
    remaining: u8,
    cursor: Option<(Position, Uuid)>,
}

impl Link {
    pub fn new(hint: Option<RolloutHint>, now: Instant) -> Self {
        match hint {
            Some(hint) => Self::Seeking(Box::new(Probe {
                hint,
                due: now,
                remaining: ATTEMPTS,
                cursor: None,
            })),
            None => Self::Unavailable,
        }
    }

    fn claimed_thread(&self) -> Option<Uuid> {
        match self {
            Self::Conflict(thread) => *thread,
            Self::Bound(turn) => Some(turn.thread),
            Self::Seeking(search) => match search.hint.run {
                CodexRun::Resume(id) => Some(id),
                CodexRun::New => search.cursor.map(|(_, id)| id),
            },
            _ => None,
        }
    }

    fn identity(&self) -> Option<(u64, u64)> {
        let pos = match self {
            Self::Bound(turn) => turn.start,
            Self::Seeking(search) => search.cursor?.0,
            _ => return None,
        };
        Some((pos.dev, pos.inode))
    }
}

pub(super) fn uuid(value: &Value) -> Option<Uuid> {
    Uuid::new(value.as_str()?.as_bytes().try_into().ok()?)
}

pub(super) fn checked_file(vnode: &OutputFile) -> Option<File> {
    let meta = fs::symlink_metadata(&vnode.path).ok()?;
    if !meta.is_file() || meta.dev() != vnode.device || meta.ino() != vnode.inode {
        return None;
    }
    let file = agents::checked_transcript(&vnode.path).ok()?;
    let meta = file.metadata().ok()?;
    // SAFETY: geteuid needs no arguments or memory access.
    let uid = unsafe { libc::geteuid() };
    (meta.uid() == uid
        && meta.nlink() == 1
        && meta.dev() == vnode.device
        && meta.ino() == vnode.inode
        && meta.len() >= vnode.len)
        .then_some(file)
}

impl Probe {
    /// None means invalid or ambiguous. An incomplete but plausible candidate
    /// can be sampled again, starting at the last whole line.
    fn locate(
        &mut self,
        process: Fingerprint,
        cwd: &Path,
        now_ms: i64,
        round: &mut transcripts::ReadRound,
    ) -> Option<Link> {
        let Ok(root) = self.hint.sessions.canonicalize() else {
            return Some(Link::Unavailable);
        };
        if !process.is_current() {
            return None;
        }
        if observe::executable(process.pid).ok()??.file_name()? != "codex" {
            return Some(Link::Unavailable);
        }
        let mut opened = match writable_rollouts(process.pid, &root, round.deadline) {
            Ok(files) => files?,
            Err(error) if error.kind() == std::io::ErrorKind::TimedOut => {
                return Some(Link::Unavailable);
            }
            Err(_) => return None,
        };
        if opened.is_empty() {
            return Some(Link::Unavailable);
        }
        if opened.len() != 1 {
            return None;
        }
        let (file, offset) = opened.pop()?;
        // Do not claim a previous turn from a newly opened resume descriptor,
        // or bytes that arrived after the last confirmed write by this PID.
        if file.len == 0 || u64::try_from(offset).ok() != Some(file.len) {
            return Some(Link::Unavailable);
        }
        // Reserve the worst case, including the header's buffered read. The
        // opened timeline and the parent sessions share this same allowance.
        let path = file.path.to_str()?;
        if round.full() || round.limit(path) < HEADER + SEARCH {
            return Some(Link::Unavailable);
        }
        round.consume(path, HEADER + SEARCH);
        let result = self.inspect(file, process.started_at, cwd, now_ms)?;
        process.is_current().then_some(result)
    }

    fn inspect(
        &mut self,
        file: OutputFile,
        started_us: i64,
        cwd: &Path,
        now_ms: i64,
    ) -> Option<Link> {
        let thread_id = agents::rollout_id(&file.path)?;
        let thread = Uuid::new(thread_id.as_bytes().try_into().ok()?)?;
        if matches!(self.hint.run, CodexRun::Resume(expected) if expected != thread) {
            return None;
        }
        let mut input = checked_file(&file)?;
        let len = file.len;
        let mut skip_partial = false;
        let mut offset = if let Some((cursor, expected)) = self.cursor {
            if expected != thread
                || (cursor.dev, cursor.inode) != (file.device, file.inode)
                || len < cursor.offset
                || len - cursor.offset > SEARCH
            {
                return None;
            }
            cursor.offset
        } else {
            let mut header = Vec::new();
            BufReader::new((&mut input).take(HEADER.min(len)))
                .read_until(b'\n', &mut header)
                .ok()?;
            if !header.ends_with(b"\n") {
                return (len < HEADER).then_some(Link::Unavailable);
            }
            let meta: Value = serde_json::from_slice(&header).ok()?;
            let payload = &meta["payload"];
            if meta["type"] != "session_meta"
                || payload["id"] != thread_id
                || payload["source"] != "exec"
                || !agents::same_cwd(payload["cwd"].as_str()?, cwd.to_str()?)
            {
                return None;
            }
            if self.hint.run == CodexRun::New
                && iso_timestamp(meta["timestamp"].as_str()?)? < started_us / 1000
            {
                return None;
            }
            let after_header = header.len() as u64;
            skip_partial = len.saturating_sub(after_header) > SEARCH;
            after_header.max(len.saturating_sub(SEARCH))
        };
        let mut bytes = vec![0; usize::try_from(len.checked_sub(offset)?).ok()?];
        input.seek(SeekFrom::Start(offset)).ok()?;
        input.read_exact(&mut bytes).ok()?;
        let mut found = None;
        for line in bytes.split_inclusive(|&b| b == b'\n') {
            if !line.ends_with(b"\n") {
                break;
            }
            offset += line.len() as u64;
            if std::mem::take(&mut skip_partial)
                || !std::str::from_utf8(line).ok()?.contains("\"task_started\"")
            {
                continue;
            }
            let record: Value = serde_json::from_slice(line).ok()?;
            let event = &record["payload"];
            if record["type"] != "event_msg" || event["type"] != "task_started" {
                continue;
            }
            let time = iso_timestamp(record["timestamp"].as_str()?)?;
            if time.saturating_mul(1000) < started_us {
                continue;
            }
            let id = uuid(&event["turn_id"])?;
            if time > now_ms || found.replace((id, offset)).is_some() {
                return None;
            }
        }
        let cursor = Position {
            dev: file.device,
            inode: file.inode,
            offset,
        };
        self.cursor = Some((cursor, thread));
        Some(match found {
            Some((id, offset)) => Link::Bound(Turn {
                file,
                thread,
                id,
                start: Position { offset, ..cursor },
            }),
            None => Link::Unavailable,
        })
    }
}

impl Call {
    fn probe_turn(&mut self, now: Instant, wall_ms: i64, round: &mut transcripts::ReadRound) {
        let Link::Seeking(probe) = &mut self.rollout else {
            return;
        };
        probe.remaining -= 1;
        probe.due = now + SCAN_INTERVAL;
        let result = self
            .details
            .cwd
            .as_deref()
            .and_then(|cwd| probe.locate(self.process, cwd, wall_ms, round));
        self.rollout = match result {
            Some(Link::Unavailable) if probe.remaining > 0 => return,
            Some(link) => link,
            None => Link::Conflict(self.rollout.claimed_thread()),
        };
    }
}

impl Observer {
    pub(super) fn probe_turns(
        &mut self,
        now: Instant,
        wall_ms: i64,
        owned: &HashSet<Uuid>,
        round: &mut transcripts::ReadRound,
    ) {
        let mut attempts = 4;
        let n = self.calls.len();
        for _ in 0..n {
            if attempts == 0 || round.full() {
                break;
            }
            self.next_probe %= n;
            let call = &mut self.calls[self.next_probe];
            self.next_probe += 1;
            if call.ended.is_none()
                && call.tracking.confirmed()
                && matches!(&call.rollout, Link::Seeking(probe) if probe.due <= now)
            {
                attempts -= 1;
                call.probe_turn(now, wall_ms, round);
            }
        }

        self.reject_conflicts(owned);
    }

    fn reject_conflicts(&mut self, owned: &HashSet<Uuid>) {
        let mut writers = HashSet::new();
        let mut shared = HashSet::new();
        let mut active = HashSet::new();
        let mut conflicts = HashSet::new();
        for call in self.calls.iter().filter(|call| call.ended.is_none()) {
            if let Some(thread) = call.rollout.claimed_thread()
                && !writers.insert(thread)
            {
                shared.insert(thread);
            }
            if let Some(file) = call.rollout.identity()
                && !active.insert(file)
            {
                conflicts.insert(file);
            }
        }
        for call in &mut self.calls {
            let reserved = call.rollout.claimed_thread().is_some_and(|id| {
                owned.contains(&id) || (call.ended.is_none() && shared.contains(&id))
            });
            if reserved
                || (call.ended.is_none()
                    && call
                        .rollout
                        .identity()
                        .is_some_and(|id| conflicts.contains(&id)))
            {
                // A writer rejected for contention still owns its claim until
                // exit. Otherwise a third overlapping resume could be admitted.
                if !matches!(call.rollout, Link::Conflict(_)) {
                    call.rollout = Link::Conflict(call.rollout.claimed_thread());
                    if let Some(reader) = self.timeline.as_mut().filter(|r| r.id == call.id) {
                        reader.due = Some(Instant::now());
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;

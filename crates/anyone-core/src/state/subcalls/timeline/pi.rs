//! pi rewrites argv and doesn't keep its session transcript open. Only
//! interpret the JSON stream already redirected by the caller. A session ID
//! in that stream never authorizes opening a different file.
use super::{
    Content, Observer, TimelineKind, TimelineStatus, display_text, message, rollout, transcripts,
};
use crate::{
    agents::usage::iso_timestamp,
    observe::processes::{Fingerprint, OutputFile, pi_stdout},
};
use anyoned::protocol::Uuid;
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    fs::{File, Metadata},
    hash::{BuildHasher, RandomState},
    io::Read,
    os::unix::fs::{FileExt, MetadataExt},
    path::Path,
    time::{Duration, Instant},
};

const PREFIX: u64 = 64 * 1024;
const LIMIT: u64 = 256 * 1024;

#[derive(PartialEq)]
struct Seal {
    len: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}

impl From<Metadata> for Seal {
    fn from(m: Metadata) -> Self {
        Self {
            len: m.len(),
            modified: (m.mtime(), m.mtime_nsec()),
            changed: (m.ctime(), m.ctime_nsec()),
        }
    }
}

struct Anchor {
    file: OutputFile,
    session: Uuid,
    key: RandomState,
    prefix: u64,
    length: usize,
    seal: Option<Seal>,
}

// Check only a newly identified output descriptor. The process table and
// workspace snapshot retain their normal cadence. No new worker or CLI.
const INTERVAL: Duration = Duration::from_millis(100);
const WATCH: Duration = Duration::from_secs(30);
pub(in crate::state::subcalls) struct PiLog {
    file: OutputFile,
    next: Option<Instant>,
    expires: Instant,
    blocked: bool,
    ended: bool,
    anchor: Option<Anchor>,
    started_ms: i64,
    ended_ms: i64,
}

impl PiLog {
    pub(in crate::state::subcalls) fn start(
        process: Fingerprint,
        file: &OutputFile,
        now: Instant,
    ) -> Option<Self> {
        let file = pi_stdout(process, file)?;
        // Must see this process before its first write. A preexisting cursor
        // and FWASWRITTEN may have come from a different writer.
        (file.len == 0).then(|| Self::new(now, file, process.started_at / 1000))
    }

    fn new(now: Instant, file: OutputFile, started_ms: i64) -> Self {
        Self {
            file,
            next: Some(now + INTERVAL),
            expires: now + WATCH,
            blocked: false,
            ended: false,
            anchor: None,
            started_ms,
            ended_ms: 0,
        }
    }

    pub(in crate::state::subcalls) fn deadline(&self) -> Option<Instant> {
        self.next
    }

    pub(in crate::state::subcalls) fn available(&self) -> bool {
        self.ended && !self.blocked && self.anchor.as_ref().is_some_and(|a| a.seal.is_some())
    }

    pub(super) fn revoke(&mut self) -> bool {
        let changed = self.available();
        self.reject();
        changed
    }

    fn reject(&mut self) {
        // Keep the session claim until exit, even after a conflict.
        self.next = None;
        self.blocked = true;
    }

    fn probe(
        &mut self,
        process: Fingerprint,
        cwd: &Path,
        now: Instant,
        wall_ms: i64,
        round: &mut transcripts::ReadRound,
    ) {
        self.next = Some(now + INTERVAL);
        if now >= self.expires {
            self.reject();
            return;
        }
        let Some(file) = pi_stdout(process, &self.file) else {
            self.reject();
            return;
        };
        if file.len > LIMIT || file.len < self.file.len {
            self.reject();
            return;
        }
        if file.len == self.file.len || round.full() {
            return;
        }
        let Some(input) = rollout::checked_file(&file) else {
            self.reject();
            return;
        };
        let Some(path) = file.path.to_str() else {
            self.reject();
            return;
        };
        // Read the header once and otherwise only a small suffix on growth.
        // The complete file is pinned only after a terminal event, while
        // the live writer still owns the cursor at exactly this EOF.
        let Some(complete) = settled(&input, file.len, path, round) else {
            return;
        };
        if !complete && self.anchor.is_some() {
            self.file.len = file.len;
            return;
        }
        let n = if complete {
            file.len
        } else {
            file.len.min(PREFIX)
        };
        let Ok(bytes) = bounded(input, &file.path, n, round) else {
            return;
        };
        let Some(session) = live_header(&bytes, cwd, self.started_ms, wall_ms, round.deadline)
        else {
            if !round.full() {
                self.file.len = file.len;
            }
            return;
        };
        if let Some(a) = &self.anchor
            && (a.session != session
                || bytes
                    .get(..a.length)
                    .is_none_or(|p| a.key.hash_one(p) != a.prefix))
        {
            self.reject();
            return;
        }
        let seal = if complete {
            if completed(&bytes, self.started_ms, wall_ms, round.deadline).is_none() {
                if !round.full() {
                    self.reject();
                }
                return;
            }
            let Some(meta) = rollout::checked_file(&file).and_then(|f| f.metadata().ok()) else {
                self.reject();
                return;
            };
            if meta.len() != file.len {
                return;
            }
            Some(Seal::from(meta))
        } else {
            None
        };
        if !pi_stdout(process, &file).is_some_and(|f| f.len == file.len) {
            return;
        }
        self.file.len = file.len;
        let key = RandomState::new();
        self.anchor = Some(Anchor {
            file,
            session,
            prefix: key.hash_one(&bytes),
            length: bytes.len(),
            key,
            seal,
        });
        if complete {
            self.next = None;
        }
    }

    pub(in crate::state::subcalls) fn finish(
        &mut self,
        stdout: Option<&OutputFile>,
        process: Fingerprint,
        confirmed: bool,
        wall_ms: i64,
    ) {
        self.next = None;
        self.ended = true;
        self.ended_ms = wall_ms;
        let verified = self.anchor.as_ref().is_some_and(|a| {
            a.seal.is_some()
                && a.file.len == a.length as u64
                && stdout.is_some_and(|f| {
                    f.device == a.file.device && f.inode == a.file.inode && f.path == a.file.path
                })
                && rollout::checked_file(&a.file)
                    .and_then(|f| f.metadata().ok())
                    .map(Seal::from)
                    == a.seal
        });
        if !confirmed || process.is_current() || !verified {
            self.reject();
        }
    }

    pub(super) fn read(
        &self,
        round: &mut transcripts::ReadRound,
    ) -> Result<Content, TimelineStatus> {
        use TimelineStatus::{Replaced, Unavailable};
        if !self.available() {
            return Err(Unavailable);
        }
        let a = self.anchor.as_ref().ok_or(Unavailable)?;
        let seal = a.seal.as_ref().ok_or(Unavailable)?;
        let input = rollout::checked_file(&a.file).ok_or(Replaced)?;
        let unchanged = || input.metadata().ok().map(Seal::from).as_ref() == Some(seal);
        if !unchanged() {
            return Err(Replaced);
        }
        let bytes = bounded(
            input.try_clone().map_err(|_| Replaced)?,
            &a.file.path,
            seal.len,
            round,
        )?;
        if !unchanged()
            || bytes
                .get(..a.length)
                .is_none_or(|p| a.key.hash_one(p) != a.prefix)
        {
            return Err(Replaced);
        }
        let content = completed(&bytes, self.started_ms, self.ended_ms, round.deadline);
        if round.full() && content.is_none() {
            return Err(TimelineStatus::Waiting);
        }
        let content = content.ok_or(Unavailable)?;
        if !unchanged() {
            return Err(Replaced);
        }
        Ok(content)
    }
}

fn settled(
    input: &File,
    length: u64,
    path: &str,
    round: &mut transcripts::ReadRound,
) -> Option<bool> {
    let n = length.min(256);
    if round.limit(path) < n || round.full() {
        return None;
    }
    let mut tail = [0u8; 256];
    let bytes = &mut tail[..n as usize];
    round.consume(path, n);
    input.read_exact_at(bytes, length - n).ok()?;
    let Some(lines) = bytes.strip_suffix(b"\n") else {
        return Some(false);
    };
    let last = lines.rsplit(|b| *b == b'\n').next()?;
    Some(serde_json::from_slice::<Value>(last).is_ok_and(|r| r["type"] == "agent_settled"))
}

fn bounded(
    file: File,
    path: &Path,
    n: u64,
    round: &mut transcripts::ReadRound,
) -> Result<Vec<u8>, TimelineStatus> {
    let path = path.to_str().ok_or(TimelineStatus::Unavailable)?;
    if round.full() || round.limit(path) < n {
        return Err(TimelineStatus::Waiting);
    }
    let mut bytes = Vec::with_capacity(n as usize);
    let read = file.take(n).read_to_end(&mut bytes);
    round.consume(path, bytes.len() as u64);
    if read.ok() != Some(n as usize) {
        return Err(TimelineStatus::Replaced);
    }
    Ok(bytes)
}

impl Observer {
    pub(in crate::state::subcalls) fn pi_deadline(&self) -> Option<Instant> {
        self.calls
            .iter()
            .filter(|c| c.ended.is_none() && c.tracking.confirmed())
            .filter_map(|c| c.pi_log.as_ref()?.deadline())
            .min()
    }

    pub(in crate::state::subcalls) fn probe_pi(
        &mut self,
        now: Instant,
        wall_ms: i64,
        round: &mut transcripts::ReadRound,
    ) {
        for call in &mut self.calls {
            if call.ended.is_none()
                && call.tracking.confirmed()
                && let Some(log) = &mut call.pi_log
                && log.deadline().is_some_and(|t| t <= now)
            {
                if let Some(cwd) = call.details.cwd.as_deref() {
                    log.probe(call.process, cwd, now, wall_ms, round);
                } else {
                    log.reject();
                }
            }
        }
    }

    pub(in crate::state::subcalls) fn reject_shared_outputs(
        &mut self,
        owned: &HashSet<Uuid>,
    ) -> bool {
        if !self.calls.iter().any(|c| c.pi_log.is_some()) {
            return false;
        }
        let mut changed = false;
        let mut writers = HashMap::new();
        let mut sessions: HashMap<Uuid, Vec<_>> = HashMap::new();
        for call in &self.calls {
            for file in [call.stdout.as_ref(), call.stderr.as_ref()]
                .into_iter()
                .flatten()
            {
                *writers.entry((file.device, file.inode)).or_insert(0usize) += 1;
            }
            if let Some(a) = call.pi_log.as_ref().and_then(|p| p.anchor.as_ref()) {
                sessions
                    .entry(a.session)
                    .or_default()
                    .push(call.observed_span());
            }
        }
        for call in &mut self.calls {
            let (id, start, end) = call.observed_span();
            let Some(log) = &mut call.pi_log else {
                continue;
            };
            let shared = call
                .stdout
                .as_ref()
                .is_some_and(|f| writers[&(f.device, f.inode)] > 1);
            let conflict = log.anchor.as_ref().is_some_and(|a| {
                owned.contains(&a.session)
                    || sessions[&a.session]
                        .iter()
                        .any(|&(other, from, to)| id != other && start <= to && from <= end)
                    || call.stdout.as_ref().is_none_or(|f| {
                        f.inode != a.file.inode
                            || f.device != a.file.device
                            || f.path != a.file.path
                    })
            });
            if !log.blocked
                && (shared || conflict || (call.ended.is_none() && !self.extra.is_empty()))
            {
                changed |= log.revoke();
                if let Some(reader) = self.timeline.as_mut().filter(|r| r.id == call.id) {
                    reader.due = Some(Instant::now());
                }
            }
        }
        changed
    }
}

// A resumed session header may be old. Only the current user's completed
// message in the observed write prefix can anchor this invocation.
fn live_header(bytes: &[u8], cwd: &Path, start: i64, now: i64, deadline: Instant) -> Option<Uuid> {
    let mut rows = bytes.split_inclusive(|b| *b == b'\n').map(|line| {
        (Instant::now() < deadline && line.ends_with(b"\n"))
            .then(|| serde_json::from_slice::<Value>(line).ok())
            .flatten()
    });
    let header = rows.next()??;
    if header["type"] != "session"
        || header["version"] != 3
        || header["cwd"].as_str()? != cwd.to_str()?
        || iso_timestamp(header["timestamp"].as_str()?)? > now
    {
        return None;
    }
    let session = rollout::uuid(&header["id"])?;
    if rows.next()??["type"] != "agent_start" || rows.next()??["type"] != "turn_start" {
        return None;
    }
    for row in rows {
        let row = row?;
        match row["type"].as_str()? {
            "message_start" => (),
            "message_end" if row["message"]["role"] == "system" => (),
            "message_end" if row["message"]["role"] == "user" => {
                let at = row["message"]["timestamp"].as_i64()?;
                return (start..=now).contains(&at).then_some(session);
            }
            _ => return None,
        }
    }
    None
}

// Only a single settled batch whose final messages agree with every
// message_end may reach the existing, bounded timeline UI.
fn completed(bytes: &[u8], start: i64, end: i64, deadline: Instant) -> Option<Content> {
    let mut messages = Vec::new();
    let mut finished = false;
    let mut settled = false;
    if !bytes.ends_with(b"\n") {
        return None;
    }
    for (i, line) in bytes.split_inclusive(|b| *b == b'\n').enumerate() {
        if i >= 4096 || settled || Instant::now() >= deadline {
            return None;
        }
        let mut row: Value = serde_json::from_slice(line).ok()?;
        match row["type"].as_str()? {
            "session" if i == 0 => (),
            "agent_start" if i == 1 => (),
            "agent_settled" if finished && row["aborted"] == false => settled = true,
            _ if finished => return None,
            "message_end" => messages.push(row["message"].take()),
            "agent_end"
                if row["willRetry"] == false && row["messages"].as_array()? == &messages =>
            {
                finished = true
            }
            "turn_start"
            | "turn_end"
            | "message_start"
            | "message_update"
            | "tool_execution_start"
            | "tool_execution_update"
            | "tool_execution_end" => (),
            _ => return None,
        }
    }
    if !settled {
        return None;
    }
    public_messages(&messages, start, end, deadline)
}

fn public_messages(messages: &[Value], start: i64, end: i64, deadline: Instant) -> Option<Content> {
    let mut result = Content::default();
    let mut total = Some(0u64);
    let mut tools = HashMap::new();
    let mut replies = HashSet::new();
    let mut final_reply = false;
    for m in messages {
        if final_reply || Instant::now() >= deadline {
            return None;
        }
        let role = m["role"].as_str()?;
        if role == "system" && !result.task {
            continue;
        }
        if !(start..=end).contains(&m["timestamp"].as_i64()?) {
            return None;
        }
        match role {
            "user" if !result.task => {
                let task = message(m);
                if task.trim().is_empty() {
                    return None;
                }
                result.task = true;
                result.push(TimelineKind::Task, &task, None, None);
            }
            "assistant" if result.task && tools.is_empty() => {
                if let Some(id) = m["responseId"].as_str()
                    && !replies.insert(id)
                {
                    return None;
                }
                total = total.and_then(|sum| sum.checked_add(m["usage"]["totalTokens"].as_u64()?));
                result.model = m["model"].as_str().map(|s| display_text(s, 128));
                result.effort = m["thinkingLevel"].as_str().map(|s| display_text(s, 32));
                let text = message(m);
                match m["stopReason"].as_str()? {
                    "stop" if !text.trim().is_empty() => {
                        result.push(TimelineKind::Reply, &text, None, None);
                        final_reply = true;
                    }
                    "toolUse" => {
                        result.push(TimelineKind::Message, &text, None, None);
                        for t in m["content"]
                            .as_array()?
                            .iter()
                            .filter(|t| t["type"] == "toolCall")
                        {
                            if tools.insert(t["id"].as_str()?, t).is_some() {
                                return None;
                            }
                        }
                        if tools.is_empty() {
                            return None;
                        }
                    }
                    _ => return None,
                }
            }
            "toolResult" => {
                let tool = tools.remove(m["toolCallId"].as_str()?)?;
                let name = tool["name"].as_str()?;
                let args = &tool["arguments"];
                let (kind, description) = match name {
                    "bash" => (TimelineKind::Command, args["command"].as_str()?),
                    "read" | "write" | "edit" => (TimelineKind::Files, args["path"].as_str()?),
                    _ => (TimelineKind::Tool, name),
                };
                result.push(
                    kind,
                    description,
                    None,
                    m["isError"].as_bool().map(|err| !err),
                );
            }
            _ => return None,
        }
    }
    result.tokens = total;
    final_reply.then_some(result)
}

#[cfg(test)]
mod tests;

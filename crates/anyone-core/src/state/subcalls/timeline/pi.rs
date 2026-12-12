//! pi rewrites argv and doesn't keep its session transcript open. Only
//! interpret the JSON stream already redirected by the caller. A session ID
//! in that stream never authorizes opening a different file.
use super::{
    Content, Observer, SCAN_INTERVAL, TimelineKind, TimelineStatus, display_text, message, rollout,
    transcripts,
};
use crate::{
    agents::usage::iso_timestamp,
    observe::processes::{Fingerprint, OutputFile, written_stdout},
};
use anyoned::protocol::Uuid;
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    fs::{File, Metadata},
    hash::{BuildHasher, RandomState},
    io::Read,
    os::unix::fs::MetadataExt,
    path::Path,
    time::Instant,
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

pub(in crate::state::subcalls) struct PiLog {
    next: Instant,
    attempts: u8,
    inspected: u64,
    anchor: Option<Anchor>,
    started_ms: i64,
    ended_ms: i64,
}

impl PiLog {
    pub(in crate::state::subcalls) fn new(now: Instant) -> Self {
        Self {
            next: now,
            attempts: 8,
            inspected: 0,
            anchor: None,
            started_ms: 0,
            ended_ms: 0,
        }
    }

    pub(in crate::state::subcalls) fn due(&self, now: Instant) -> bool {
        self.anchor.is_none() && self.attempts > 0 && now >= self.next
    }

    pub(in crate::state::subcalls) fn available(&self) -> bool {
        self.anchor.as_ref().is_some_and(|a| a.seal.is_some())
    }

    pub(in crate::state::subcalls) fn probe(
        &mut self,
        process: Fingerprint,
        cwd: Option<&Path>,
        stdout: Option<&OutputFile>,
        now: Instant,
        wall_ms: i64,
        round: &mut transcripts::ReadRound,
    ) {
        self.next = now + SCAN_INTERVAL;
        self.attempts = self.attempts.saturating_sub(1);
        let (Some(file), Some(cwd)) = (stdout, cwd) else {
            return;
        };
        let n = file.len.min(PREFIX);
        if n <= self.inspected || file.len > LIMIT || !written_stdout(process, file) {
            return;
        }
        let Some(input) = rollout::checked_file(file) else {
            return;
        };
        let Ok(bytes) = bounded(input, &file.path, n, round) else {
            return;
        };
        if !written_stdout(process, file) {
            return;
        }
        self.inspected = n;
        let start = process.started_at / 1000;
        let Some(session) = live_header(&bytes, cwd, start, wall_ms) else {
            return;
        };
        let key = RandomState::new();
        self.started_ms = start;
        self.anchor = Some(Anchor {
            file: file.clone(),
            session,
            prefix: key.hash_one(&bytes),
            length: bytes.len(),
            key,
            seal: None,
        });
    }

    pub(in crate::state::subcalls) fn finish(
        &mut self,
        stdout: Option<&OutputFile>,
        process: Fingerprint,
        confirmed: bool,
        wall_ms: i64,
    ) {
        let Some(a) = self.anchor.as_mut() else {
            return;
        };
        a.seal = None;
        if !confirmed
            || process.is_current()
            || !stdout.is_some_and(|s| {
                s.device == a.file.device
                    && s.inode == a.file.inode
                    && s.path == a.file.path
                    && s.len >= a.file.len
            })
        {
            return;
        }
        let Some(input) = rollout::checked_file(&a.file) else {
            return;
        };
        let Ok(meta) = input.metadata() else {
            return;
        };
        if meta.len() > LIMIT {
            return;
        }
        a.seal = Some(meta.into());
        self.ended_ms = wall_ms;
    }

    pub(super) fn read(
        &self,
        round: &mut transcripts::ReadRound,
    ) -> Result<Content, TimelineStatus> {
        use TimelineStatus::{Replaced, Unavailable};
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
    pub(in crate::state::subcalls) fn reject_shared_outputs(&mut self, owned: &HashSet<Uuid>) {
        if !self.calls.iter().any(|c| c.pi_log.is_some()) {
            return;
        }
        let mut writers = HashMap::new();
        let mut sessions = HashMap::new();
        for call in &self.calls {
            for file in [call.stdout.as_ref(), call.stderr.as_ref()]
                .into_iter()
                .flatten()
            {
                *writers.entry((file.device, file.inode)).or_insert(0usize) += 1;
            }
            if call.ended.is_none()
                && let Some(a) = call.pi_log.as_ref().and_then(|p| p.anchor.as_ref())
            {
                *sessions.entry(a.session).or_insert(0usize) += 1;
            }
        }
        for call in &mut self.calls {
            let Some(log) = &call.pi_log else {
                continue;
            };
            let shared = call
                .stdout
                .as_ref()
                .is_some_and(|f| writers[&(f.device, f.inode)] > 1);
            let conflict = log.anchor.as_ref().is_some_and(|a| {
                owned.contains(&a.session)
                    || (call.ended.is_none() && sessions.get(&a.session).copied().unwrap_or(0) > 1)
                    || call.stdout.as_ref().is_none_or(|f| {
                        f.inode != a.file.inode || f.device != a.file.device || f.len < a.file.len
                    })
            });
            if shared || conflict || (call.ended.is_none() && !self.extra.is_empty()) {
                call.pi_log = None;
                if let Some(reader) = self.timeline.as_mut().filter(|r| r.id == call.id) {
                    reader.due = Some(Instant::now());
                }
            }
        }
    }
}

// A resumed session header may be old. Only the current user's completed
// message in the observed write prefix can anchor this invocation.
fn live_header(bytes: &[u8], cwd: &Path, start: i64, now: i64) -> Option<Uuid> {
    let mut rows = bytes.split_inclusive(|b| *b == b'\n').map(|line| {
        line.ends_with(b"\n")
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
    public_messages(&messages, start, end)
}

fn public_messages(messages: &[Value], start: i64, end: i64) -> Option<Content> {
    let mut result = Content::default();
    let mut total = Some(0u64);
    let mut tools = HashMap::new();
    let mut replies = HashSet::new();
    let mut final_reply = false;
    for m in messages {
        if final_reply {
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

//! Read only a bounded interval belonging to the observed local agy process.
//! The database handle proves the conversation, not the current request.
//! No database contents, raw prompts or model replies are kept between polls.
use super::{Content, Observer, TimelineKind, TimelineStatus, display_text, rollout, transcripts};
use crate::{
    agents::{agy_transcript, usage::iso_timestamp},
    observe::processes::{
        AgyHandles, AgyHint, Fingerprint, OutputFile, RequestKey, agy_handles, empty_agy_stdout,
    },
};
use anyoned::protocol::Uuid;
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    fs::{self, Metadata},
    hash::{BuildHasher, RandomState},
    os::unix::fs::{FileExt, MetadataExt},
    path::{Path, PathBuf},
    time::{Duration, Instant, UNIX_EPOCH},
};

const WINDOW: u64 = 128 * 1024;
const TAIL: u64 = 32 * 1024;
const INTERVAL: Duration = Duration::from_millis(150);
const WATCH: Duration = Duration::from_secs(60);

type Result<T> = std::result::Result<T, TimelineStatus>;
use TimelineStatus::{Replaced, Unavailable, Waiting};

fn same_file(a: &OutputFile, b: &OutputFile) -> bool {
    a.inode == b.inode && a.device == b.device && a.path == b.path
}

fn micros(at: std::io::Result<std::time::SystemTime>) -> Option<i64> {
    at.ok()?
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_micros()
        .try_into()
        .ok()
}

// The conversation path is derived from an already verified UUID. Reject
// symlinked ancestors as well as aliases of the final file.
fn ordinary(path: &Path) -> Option<(OutputFile, Metadata)> {
    let meta = fs::symlink_metadata(path).ok()?;
    // SAFETY: geteuid has no arguments or memory access.
    let uid = unsafe { libc::geteuid() };
    if !meta.is_file()
        || meta.nlink() != 1
        || meta.uid() != uid
        || path.canonicalize().ok()? != path
    {
        return None;
    }
    let file = OutputFile {
        path: path.to_owned(),
        device: meta.dev(),
        inode: meta.ino(),
        len: meta.len(),
    };
    Some((file, meta))
}

fn transcript(root: &Path, id: Uuid) -> Option<PathBuf> {
    agy_transcript(root, std::str::from_utf8(id.as_bytes()).ok()?)
}

fn read(file: &OutputFile, start: u64, round: &mut transcripts::ReadRound) -> Result<Vec<u8>> {
    let n = file
        .len
        .checked_sub(start)
        .filter(|n| (1..=WINDOW).contains(n))
        .ok_or(Unavailable)?;
    let path = file.path.to_str().ok_or(Unavailable)?;
    if round.full() || round.limit(path) < n {
        return Err(Waiting);
    }
    let input = rollout::checked_file(file).ok_or(Replaced)?;
    let mut bytes = vec![0; n as usize];
    let result = input.read_exact_at(&mut bytes, start);
    round.consume(path, n);
    result.map_err(|_| Replaced)?;
    if round.full() {
        return Err(Waiting);
    }
    Ok(bytes)
}

struct Cursor {
    file: OutputFile,
    index: u64,
    tail_hash: u64,
}

impl Cursor {
    fn previous(
        root: &Path,
        id: Uuid,
        started: i64,
        key: &RandomState,
        round: &mut transcripts::ReadRound,
    ) -> Result<Self> {
        let path = transcript(root, id).ok_or(Unavailable)?;
        let (file, meta) = ordinary(&path).ok_or(Unavailable)?;
        // A late observer must not guess where the previous run stopped.
        if micros(meta.modified()).ok_or(Unavailable)? >= started {
            return Err(Unavailable);
        }
        let offset = file.len.saturating_sub(TAIL);
        let bytes = read(&file, offset, round)?;
        let lines = bytes.strip_suffix(b"\n").ok_or(Unavailable)?;
        let last = lines.rsplit(|b| *b == b'\n').next().ok_or(Unavailable)?;
        if offset != 0 && last.len() == lines.len() {
            return Err(Unavailable);
        }
        let row = serde_json::from_slice::<Value>(last).map_err(|_| Unavailable)?;
        let index = row["step_index"]
            .as_u64()
            .and_then(|i| i.checked_add(1))
            .ok_or(Unavailable)?;
        if row["status"] != "DONE"
            || ordinary(&path).is_none_or(|(f, m)| {
                !same_file(&f, &file)
                    || f.len != file.len
                    || m.modified().ok() != meta.modified().ok()
            })
        {
            return Err(Unavailable);
        }
        Ok(Self {
            file,
            index,
            tail_hash: key.hash_one(&bytes),
        })
    }
    fn matches(
        &self,
        file: &OutputFile,
        key: &RandomState,
        round: &mut transcripts::ReadRound,
    ) -> Result<()> {
        if !same_file(&self.file, file) || file.len < self.file.len {
            return Err(Replaced);
        }
        let tail = read(&self.file, self.file.len.saturating_sub(TAIL), round)?;
        (key.hash_one(&tail) == self.tail_hash)
            .then_some(())
            .ok_or(Replaced)
    }
}

struct Batch<'a> {
    task: &'a str,
    reply: Option<&'a Value>,
}

// Only a single direct request and one final public response are supported.
// Unknown steps, tool rounds and multiple user records stay in the log.
fn batch<'a>(
    rows: &'a [Value],
    index: u64,
    request: &RequestKey,
    start: i64,
    end: i64,
) -> Option<Batch<'a>> {
    let (input, rest) = rows.split_first()?;
    let mut last = start.div_euclid(1000) * 1000;
    for (n, r) in rows.iter().enumerate() {
        let at = iso_timestamp(r["created_at"].as_str()?)?;
        if r["step_index"].as_u64()? != index.checked_add(n as u64)?
            || r["status"] != "DONE"
            || !(last..=end).contains(&at)
        {
            return None;
        }
        last = at;
    }
    if input["source"] != "USER_EXPLICIT" || input["type"] != "USER_INPUT" {
        return None;
    }
    let (task, _) = input["content"]
        .as_str()?
        .strip_prefix("<USER_REQUEST>\n")?
        .split_once("\n</USER_REQUEST>")?;
    if !request.matches(task) {
        return None;
    }
    let rest = match rest {
        [system, tail @ ..] if system["type"] == "SYSTEM_MESSAGE" => tail,
        _ => rest,
    };
    let reply = match rest {
        [] => None,
        [r] if r["source"] == "MODEL"
            && r["type"] == "PLANNER_RESPONSE"
            && !r["content"].as_str()?.trim().is_empty()
            && (r["tool_calls"].is_null() || r["tool_calls"].as_array()?.is_empty()) =>
        {
            Some(r)
        }
        _ => return None,
    };
    Some(Batch { task, reply })
}

impl Batch<'_> {
    fn content(&self, id: Uuid, output: &Value) -> Option<Content> {
        let reply = self.reply?;
        let answer = reply["content"].as_str()?.trim();
        if output["status"] != "SUCCESS"
            || rollout::uuid(&output["conversation_id"])? != id
            || output["response"].as_str()?.trim() != answer
            || !output["error"].is_null()
        {
            return None;
        }
        let mut c = Content {
            task: true,
            model: reply["model"].as_str().map(|m| display_text(m, 128)),
            tokens: reply["input_tokens"]
                .as_u64()
                .and_then(|input| input.checked_add(reply["output_tokens"].as_u64()?)),
            ..Default::default()
        };
        c.push(TimelineKind::Task, self.task, None, None);
        c.push(TimelineKind::Reply, answer, None, None);
        (c.items.len() == 2).then_some(c)
    }
}

fn records(bytes: &[u8], deadline: Instant) -> Result<Vec<Value>> {
    if !bytes.ends_with(b"\n") {
        return Err(Unavailable);
    }
    let mut rows = Vec::with_capacity(3);
    for line in bytes.split_inclusive(|b| *b == b'\n') {
        if Instant::now() >= deadline {
            return Err(Waiting);
        }
        if rows.len() >= 3 {
            return Err(Unavailable);
        }
        rows.push(serde_json::from_slice(line).map_err(|_| Unavailable)?);
    }
    Ok(rows)
}

struct Observed {
    file: OutputFile,
    hash: u64,
    at: i64,
    receipt: Option<u64>,
}

struct Watch {
    next: Option<Instant>,
    expires: Instant,
    started: i64,
    root: PathBuf,
    request: RequestKey,
    key: RandomState,
    output: OutputFile,
    cursor: Option<Cursor>,
    database: Option<OutputFile>,
    seen: Option<Observed>,
    approved: bool,
}

impl Watch {
    fn start(
        root: PathBuf,
        request: RequestKey,
        file: &OutputFile,
        process: Fingerprint,
        now: Instant,
    ) -> Option<Self> {
        if !root.is_absolute()
            || root.canonicalize().ok()? != root
            || file.len != 0
            || !empty_agy_stdout(process, file)
        {
            return None;
        }
        Some(Self {
            next: Some(now),
            expires: now + WATCH,
            started: process.started_at,
            root,
            request,
            key: RandomState::new(),
            output: file.clone(),
            cursor: None,
            database: None,
            seen: None,
            approved: false,
        })
    }

    fn start_offset(&self) -> u64 {
        self.cursor.as_ref().map_or(0, |c| c.file.len)
    }
    fn index(&self) -> u64 {
        self.cursor.as_ref().map_or(0, |c| c.index)
    }

    fn handles(&self, process: Fingerprint, deadline: Instant) -> Result<AgyHandles> {
        let open = agy_handles(
            process,
            &self.root.join("conversations"),
            &self.output,
            deadline,
        )
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::TimedOut {
                Waiting
            } else {
                Unavailable
            }
        })?;
        if let Some(expected) = &self.database
            && open
                .databases
                .iter()
                .any(|(_, db)| !same_file(db, expected))
        {
            return Err(Replaced);
        }
        Ok(open)
    }

    fn database(&self, process: Fingerprint, deadline: Instant) -> Result<(Uuid, OutputFile)> {
        let open = self.handles(process, deadline)?;
        if open.written != 0 {
            return Err(Unavailable);
        }
        let mut handles = open.databases;
        let (id, file) = handles.pop().ok_or(Waiting)?;
        if handles.iter().any(|(_, other)| !same_file(&file, other)) {
            return Err(Unavailable);
        }
        let (actual, meta) = ordinary(&file.path).ok_or(Unavailable)?;
        if !same_file(&file, &actual)
            || (self.cursor.is_none() && micros(meta.created()).ok_or(Unavailable)? < self.started)
        {
            return Err(Replaced);
        }
        Ok((id, file))
    }

    fn probe(
        &mut self,
        claims: &mut Vec<Uuid>,
        process: Fingerprint,
        now: Instant,
        wall_ms: i64,
        round: &mut transcripts::ReadRound,
    ) -> Result<()> {
        if now >= self.expires {
            return Err(Unavailable);
        }
        self.next = Some(now + Duration::from_secs(1));
        if round.full() {
            return Err(Waiting);
        }
        if self.database.is_none() {
            if !claims.is_empty() && self.cursor.is_none() {
                self.cursor = Some(Cursor::previous(
                    &self.root,
                    single_id(claims)?,
                    self.started,
                    &self.key,
                    round,
                )?);
            }
            let (id, db) = self.database(process, round.deadline)?;
            if claims.is_empty() {
                claims.push(id);
            } else if single_id(claims)? != id {
                return Err(Unavailable);
            }
            self.database = Some(db);
        }
        // Only stat the already identified path between scans. Read the
        // bounded interval and recheck the live DB owner when it grows.
        self.next = Some(now + INTERVAL);
        let id = single_id(claims)?;
        let path = transcript(&self.root, id).ok_or(Unavailable)?;
        let Some((file, meta)) = ordinary(&path) else {
            return if self.cursor.is_some() || self.seen.is_some() {
                Err(Replaced)
            } else {
                Err(Waiting)
            };
        };
        let start = self.start_offset();
        if file.len < start
            || (self.cursor.is_none() && micros(meta.created()).ok_or(Unavailable)? < self.started)
        {
            return Err(Replaced);
        }
        if let Some(old) = &self.seen {
            if !same_file(&old.file, &file) || file.len < old.file.len {
                return Err(Replaced);
            }
            if file.len == old.file.len {
                return Ok(());
            }
        }
        if file.len == start {
            return Err(Waiting);
        }
        if let Some(c) = &self.cursor {
            c.matches(&file, &self.key, round)?;
        }
        let bytes = read(&file, start, round)?;
        if !bytes.ends_with(b"\n") {
            return Err(Waiting);
        }
        if let Some(old) = &self.seen
            && self.key.hash_one(&bytes[..(old.file.len - start) as usize]) != old.hash
        {
            return Err(Replaced);
        }
        let rows = records(&bytes, round.deadline)?;
        let batch = batch(
            &rows,
            self.index(),
            &self.request,
            self.started / 1000,
            wall_ms,
        )
        .ok_or(Unavailable)?;
        let receipt = if batch.reply.is_some() {
            // agy closes its DB as soon as it prints the result. The input
            // must already have been verified on that handle. Now require
            // matching output on the original open file, still on this PID.
            if self.seen.is_none() {
                return Err(Unavailable);
            }
            let n = self.handles(process, round.deadline)?.written;
            if n == 0 {
                return Err(Waiting);
            }
            self.output.len = n;
            let response = read(&self.output, 0, round)?;
            let json = serde_json::from_slice(&response).map_err(|_| Unavailable)?;
            batch.content(id, &json).ok_or(Unavailable)?;
            if self.handles(process, round.deadline)?.written != n {
                return Err(Replaced);
            }
            self.next = None;
            Some(self.key.hash_one(&response))
        } else {
            if self.database(process, round.deadline)?.0 != id {
                return Err(Unavailable);
            }
            None
        };
        self.seen = Some(Observed {
            file,
            hash: self.key.hash_one(&bytes),
            at: wall_ms,
            receipt,
        });
        Ok(())
    }

    // Only an independently matched success response may unlock the
    // already observed public reply. stdout never chooses a transcript.
    fn verify(&self, id: Uuid, round: &mut transcripts::ReadRound) -> Result<Content> {
        let seen = self
            .seen
            .as_ref()
            .filter(|s| s.receipt.is_some())
            .ok_or(Unavailable)?;
        if let Some(cursor) = &self.cursor {
            cursor.matches(&seen.file, &self.key, round)?;
        }
        let bytes = read(&seen.file, self.start_offset(), round)?;
        if self.key.hash_one(&bytes) != seen.hash {
            return Err(Replaced);
        }
        let rows = records(&bytes, round.deadline)?;
        let batch = batch(
            &rows,
            self.index(),
            &self.request,
            self.started / 1000,
            seen.at,
        )
        .ok_or(Unavailable)?;
        let (file, _) = ordinary(&self.output.path).ok_or(Replaced)?;
        if !same_file(&file, &self.output) || file.len != self.output.len {
            return Err(Replaced);
        }
        let response = read(&self.output, 0, round)?;
        let hash = self.key.hash_one(&response);
        if seen.receipt != Some(hash) {
            return Err(Replaced);
        }
        let json = serde_json::from_slice(&response).map_err(|_| Unavailable)?;
        let content = batch.content(id, &json).ok_or(Unavailable)?;
        if round.full() {
            return Err(Waiting);
        }
        Ok(content)
    }

    fn finish(&mut self, now: Instant, wall_ms: i64) -> Option<()> {
        let seen = self.seen.as_ref().filter(|s| s.receipt.is_some())?;
        let (last, _) = ordinary(&seen.file.path)?;
        let (output, meta) = ordinary(&self.output.path)?;
        let modified = micros(meta.modified())?;
        if !same_file(&last, &seen.file)
            || last.len != seen.file.len
            || !same_file(&output, &self.output)
            || output.len != self.output.len
            || modified < self.started
            || modified / 1000 > wall_ms
        {
            return None;
        }
        self.next = Some(now);
        self.expires = now + Duration::from_secs(1);
        Some(())
    }
}

fn single_id(claims: &[Uuid]) -> Result<Uuid> {
    match claims {
        [id] => Ok(*id),
        _ => Err(Unavailable),
    }
}

pub(in crate::state::subcalls) struct AgyLog {
    // Keep claims across the scan where one invocation ends and another appears.
    claims: Vec<Uuid>,
    watch: Option<Watch>,
}

impl AgyLog {
    pub(in crate::state::subcalls) fn new(
        hint: AgyHint,
        stdout: Option<&OutputFile>,
        process: Fingerprint,
        now: Instant,
        slot: bool,
    ) -> Self {
        let watch =
            hint.source
                .zip(stdout)
                .filter(|_| slot)
                .and_then(|((directory, request), f)| {
                    Watch::start(directory, request, f, process, now)
                });
        Self {
            claims: hint.claims,
            watch,
        }
    }
    pub(in crate::state::subcalls) fn deadline(&self) -> Option<Instant> {
        self.watch.as_ref()?.next
    }
    pub(in crate::state::subcalls) fn available(&self) -> bool {
        self.watch.as_ref().is_some_and(|w| w.approved)
    }
    pub(in crate::state::subcalls) fn finish(
        &mut self,
        now: Instant,
        wall_ms: i64,
        confirmed: bool,
    ) {
        if !confirmed
            || self
                .watch
                .as_mut()
                .and_then(|w| w.finish(now, wall_ms))
                .is_none()
        {
            self.watch = None;
        }
    }
    pub(super) fn revoke(&mut self) -> bool {
        let available = self.available();
        self.watch = None;
        available
    }
    pub(super) fn read(&self, round: &mut transcripts::ReadRound) -> Result<Content> {
        if !self.available() {
            return Err(Unavailable);
        }
        self.watch
            .as_ref()
            .ok_or(Unavailable)?
            .verify(single_id(&self.claims)?, round)
    }
}

impl Observer {
    pub(in crate::state::subcalls) fn agy_deadline(&self) -> Option<Instant> {
        self.calls
            .iter()
            .filter(|c| c.tracking.confirmed())
            .filter_map(|c| c.agy_log.as_ref()?.deadline())
            .min()
    }

    pub(in crate::state::subcalls) fn probe_agy(
        &mut self,
        now: Instant,
        wall_ms: i64,
        owned: &HashSet<Uuid>,
        round: &mut transcripts::ReadRound,
    ) -> bool {
        if !self.calls.iter().any(|c| c.agy_log.is_some()) {
            return false;
        }
        let mut changed = false;
        for c in &mut self.calls {
            let Some(log) = &mut c.agy_log else { continue };
            if !c.tracking.confirmed() || !log.deadline().is_some_and(|t| t <= now) {
                continue;
            }
            let Some(w) = log.watch.as_mut() else {
                continue;
            };
            let result = if c.ended.is_some() {
                w.next = None;
                single_id(&log.claims)
                    .and_then(|id| w.verify(id, round))
                    .map(|_| {
                        w.approved = true;
                        changed = true;
                    })
            } else {
                w.probe(&mut log.claims, c.process, now, wall_ms, round)
            };
            match result {
                Ok(()) => (),
                Err(Waiting) if now < w.expires => {
                    if c.ended.is_some() {
                        w.next = Some(now + INTERVAL);
                    }
                }
                Err(_) => log.watch = None,
            }
        }
        changed | self.reject_agy_conflicts(owned)
    }

    fn reject_agy_conflicts(&mut self, owned: &HashSet<Uuid>) -> bool {
        // End times are upper bounds sampled in milliseconds. Only allow
        // serial reuse when a later launch is strictly past that boundary.
        let mut claims: HashMap<Uuid, Vec<_>> = HashMap::new();
        let span = |c: &super::Call| {
            (
                c.id,
                c.process.started_at / 1000,
                c.ended.map_or(i64::MAX, |(_, t)| t),
            )
        };
        let mut files = HashSet::new();
        let mut shared = HashSet::new();
        for c in &self.calls {
            if let Some(log) = &c.agy_log {
                for &id in &log.claims {
                    claims.entry(id).or_default().push(span(c));
                }
            }
            let saved = c
                .agy_log
                .as_ref()
                .and_then(|l| l.watch.as_ref())
                .map(|w| &w.output)
                .filter(|saved| c.stdout.as_ref().is_none_or(|f| !same_file(f, saved)));
            for f in [c.stdout.as_ref(), c.stderr.as_ref(), saved]
                .into_iter()
                .flatten()
            {
                if !files.insert((f.device, f.inode)) {
                    shared.insert((f.device, f.inode));
                }
            }
        }
        let mut changed = false;
        for c in &mut self.calls {
            let (this, start, end) = span(c);
            let Some(log) = &mut c.agy_log else { continue };
            let Some(w) = &log.watch else { continue };
            if log.claims.iter().any(|id| {
                owned.contains(id)
                    || claims[id]
                        .iter()
                        .any(|&(other, from, to)| other != this && start <= to && from <= end)
            }) || (c.ended.is_none() && !self.extra.is_empty())
                || shared.contains(&(w.output.device, w.output.inode))
            {
                changed |= log.revoke();
                if let Some(r) = self.timeline.as_mut().filter(|r| r.id == c.id) {
                    r.due = Some(Instant::now());
                }
            }
        }
        changed
    }
}

#[cfg(test)]
mod tests;

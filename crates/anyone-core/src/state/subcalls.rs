use super::*;
use crate::{
    agents::AgentKind,
    observe::processes::{
        Candidate, Descriptors, Details, Fingerprint, Image, InvocationArgs, Liveness, OutputFile,
        Process, ProcessTable, Source, Stdout, cpu_ns,
    },
};
use liveness::Tracking;
use logs::{FileStamp, LogSource, Tail, TailUpdate, WarningLogs};
use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};

mod liveness;
mod logs;
mod rollout;
mod timeline;
pub use timeline::{TimelineItem, TimelineKind, TimelineSnapshot, TimelineStatus};
#[cfg(test)]
mod tests;

pub use crate::observe::processes::StdinKind;

const SCAN_INTERVAL: Duration = Duration::from_secs(1);
const CPU_REFRESH: Duration = Duration::from_secs(5);
const MAX_PER_SESSION: usize = 8;
const MAX_VISITED: usize = 4096;
const MAX_ORPHANS: usize = 64;
const MAX_DEPTH: usize = 64;

#[derive(Clone, Debug)]
pub struct SubcallSnapshot {
    pub id: u64,
    pub parent_id: Option<u64>,
    pub session: Uuid,
    pub pid: i32,
    pub agent_kind: AgentKind,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub cwd: Option<String>,
    pub started_at_ms: i64,
    pub ended_at_ms: i64,
    pub cpu_ns: u64,
    pub stdin: StdinKind,
    pub stdout_path: Option<String>,
    pub stderr_path: Option<String>,
    pub result_path: Option<String>,
    pub warning: SubcallWarning,
    pub log_warning: Option<(&'static str, String)>,
    /// Nonzero only while the displayed evidence still needs to be seen.
    pub pending_warning: u64,
    pub event_log: bool,
    pub timeline_candidate: bool,
    pub automatic_log: Option<SubcallStream>,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum SubcallWarning {
    #[default]
    None,
    Log,
    WaitingStdin,
    NoFinalOutput,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SubcallStream {
    Stdout,
    Stderr,
    Result,
}

// Follow the same preference as the manual log picker, but only offer
// streams verified by this sample. A declared -o path need not be a file.
const LOG_STREAMS: [SubcallStream; 3] = [
    SubcallStream::Stderr,
    SubcallStream::Stdout,
    SubcallStream::Result,
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SubcallLogStopReason {
    Following,
    FileReplaced,
}

pub struct SubcallLog<'a> {
    pub id: u64,
    pub stream: SubcallStream,
    pub reset: bool,
    pub text: &'a str,
    pub stop_reason: SubcallLogStopReason,
}

struct Retention {
    idle: Duration,
    ended: Duration,
}

impl Default for Retention {
    fn default() -> Self {
        Self {
            idle: Duration::from_secs(45),
            ended: Duration::from_secs(600),
        }
    }
}

struct Call {
    id: u64,
    parent_id: Option<u64>,
    session: Uuid,
    parent_run_us: Option<i64>,
    process: Fingerprint,
    details: Details,
    tracking: Tracking,
    rollout: rollout::Link,
    agy_log: Option<Box<timeline::AgyLog>>,
    ended: Option<(Instant, i64)>,
    stdin: StdinKind,
    stdout: Option<OutputFile>,
    stderr: Option<OutputFile>,
    cpu: u64,
    published_cpu: (Instant, u64),
    cpu_window: VecDeque<(Instant, u64)>,
    output_stamps: [Option<FileStamp>; LOG_STREAMS.len()],
    last_growth: Instant,
    logs: WarningLogs,
    warning: SubcallWarning,
    log_warning: Option<(&'static str, String)>,
    log_seen: bool,
    warning_version: u64,
    warning_seen: bool,
    detected: Alerts,
    announced: Alerts,
}

#[derive(Clone, Copy, Default)]
struct Alerts {
    waiting: bool,
    log: bool,
    missing: bool,
}

impl Alerts {
    // Consume transitions even in the foreground and while disabled. Hiding
    // the App or enabling notifications must not replay an existing warning.
    fn take(&mut self, detected: Self) -> [Option<&'static str>; 3] {
        let old = std::mem::replace(self, detected);
        [
            (detected.waiting && !old.waiting).then_some("可能在等待标准输入"),
            (detected.log && !old.log).then_some("日志中有告警"),
            (detected.missing && !old.missing).then_some("已结束，没有最终输出"),
        ]
    }
}

impl Call {
    fn new(
        id: u64,
        session: Uuid,
        process: Fingerprint,
        details: Details,
        tracking: Tracking,
        now: Instant,
    ) -> Self {
        Self {
            id,
            parent_id: None,
            session,
            parent_run_us: None,
            process,
            details,
            tracking,
            rollout: rollout::Link::default(),
            agy_log: None,
            ended: None,
            stdin: StdinKind::default(),
            stdout: None,
            stderr: None,
            cpu: 0,
            published_cpu: (now, 0),
            cpu_window: VecDeque::new(),
            output_stamps: [None; LOG_STREAMS.len()],
            last_growth: now,
            logs: WarningLogs::default(),
            warning: SubcallWarning::None,
            log_warning: None,
            log_seen: false,
            warning_version: 0,
            warning_seen: false,
            detected: Alerts::default(),
            announced: Alerts::default(),
        }
    }

    // Ancestors are program images verified at discovery, nearest first. A
    // wrapper may only become identifiable in a later scan. After a match,
    // only a closer call can refine the edge, even after exit or eviction.
    fn observe_parent(&mut self, image: Option<Image>, id: Option<u64>) {
        if let Some(image) = image
            && let Some(index) = self.tracking.ancestors.iter().position(|&p| p == image)
        {
            self.tracking.ancestors.truncate(index);
            self.parent_id = id;
        }
    }

    // A launcher such as pi can exec its runtime after we first saw -p.
    // Only a child discovered under that new image can trigger this check.
    // Never use the new image to supply a missing edge on an older child.
    fn confirm_launcher(&mut self, ancestor: Image) {
        if self.ended.is_some()
            || self.tracking.image == Some(ancestor)
            || self.process != ancestor.process
        {
            return;
        }
        let Ok(Some((_, current))) = InvocationArgs::new()
            .and_then(|mut args| args.read(self.process.pid, Source::Adopted(self.session)))
        else {
            return;
        };
        self.confirm_image(ancestor, &current.details);
    }

    fn confirm_image(&mut self, image: Image, details: &Details) -> bool {
        if details.agent != self.details.agent
            || details.cwd.is_none()
            || details.cwd != self.details.cwd
            || !image.is_current()
        {
            return false;
        }
        self.tracking.image = Some(image);
        true
    }

    fn log_source(&self, stream: SubcallStream) -> Option<LogSource<'_>> {
        match stream {
            SubcallStream::Stderr => self.stderr.as_ref().map(LogSource::Descriptor),
            SubcallStream::Result
                if self.details.agent == AgentKind::Codex
                    && let Some(path) = self.details.output.as_deref() =>
            {
                Some(LogSource::Explicit(path))
            }
            SubcallStream::Stdout | SubcallStream::Result => {
                self.stdout.as_ref().map(LogSource::Descriptor)
            }
        }
    }

    fn path(&self, stream: SubcallStream) -> Option<&Path> {
        self.log_source(stream).map(LogSource::path)
    }

    fn output_stamp(source: LogSource<'_>) -> std::io::Result<Option<FileStamp>> {
        let stamp = FileStamp::read(source.path())?;
        Ok(source.matches(stamp).then_some(stamp))
    }

    fn sample(
        &mut self,
        now: Instant,
        wall_ms: i64,
        idle: Duration,
        stdout: Option<Stdout>,
    ) -> bool {
        let pid = self.process.pid;
        let fds = Descriptors::read(pid, stdout);
        let cpu = cpu_ns(pid);
        if !self.process.is_current() {
            return false;
        }
        // Keep the last confirmed vnode for each stream even after the
        // current descriptor has closed or a libproc query has failed.
        let outputs_changed = Self::remember_output(&mut self.stdout, fds.stdout)
            | Self::remember_output(&mut self.stderr, fds.stderr);
        let fds_changed = self.stdin != fds.stdin || outputs_changed;
        self.stdin = fds.stdin;
        let cpu_quiet = self.sample_cpu(now, idle, cpu);
        let output_quiet = self.sample_output(now, idle);
        let old_enough =
            wall_ms.saturating_sub(self.process.started_at / 1000) >= idle.as_millis() as i64;
        let waiting = self.stdin == StdinKind::PipeOpen && old_enough && cpu_quiet && output_quiet;
        self.update_warning(waiting, false) || fds_changed
    }

    fn remember_output(saved: &mut Option<OutputFile>, current: Option<OutputFile>) -> bool {
        let Some(current) = current else {
            return false;
        };
        let changed = saved.as_ref().is_none_or(|old| {
            old.path != current.path || old.device != current.device || old.inode != current.inode
        });
        *saved = Some(current);
        changed
    }

    fn finish(&mut self, now: Instant, wall_ms: i64) {
        self.ended = Some((now, wall_ms));
        if let Some(log) = &mut self.agy_log {
            log.finish(
                now,
                wall_ms,
                self.tracking.confirmed()
                    && self
                        .process
                        .liveness(crate::observe::start_time(self.process.pid))
                        == Liveness::Ended,
            );
        }
        self.update_warning(false, true);
        self.cpu_window = VecDeque::new();
        self.logs = WarningLogs::default();
    }

    fn sample_cpu(&mut self, now: Instant, idle: Duration, cpu: Option<u64>) -> bool {
        let Some(cpu) = cpu else {
            self.cpu_window.clear();
            return false;
        };
        self.cpu = cpu;
        self.cpu_window.push_back((now, cpu));
        let cutoff = now.checked_sub(idle);
        while self
            .cpu_window
            .get(1)
            .is_some_and(|&(at, _)| Some(at) <= cutoff)
        {
            self.cpu_window.pop_front();
        }
        self.cpu_window.front().is_some_and(|&(at, base)| {
            Some(at) <= cutoff
                && cpu
                    .checked_sub(base)
                    .is_some_and(|change| change < 200_000_000)
        })
    }

    fn sample_output(&mut self, now: Instant, idle: Duration) -> bool {
        for (i, stream) in LOG_STREAMS.into_iter().enumerate() {
            // A Result backed by stdout was already sampled above.
            let source = self.log_source(stream).filter(|source| {
                stream != SubcallStream::Result || matches!(source, LogSource::Explicit(_))
            });
            let stamp = match source.map(Self::output_stamp).transpose() {
                Ok(stamp) => stamp.flatten(),
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::NotFound | std::io::ErrorKind::InvalidData
                    ) =>
                {
                    None
                }
                Err(_) => {
                    self.last_growth = now;
                    None
                }
            };
            if stamp.is_some_and(|new| {
                new.len
                    > self.output_stamps[i]
                        .filter(|old| old.same_file(new))
                        .map_or(0, |old| old.len)
            }) {
                self.last_growth = now;
            }
            self.output_stamps[i] = stamp;
        }
        now.duration_since(self.last_growth) >= idle
    }

    fn update_warning(&mut self, waiting: bool, ended: bool) -> bool {
        // A log line is retained. A changing process observation may coexist
        // with it and needs its own version even after the line was read.
        self.detected.waiting |= waiting;
        // A timeout can be reversed by re-identifying the same live
        // process. Don't consume the exit alert before an actual exit.
        let missing = ended && self.tracking.confirmed() && self.no_final_output();
        self.detected.missing |= missing;
        let new_log = if self.log_warning.is_none()
            && let Some(hit) = self
                .logs
                .update(self.stdout.as_ref(), self.stderr.as_ref(), ended)
        {
            self.log_warning = Some(hit);
            self.logs = WarningLogs::default();
            self.detected.log = true;
            true
        } else {
            false
        };
        let warning = if waiting {
            SubcallWarning::WaitingStdin
        } else if missing {
            SubcallWarning::NoFinalOutput
        } else {
            SubcallWarning::None
        };
        self.set_warning(warning, new_log)
    }

    fn set_warning(&mut self, mut warning: SubcallWarning, new_log: bool) -> bool {
        if warning == SubcallWarning::None && self.log_warning.is_some() {
            warning = SubcallWarning::Log;
        }
        if self.warning == warning && !new_log {
            return false;
        }
        // Waiting can disappear and recur in the same process. The first
        // drawer's receipt must not consume the second observation.
        self.warning_version = self.warning_version.wrapping_add(1).max(1);
        self.warning_seen = warning == SubcallWarning::Log && self.log_seen;
        self.warning = warning;
        true
    }

    fn pending_warning(&self) -> u64 {
        if self.warning_seen || self.warning == SubcallWarning::None {
            0
        } else {
            self.warning_version
        }
    }

    fn no_final_output(&self) -> bool {
        // A non-file stdout can still have carried the final answer.
        self.log_source(SubcallStream::Result)
            .is_some_and(|source| match Self::output_stamp(source) {
                Ok(Some(stamp)) => stamp.len == 0,
                // A replacement's size says nothing about the former stdout.
                Ok(None) => matches!(source, LogSource::Descriptor(file) if file.len == 0),
                Err(err) => matches!(
                    err.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::InvalidData
                ),
            })
    }

    fn snapshot(&mut self, now: Instant) -> SubcallSnapshot {
        if now.duration_since(self.published_cpu.0) >= CPU_REFRESH {
            self.published_cpu = (now, self.cpu);
        }
        let path = |stream| self.path(stream).map(|p| p.to_string_lossy().into_owned());
        SubcallSnapshot {
            id: self.id,
            parent_id: self.parent_id,
            session: self.session,
            pid: self.process.pid,
            agent_kind: self.details.agent,
            model: self.details.model.clone(),
            effort: self.details.effort.clone(),
            cwd: self
                .details
                .cwd
                .as_deref()
                .and_then(|p| p.to_str())
                .filter(|s| s.chars().all(crate::text::is_display_char))
                .map(str::to_owned),
            started_at_ms: self.process.started_at / 1000,
            ended_at_ms: self.ended.map_or(0, |(_, wall)| wall),
            cpu_ns: self.published_cpu.1,
            stdin: self.stdin,
            stdout_path: path(SubcallStream::Stdout),
            stderr_path: path(SubcallStream::Stderr),
            result_path: path(SubcallStream::Result),
            warning: self.warning,
            log_warning: self.log_warning.clone(),
            pending_warning: self.pending_warning(),
            event_log: self
                .agy_log
                .as_deref()
                .is_some_and(timeline::AgyLog::available),
            timeline_candidate: matches!(
                self.rollout,
                rollout::Link::Seeking(_) | rollout::Link::Bound(_)
            ),
            automatic_log: self
                .output_stamps
                .iter()
                .position(Option::is_some)
                .map(|i| LOG_STREAMS[i]),
        }
    }
}

#[derive(Default)]
pub(super) struct Observer {
    calls: Vec<Call>,
    extra: HashMap<Fingerprint, Extra>,
    next_id: u64,
    next_probe: usize,
    retention: Retention,
    requested: bool,
    startup_reconciled: bool,
    pub(super) alerts_since: Option<i64>,
    scan_due: Option<Instant>,
    following: Option<Follow>,
    pub(super) detail_hidden: bool,
    timeline: Option<timeline::Reader>,
    #[cfg(test)]
    scans: usize,
}

struct Extra {
    session: Uuid,
    tracking: Tracking,
}

struct Follow {
    id: u64,
    stream: SubcallStream,
    due: Instant,
    tail: Tail,
}

type Roots = HashMap<Uuid, Option<Fingerprint>>;

impl Observer {
    fn live(&self) -> bool {
        self.extra.values().any(|call| call.tracking.confirmed())
            || self
                .calls
                .iter()
                .any(|call| call.ended.is_none() && call.tracking.confirmed())
    }

    fn scan_deadline(&self, active: bool, now: Instant) -> Option<Instant> {
        if self.requested {
            Some(now)
        } else if active || self.live() {
            Some(self.scan_due.unwrap_or(now))
        } else {
            None
        }
    }

    fn retry_deadline(&self) -> Option<Instant> {
        self.calls
            .iter()
            .filter(|c| c.ended.is_none())
            .filter_map(|c| c.tracking.deadline())
            .chain(self.extra.values().filter_map(|c| c.tracking.deadline()))
            .min()
    }

    fn expiry_deadline(&self) -> Option<Instant> {
        self.calls
            .iter()
            .filter_map(|c| Some(c.ended?.0 + self.retention.ended))
            .min()
    }

    fn prune(&mut self, now: Instant) -> bool {
        let before = self.calls.len();
        self.calls.retain(|c| {
            c.ended
                .is_none_or(|(at, _)| now.duration_since(at) < self.retention.ended)
        });
        self.check_follow();
        before != self.calls.len()
    }

    pub(super) fn remove_session(&mut self, uuid: Uuid) {
        self.calls.retain(|c| c.session != uuid);
        self.extra.retain(|_, call| call.session != uuid);
        self.check_follow();
    }

    fn check_follow(&mut self) {
        if self
            .timeline
            .as_ref()
            .is_some_and(|reader| !self.calls.iter().any(|call| call.id == reader.id))
        {
            self.timeline = None;
        }
        if self
            .following
            .as_ref()
            .is_some_and(|follow| !self.calls.iter().any(|c| c.id == follow.id))
        {
            self.following = None;
        }
    }

    pub(super) fn request_scan(&mut self) {
        self.requested = true;
    }

    pub(super) fn reconciled(&mut self) {
        if !std::mem::replace(&mut self.startup_reconciled, true) {
            self.request_scan();
        }
    }

    fn scan(&mut self, roots: &Roots, now: Instant, wall_ms: i64) -> bool {
        self.requested = false;
        self.scan_due = Some(now + SCAN_INTERVAL);
        if roots.is_empty() {
            return false;
        }
        #[cfg(test)]
        {
            self.scans += 1;
        }
        let table = ProcessTable::read().ok();
        let mut changed = self.refresh(now, wall_ms, false, |process| {
            table.as_ref().map_or_else(
                || process.liveness(crate::observe::start_time(process.pid)),
                |table| table.liveness(process),
            )
        });
        if let (Some(table), Ok(mut args)) = (&table, InvocationArgs::new()) {
            changed |= self.discover(
                table,
                roots,
                |pid, source| args.read(pid, source),
                now,
                wall_ms,
            );
        }
        self.check_follow();
        changed
    }

    fn refresh(
        &mut self,
        now: Instant,
        wall_ms: i64,
        retry_only: bool,
        mut query: impl FnMut(Fingerprint) -> Liveness,
    ) -> bool {
        let before = self.extra.len();
        self.extra.retain(|&process, extra| {
            let track = &mut extra.tracking;
            !track.should_check(now, retry_only)
                || track.update(query(process), now, wall_ms).is_none()
        });
        let mut changed = before != self.extra.len();
        for call in &mut self.calls {
            let status = if call.ended.is_some() {
                // Only observation timeouts are reversible, and only for the
                // very same process image. Don't schedule extra scans to retry.
                if retry_only
                    || call.tracking.confirmed()
                    || query(call.process) != Liveness::Alive
                    || !call.tracking.image.is_some_and(Image::is_current)
                {
                    continue;
                }
                call.ended = None;
                call.last_growth = now;
                if let Some(reader) = self.timeline.as_mut().filter(|r| r.id == call.id) {
                    reader.due = Some(now);
                }
                changed = true;
                Liveness::Alive
            } else if call.tracking.should_check(now, retry_only) {
                query(call.process)
            } else {
                continue;
            };
            if let Some(end) = call.tracking.update(status, now, wall_ms) {
                call.finish(now, end);
                changed = true;
            } else if status == Liveness::Alive {
                changed |= call.sample(now, wall_ms, self.retention.idle, None);
            } else if call.warning == SubcallWarning::WaitingStdin {
                changed |= call.set_warning(SubcallWarning::None, false);
            }
        }
        changed
    }

    fn discover(
        &mut self,
        table: &ProcessTable,
        roots: &Roots,
        mut read: impl FnMut(i32, Source<'_>) -> std::io::Result<Option<(Uuid, Candidate)>>,
        now: Instant,
        wall_ms: i64,
    ) -> bool {
        let mut changed = false;
        let mut visited = HashSet::new();
        let known = self
            .extra
            .iter()
            .map(|(&p, c)| (p, (c.session, c.tracking.image)))
            .chain(
                self.calls
                    .iter()
                    .filter(|c| c.ended.is_none())
                    .map(|c| (c.process, (c.session, c.tracking.image))),
            )
            .collect::<HashMap<_, _>>();
        let root_ids = roots.values().flatten().copied().collect::<HashSet<_>>();
        let mut stack = Vec::new();
        // An earlier verified call can outlive its launcher. New anchors
        // require the same session marker checks as before. Only descend
        // from a confirmed owner and never grant transcript access this way.
        if let Some(orphans) = table.children.get(&1) {
            let sessions = roots.keys().copied().collect();
            let mut remaining = MAX_ORPHANS;
            for &pid in orphans {
                let process = &table.processes[&pid];
                let child = process.fingerprint;
                if !process.executed
                    || !process.same_user
                    || process.traced
                    || root_ids.contains(&child)
                {
                    continue;
                }
                if let Some(&(uuid, image)) = known.get(&child) {
                    if !roots.contains_key(&uuid) {
                        continue;
                    }
                    let Some(current) = Image::current(child) else {
                        continue;
                    };
                    // A wrapper may exec just before adoption. Revalidate the
                    // new image before walking it, even if it has no child yet.
                    if image != Some(current) {
                        if remaining == 0 {
                            continue;
                        }
                        remaining -= 1;
                        let Ok(Some((owner, candidate))) = read(pid, Source::Orphan(&sessions))
                        else {
                            continue;
                        };
                        if owner != uuid
                            || !Process::read(pid).is_some_and(|p| {
                                p.fingerprint == child && p.parent == 1 && p.same_user && !p.traced
                            })
                            || !self.confirm_adopted(current, &candidate.details)
                        {
                            continue;
                        }
                    }
                    stack.push((uuid, child, child, 0, true));
                    continue;
                }
                if !process.orphan_candidate || remaining == 0 {
                    continue;
                }
                remaining -= 1;
                if let Ok(Some((uuid, candidate))) = read(pid, Source::Orphan(&sessions))
                    && Process::read(pid)
                        .is_some_and(|p| p.fingerprint == child && p.orphan_candidate)
                    && self.insert(uuid, child, candidate, Vec::new(), now, wall_ms)
                {
                    changed = true;
                    stack.push((uuid, child, child, 0, true));
                }
            }
        }
        for (&uuid, &fingerprint) in roots {
            if let Some(root) = fingerprint
                && table
                    .processes
                    .get(&root.pid)
                    .is_some_and(|p| p.fingerprint == root && p.same_user && !p.traced)
            {
                stack.push((uuid, root, root, 0, false));
            }
        }
        while let Some((uuid, root, parent, depth, adopted)) = stack.pop() {
            let Some(children) = table.children.get(&parent.pid) else {
                continue;
            };
            for &pid in children {
                if visited.len() >= MAX_VISITED - MAX_ORPHANS {
                    break;
                }
                let process = &table.processes[&pid];
                let child = process.fingerprint;
                if process.traced
                    || !process.same_user
                    || child.started_at < parent.started_at
                    || root_ids.contains(&child)
                    || !visited.insert(pid)
                {
                    continue;
                }
                // Already sampled calls are still traversal points. Keep the
                // original session root for the full ancestry recheck.
                if let Some((owner, _)) = known.get(&child) {
                    if *owner != uuid {
                        continue;
                    }
                } else if process.executed {
                    // fork without exec still carries the parent's argv. Traverse
                    // that wrapper below, but don't count it as a fresh command.
                    let source = if adopted {
                        Source::Adopted(uuid)
                    } else {
                        Source::Descendant(uuid)
                    };
                    match read(pid, source) {
                        Ok(Some((_, candidate))) => {
                            let Some(ancestors) =
                                table.verified_ancestry(child, root, MAX_DEPTH, Process::read)
                            else {
                                continue;
                            };
                            changed |= self.insert(uuid, child, candidate, ancestors, now, wall_ms);
                        }
                        Ok(None) => (),
                        Err(_) => continue,
                    }
                }
                if depth + 1 < MAX_DEPTH {
                    stack.push((uuid, root, child, depth + 1, adopted));
                }
            }
        }

        changed
    }

    fn confirm_adopted(&mut self, image: Image, details: &Details) -> bool {
        if let Some(extra) = self.extra.get_mut(&image.process) {
            // No visible identity to preserve. The marker and the current
            // invocation suffice for a process-only anchor, as for a new orphan.
            if !image.is_current() {
                return false;
            }
            extra.tracking.image = Some(image);
            return true;
        }
        self.calls
            .iter_mut()
            .find(|c| c.process == image.process && c.ended.is_none())
            .is_some_and(|c| c.confirm_image(image, details))
    }

    fn insert(
        &mut self,
        session: Uuid,
        process: Fingerprint,
        candidate: Candidate,
        ancestors: Vec<Fingerprint>,
        now: Instant,
        wall_ms: i64,
    ) -> bool {
        if self.calls.iter().any(|c| c.process == process) {
            return false;
        }
        let (image, chain) = Image::lineage(process, &ancestors);
        let tracking = Tracking::new(wall_ms, image, chain);
        if self.calls.iter().filter(|c| c.session == session).count() == MAX_PER_SESSION {
            let oldest = self
                .calls
                .iter()
                .enumerate()
                .filter(|(_, c)| c.session == session && c.ended.is_some())
                .min_by_key(|(_, c)| (c.ended, c.id));
            if let Some((index, _)) = oldest {
                self.calls.remove(index);
            } else if self.extra.len() < MAX_VISITED {
                for child in self.calls.iter_mut().filter(|c| c.session == session) {
                    child.observe_parent(image, None);
                }
                self.extra.insert(process, Extra { session, tracking });
                return true;
            } else {
                return false;
            }
        }
        self.next_id += 1;
        let Candidate {
            agy,
            details,
            stdout,
            rollout,
        } = candidate;
        let mut call = Call::new(self.next_id, session, process, details, tracking, now);
        for existing in self.calls.iter_mut().filter(|c| c.session == session) {
            if let Some(&ancestor) = call
                .tracking
                .ancestors
                .iter()
                .find(|p| p.process == existing.process)
            {
                existing.confirm_launcher(ancestor);
            }
            call.observe_parent(existing.tracking.image, Some(existing.id));
            existing.observe_parent(image, Some(call.id));
        }
        // An overflow parent has no visible row. Do not skip it and draw
        // a direct edge to one of its ancestors.
        if let Some(parent) = call.tracking.ancestors.iter().copied().find(|p| {
            self.extra
                .get(&p.process)
                .is_some_and(|c| c.session == session && c.tracking.image == Some(*p))
        }) {
            call.observe_parent(Some(parent), None);
        }
        call.rollout = rollout::Link::new(rollout, now);
        call.sample(now, wall_ms, self.retention.idle, stdout);
        if let Some(hint) = agy {
            let slot = self
                .calls
                .iter()
                .filter(|c| {
                    c.agy_log
                        .as_ref()
                        .is_some_and(|log| log.deadline().is_some())
                })
                .count()
                < 4;
            call.agy_log = Some(Box::new(timeline::AgyLog::new(
                hint,
                call.stdout.as_ref(),
                process,
                now,
                slot,
            )));
        }
        if self
            .alerts_since
            .is_none_or(|since| process.started_at / 1000 <= since)
        {
            call.announced = call.detected;
        }
        call.published_cpu.1 = call.cpu;
        self.calls.push(call);
        true
    }

    pub(super) fn snapshots(
        &mut self,
        now: Instant,
        sessions: &[model::Session],
    ) -> Vec<SubcallSnapshot> {
        // Retain observers for process safety, but don't show an old run's
        // log or connect a new child to an earlier parent's retained row.
        let retained = self
            .calls
            .iter()
            .filter(|c| {
                c.parent_run_us.is_none_or(|run| {
                    sessions
                        .iter()
                        .any(|parent| parent.uuid == c.session && parent.run_us() == run)
                })
            })
            .map(|c| c.id)
            .collect::<HashSet<_>>();
        self.calls
            .iter_mut()
            .filter(|c| retained.contains(&c.id))
            .map(|c| {
                let mut snapshot = c.snapshot(now);
                snapshot.parent_id = snapshot.parent_id.filter(|id| retained.contains(id));
                snapshot
            })
            .collect()
    }

    pub(super) fn has_running(&self, uuid: Uuid) -> bool {
        self.calls
            .iter()
            .any(|call| call.session == uuid && call.ended.is_none())
            || self.extra.values().any(|call| call.session == uuid)
    }

    pub(super) fn overflow(&self) -> HashMap<Uuid, usize> {
        let mut counts = HashMap::new();
        for extra in self.extra.values() {
            *counts.entry(extra.session).or_default() += 1;
        }
        counts
    }

    fn follow(&mut self, target: Option<(u64, SubcallStream)>, now: Instant) -> Result<(), Error> {
        self.following = match target {
            Some((id, stream)) => {
                if !self.calls.iter().any(|c| c.id == id) {
                    return Err(Error::NotFound);
                }
                Some(Follow {
                    id,
                    stream,
                    due: now,
                    tail: Tail::default(),
                })
            }
            None => None,
        };
        self.timeline = None;
        Ok(())
    }

    fn detail_deadline(&self) -> Option<Instant> {
        if self.detail_hidden {
            return None;
        }
        self.following
            .as_ref()
            .map(|f| f.due)
            .or_else(|| self.timeline.as_ref()?.due)
    }

    fn tick_details(
        &mut self,
        now: Instant,
        events: &Events,
        round: &mut transcripts::ReadRound,
    ) -> bool {
        if self.detail_hidden {
            return false;
        }
        self.tick_follow(now, events);
        self.tick_timeline(now, events, round)
    }

    fn tick_follow(&mut self, now: Instant, events: &Events) {
        let Some(follow) = self.following.as_mut().filter(|f| f.due <= now) else {
            return;
        };
        follow.due = now + SCAN_INTERVAL;
        let Some(call) = self.calls.iter().find(|c| c.id == follow.id) else {
            return;
        };
        match follow
            .tail
            .update(call.log_source(follow.stream), call.ended.is_some())
        {
            Some(TailUpdate::Text { reset, text }) => events(Event::SubcallLog(SubcallLog {
                id: follow.id,
                stream: follow.stream,
                reset,
                text: &text,
                stop_reason: SubcallLogStopReason::Following,
            })),
            Some(TailUpdate::Replaced) => {
                events(Event::SubcallLog(SubcallLog {
                    id: follow.id,
                    stream: follow.stream,
                    reset: false,
                    text: "",
                    stop_reason: SubcallLogStopReason::FileReplaced,
                }));
                self.following = None;
            }
            None => (),
        }
    }
}

impl State {
    fn agent_active(&self) -> bool {
        self.sessions.iter().any(|s| {
            let status = if s.row.agent_kind == "shell" {
                s.foreground_agent().map(|a| a.status)
            } else {
                Some(s.lifecycle())
            };
            matches!(
                status,
                Some(Lifecycle::Running | Lifecycle::WaitingInput(_))
            )
        })
    }

    fn owned_threads(&self) -> HashSet<Uuid> {
        self.sessions
            .iter()
            .filter_map(|s| {
                Uuid::new(
                    s.row
                        .vendor_session_id
                        .as_deref()?
                        .as_bytes()
                        .try_into()
                        .ok()?,
                )
            })
            .collect()
    }

    pub(super) fn read_subcall_warning(
        &mut self,
        owner: Uuid,
        run_us: i64,
        id: u64,
        version: u64,
    ) -> Result<(), Error> {
        let parent = &self.sessions[self.index(owner)?];
        // A drawer may belong to another project. It never needs to take
        // focus from that project's PTY or change the parent's unread bit.
        if !self.app_active
            || !self.reading_window_visible
            || parent.run_us() != run_us
            || parent.displaced
            || parent.row.closing
            || parent.lifecycle() == Lifecycle::Dormant
            || version == 0
        {
            return Err(Error::Invalid);
        }
        let call = self
            .subcalls
            .calls
            .iter_mut()
            .find(|call| {
                call.id == id && call.session == owner && call.parent_run_us == Some(run_us)
            })
            .ok_or(Error::NotFound)?;
        if call.warning_version != version || call.warning == SubcallWarning::None {
            return Err(Error::Invalid);
        }
        if !call.warning_seen {
            call.warning_seen = true;
            call.log_seen = call.log_warning.is_some();
            self.push.pending = true;
        }
        Ok(())
    }

    pub(super) fn has_notified_call(&self, uuid: Uuid, run_us: i64, id: u64) -> bool {
        self.subcalls.calls.iter().any(|call| {
            call.id == id
                && call.session == uuid
                && call.parent_run_us == Some(run_us)
                && call.tracking.confirmed()
                && call
                    .ended
                    .is_none_or(|(end, _)| end.elapsed() < self.subcalls.retention.ended)
        })
    }

    fn notify_subcall_alerts(&mut self) {
        let background = self.subcalls.alerts_since.is_some() && !self.app_active;
        let foreground = self.app_active && self.system.window_visible && self.companion.is_some();
        for call in &mut self.subcalls.calls {
            let reasons = call.announced.take(call.detected);
            let alert = (foreground || background)
                && self.inventory.known
                && call.tracking.confirmed()
                && reasons.iter().any(Option::is_some);
            // Bind at discovery, even when alerts are off. A retained call may
            // report a late warning after the parent UUID has been relaunched.
            if !alert && call.parent_run_us.is_some() {
                continue;
            }
            let Some(parent) = self.sessions.iter().find(|s| s.uuid == call.session) else {
                continue;
            };
            let run_us = parent.run_us();
            if *call.parent_run_us.get_or_insert(run_us) != run_us
                || !alert
                || parent.core_id.is_none()
                || parent.replaying
                || parent.displaced
                || parent.row.closing
                || parent.ended()
            {
                continue;
            }
            if foreground {
                let [waiting, ..] = reasons;
                if waiting.is_some()
                    && let Some(observer) = &mut self.companion
                {
                    observer.stalled.get_or_insert((call.session, call.id));
                }
                continue;
            }
            for reason in reasons.into_iter().flatten() {
                (self.events)(parent.notification(
                    &Notification {
                        title: "子调用提醒".into(),
                        body: format!("{} · {reason}", call.details.agent.as_str()),
                    },
                    Some(call.id),
                ));
            }
        }
    }

    pub(super) fn subcall_deadline(&self, now: Instant) -> Option<Instant> {
        self.subcalls
            .scan_deadline(self.agent_active(), now)
            .into_iter()
            .chain(self.subcalls.expiry_deadline())
            .chain(self.subcalls.retry_deadline())
            .chain(self.subcalls.detail_deadline())
            .chain(self.subcalls.agy_deadline())
            .min()
    }

    pub(super) fn tick_subcalls(
        &mut self,
        now: Instant,
        mut reads: Option<transcripts::ReadRound>,
    ) {
        if self
            .subcalls
            .expiry_deadline()
            .is_some_and(|due| due <= now)
        {
            self.push.pending |= self.subcalls.prune(now);
        }
        if self
            .subcalls
            .scan_deadline(self.agent_active(), now)
            .is_some_and(|due| due <= now)
            && let Ok(wall_ms) = model::now()
        {
            let roots = self
                .sessions
                .iter()
                .map(|s| {
                    let root = s
                        .row
                        .pid
                        .zip(s.row.pid_started_at)
                        .map(|(pid, started_at)| Fingerprint {
                            pid: pid as i32,
                            started_at,
                        });
                    let root = s.foreground_agent().map(|a| a.actor.image.process).or(root);
                    (s.uuid, root)
                })
                .collect();
            self.push.pending |= self.subcalls.scan(&roots, now, wall_ms);
            self.notify_subcall_alerts();
            let owned = self.owned_threads();
            self.push.pending |= self.subcalls.probe_agy(
                now,
                wall_ms,
                &owned,
                reads.get_or_insert_with(transcripts::ReadRound::new),
            );
            self.subcalls.probe_turns(
                now,
                wall_ms,
                &owned,
                reads.get_or_insert_with(transcripts::ReadRound::new),
            );
        } else if self.subcalls.retry_deadline().is_some_and(|due| due <= now)
            && let Ok(wall_ms) = model::now()
        {
            self.push.pending |= self.subcalls.refresh(now, wall_ms, true, |process| {
                process.liveness(crate::observe::start_time(process.pid))
            });
            self.notify_subcall_alerts();
        }
        if self.subcalls.agy_deadline().is_some_and(|t| t <= now)
            && let Ok(wall_ms) = model::now()
        {
            self.push.pending |= self.subcalls.probe_agy(
                now,
                wall_ms,
                &self.owned_threads(),
                reads.get_or_insert_with(transcripts::ReadRound::new),
            );
        }
        self.push.pending |= self.subcalls.tick_details(
            now,
            &*self.events,
            reads.get_or_insert_with(transcripts::ReadRound::new),
        );
    }

    pub(super) fn follow_timeline(&mut self, id: u64, subscription: u64) -> Result<(), Error> {
        if !self.subcalls.calls.iter().any(|call| {
            call.id == id
                && (call.details.agent == AgentKind::Codex
                    || call
                        .agy_log
                        .as_deref()
                        .is_some_and(timeline::AgyLog::available))
        }) {
            return Err(Error::NotFound);
        }
        self.subcalls.following = None;
        self.subcalls.timeline = Some(timeline::Reader::new(id, subscription, Instant::now()));
        Ok(())
    }

    pub(super) fn follow_subcall(
        &mut self,
        target: Option<(u64, SubcallStream)>,
    ) -> Result<(), Error> {
        self.subcalls.follow(target, Instant::now())
    }
}

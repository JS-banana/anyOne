use super::*;
use crate::{
    agents::AgentKind,
    observe::processes::{
        Descriptors, Details, Fingerprint, InvocationArgs, ProcessTable, Source, cpu_ns,
    },
};
use logs::{FileStamp, Tail, WarningLogs};
use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};

mod logs;
#[cfg(test)]
mod tests;

pub use crate::observe::processes::StdinKind;

const SCAN_INTERVAL: Duration = Duration::from_secs(1);
const CPU_REFRESH: Duration = Duration::from_secs(5);
const MAX_PER_SESSION: usize = 8;
const MAX_VISITED: usize = 4096;
const MAX_DEPTH: usize = 64;

#[derive(Clone, Debug)]
pub struct SubcallSnapshot {
    pub id: u64,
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
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub enum SubcallWarning {
    #[default]
    None,
    Log(String),
    WaitingStdin,
    NoFinalOutput,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SubcallStream {
    Stdout,
    Stderr,
    Result,
}

pub struct SubcallLog<'a> {
    pub id: u64,
    pub stream: SubcallStream,
    pub reset: bool,
    pub text: &'a str,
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
    session: Uuid,
    process: Fingerprint,
    details: Details,
    ended: Option<(Instant, i64)>,
    fds: Descriptors,
    cpu: u64,
    published_cpu: (Instant, u64),
    cpu_window: VecDeque<(Instant, u64)>,
    output_stamps: [Option<FileStamp>; 3],
    last_growth: Instant,
    logs: WarningLogs,
    warning: SubcallWarning,
}

impl Call {
    fn new(id: u64, session: Uuid, process: Fingerprint, details: Details, now: Instant) -> Self {
        Self {
            id,
            session,
            process,
            details,
            ended: None,
            fds: Descriptors::default(),
            cpu: 0,
            published_cpu: (now, 0),
            cpu_window: VecDeque::new(),
            output_stamps: [None; 3],
            last_growth: now,
            logs: WarningLogs::default(),
            warning: SubcallWarning::None,
        }
    }

    fn path(&self, stream: SubcallStream) -> Option<&Path> {
        match stream {
            SubcallStream::Stdout => self.fds.stdout.as_deref(),
            SubcallStream::Stderr => self.fds.stderr.as_deref(),
            SubcallStream::Result if self.details.agent == AgentKind::Codex => {
                self.details.output.as_deref()
            }
            SubcallStream::Result => self.fds.stdout.as_deref(),
        }
    }

    fn sample(&mut self, now: Instant, wall_ms: i64, idle: Duration) -> bool {
        let pid = self.process.pid;
        let fds = Descriptors::read(pid);
        let cpu = cpu_ns(pid);
        if !self.process.is_current() {
            return false;
        }
        let fds_changed = self.fds.stdin != fds.stdin
            || self.fds.stdout != fds.stdout
            || self.fds.stderr != fds.stderr;
        self.fds = fds;
        let cpu_quiet = self.sample_cpu(now, idle, cpu);
        let output_quiet = self.sample_output(now, idle);
        let old_enough =
            wall_ms.saturating_sub(self.process.started_at / 1000) >= idle.as_millis() as i64;
        let waiting =
            self.fds.stdin == StdinKind::PipeOpen && old_enough && cpu_quiet && output_quiet;
        self.update_warning(waiting, false) || fds_changed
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
        for (i, stream) in [
            SubcallStream::Stdout,
            SubcallStream::Stderr,
            SubcallStream::Result,
        ]
        .into_iter()
        .enumerate()
        {
            let stamp = match self.path(stream).map(FileStamp::read).transpose() {
                Ok(stamp) => stamp,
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
        if matches!(self.warning, SubcallWarning::Log(_)) {
            return false;
        }
        let line = self.logs.update(
            self.fds.stdout.as_deref(),
            self.fds.stderr.as_deref(),
            ended,
        );
        let warning = if let Some(line) = line {
            self.logs = WarningLogs::default();
            SubcallWarning::Log(line)
        } else if waiting {
            SubcallWarning::WaitingStdin
        } else if ended
            && self
                .path(SubcallStream::Result)
                .map(FileStamp::read)
                .is_none_or(|stamp| match stamp {
                    Ok(stamp) => stamp.len == 0,
                    Err(err) => matches!(
                        err.kind(),
                        std::io::ErrorKind::NotFound | std::io::ErrorKind::InvalidData
                    ),
                })
        {
            SubcallWarning::NoFinalOutput
        } else {
            SubcallWarning::None
        };
        let changed = self.warning != warning;
        self.warning = warning;
        changed
    }

    fn snapshot(&mut self, now: Instant) -> SubcallSnapshot {
        if now.duration_since(self.published_cpu.0) >= CPU_REFRESH {
            self.published_cpu = (now, self.cpu);
        }
        let path = |stream| self.path(stream).map(|p| p.to_string_lossy().into_owned());
        SubcallSnapshot {
            id: self.id,
            session: self.session,
            pid: self.process.pid,
            agent_kind: self.details.agent,
            model: self.details.model.clone(),
            effort: self.details.effort.clone(),
            cwd: self
                .details
                .cwd
                .as_ref()
                .map(|p| p.to_string_lossy().into_owned()),
            started_at_ms: self.process.started_at / 1000,
            ended_at_ms: self.ended.map_or(0, |(_, wall)| wall),
            cpu_ns: self.published_cpu.1,
            stdin: self.fds.stdin,
            stdout_path: path(SubcallStream::Stdout),
            stderr_path: path(SubcallStream::Stderr),
            result_path: path(SubcallStream::Result),
            warning: self.warning.clone(),
        }
    }
}

#[derive(Default)]
pub(super) struct Observer {
    calls: Vec<Call>,
    extra: HashMap<Fingerprint, Uuid>,
    next_id: u64,
    retention: Retention,
    requested: bool,
    startup_reconciled: bool,
    scan_due: Option<Instant>,
    following: Option<Follow>,
    #[cfg(test)]
    scans: usize,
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
        !self.extra.is_empty() || self.calls.iter().any(|call| call.ended.is_none())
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
        self.extra.retain(|_, owner| *owner != uuid);
        self.check_follow();
    }

    fn check_follow(&mut self) {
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
        let Ok(table) = ProcessTable::read() else {
            return false;
        };
        self.apply_scan(&table, roots, now, wall_ms)
    }

    fn apply_scan(
        &mut self,
        table: &ProcessTable,
        roots: &Roots,
        now: Instant,
        wall_ms: i64,
    ) -> bool {
        let before = self.extra.len();
        self.extra.retain(|&process, _| table.alive(process));
        let mut changed = before != self.extra.len();
        for call in self.calls.iter_mut().filter(|c| c.ended.is_none()) {
            if table.alive(call.process) {
                changed |= call.sample(now, wall_ms, self.retention.idle);
            } else {
                call.ended = Some((now, wall_ms));
                call.update_warning(false, true);
                call.cpu_window = VecDeque::new();
                call.logs = WarningLogs::default();
                changed = true;
            }
        }

        if let Ok(mut args) = InvocationArgs::new() {
            changed |= self.discover(table, roots, &mut args, now, wall_ms);
        }
        self.check_follow();
        changed
    }

    fn discover(
        &mut self,
        table: &ProcessTable,
        roots: &Roots,
        args: &mut InvocationArgs,
        now: Instant,
        wall_ms: i64,
    ) -> bool {
        let mut changed = false;
        let mut visited = HashSet::new();
        let known = self
            .extra
            .keys()
            .copied()
            .chain(
                self.calls
                    .iter()
                    .filter(|c| c.ended.is_none())
                    .map(|c| c.process),
            )
            .collect::<HashSet<_>>();
        let root_ids = roots.values().flatten().copied().collect::<HashSet<_>>();
        let mut stack = Vec::new();
        for (&uuid, &fingerprint) in roots {
            if let Some(root) = fingerprint
                && table
                    .processes
                    .get(&root.pid)
                    .is_some_and(|p| p.fingerprint == root)
            {
                stack.push((uuid, root, 0));
            }
        }
        while let Some((uuid, parent, depth)) = stack.pop() {
            let Some(children) = table.children.get(&parent.pid) else {
                continue;
            };
            for &pid in children {
                if visited.len() >= MAX_VISITED {
                    break;
                }
                let process = &table.processes[&pid];
                let child = process.fingerprint;
                if child.started_at < parent.started_at
                    || root_ids.contains(&child)
                    || !visited.insert(pid)
                    || known.contains(&child)
                {
                    continue;
                }
                if process.same_user
                    && let Some((_, details)) = args.read(pid, Source::Descendant(uuid))
                    && child.is_current()
                {
                    changed |= self.insert(uuid, child, details, now, wall_ms);
                } else if depth + 1 < MAX_DEPTH {
                    stack.push((uuid, child, depth + 1));
                }
            }
        }

        if let Some(orphans) = table.children.get(&1) {
            let sessions = roots.keys().copied().collect();
            for &pid in orphans {
                if visited.len() >= MAX_VISITED {
                    break;
                }
                let process = &table.processes[&pid];
                if !process.orphan_candidate
                    || root_ids.contains(&process.fingerprint)
                    || known.contains(&process.fingerprint)
                    || !visited.insert(pid)
                {
                    continue;
                }
                if let Some((uuid, details)) = args.read(pid, Source::Orphan(&sessions))
                    && process.fingerprint.is_current()
                {
                    changed |= self.insert(uuid, process.fingerprint, details, now, wall_ms);
                }
            }
        }
        changed
    }

    fn insert(
        &mut self,
        session: Uuid,
        process: Fingerprint,
        details: Details,
        now: Instant,
        wall_ms: i64,
    ) -> bool {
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
                self.extra.insert(process, session);
                return true;
            } else {
                return false;
            }
        }
        self.next_id += 1;
        let mut call = Call::new(self.next_id, session, process, details, now);
        call.sample(now, wall_ms, self.retention.idle);
        call.published_cpu.1 = call.cpu;
        self.calls.push(call);
        true
    }

    pub(super) fn snapshots(&mut self, now: Instant) -> Vec<SubcallSnapshot> {
        self.calls.iter_mut().map(|c| c.snapshot(now)).collect()
    }

    pub(super) fn overflow(&self) -> HashMap<Uuid, usize> {
        let mut counts = HashMap::new();
        for &session in self.extra.values() {
            *counts.entry(session).or_default() += 1;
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
        Ok(())
    }

    fn tick_follow(&mut self, now: Instant, events: &Events) {
        let Some(follow) = self.following.as_mut().filter(|f| f.due <= now) else {
            return;
        };
        follow.due = now + SCAN_INTERVAL;
        let Some(call) = self.calls.iter().find(|c| c.id == follow.id) else {
            return;
        };
        if let Some((reset, text)) = follow
            .tail
            .update(call.path(follow.stream), call.ended.is_some())
        {
            events(Event::SubcallLog(SubcallLog {
                id: follow.id,
                stream: follow.stream,
                reset,
                text: &text,
            }));
        }
    }
}

impl State {
    fn agent_active(&self) -> bool {
        self.sessions.iter().any(|s| {
            s.row.agent_kind != "shell"
                && matches!(
                    s.lifecycle(),
                    Lifecycle::Running | Lifecycle::WaitingInput(_)
                )
        })
    }

    pub(super) fn subcall_deadline(&self, now: Instant) -> Option<Instant> {
        self.subcalls
            .scan_deadline(self.agent_active(), now)
            .into_iter()
            .chain(self.subcalls.expiry_deadline())
            .chain(self.subcalls.following.as_ref().map(|f| f.due))
            .min()
    }

    pub(super) fn tick_subcalls(&mut self, now: Instant) {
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
                    (s.uuid, root)
                })
                .collect();
            self.push.pending |= self.subcalls.scan(&roots, now, wall_ms);
        }
        self.subcalls.tick_follow(now, &*self.events);
    }

    pub(super) fn follow_subcall(
        &mut self,
        target: Option<(u64, SubcallStream)>,
    ) -> Result<(), Error> {
        self.subcalls.follow(target, Instant::now())
    }
}

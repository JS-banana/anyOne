use super::{Lifecycle, State, model::Session};
use crate::{
    agents::{
        AgentKind, MAX_TRANSCRIPT_LINE,
        lines::{LineEvent, Lines},
        usage::{Tokens, Usage},
    },
    store::{CursorWrite, SavedCursor},
};
use std::{
    collections::{BTreeMap, VecDeque},
    fs::{self, ReadDir},
    ops::ControlFlow,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const POLL: Duration = Duration::from_secs(2);
const LIST_INTERVAL: Duration = Duration::from_secs(10);
const SAVE_INTERVAL: Duration = Duration::from_secs(30);
const CONTINUE: Duration = Duration::from_millis(10);
const ROUND_TIME: Duration = Duration::from_millis(12);
const FILE_BYTES: u64 = 512 * 1024;
const ROUND_BYTES: u64 = 2 * 1024 * 1024;

#[derive(Default)]
struct File {
    lines: Lines,
    usage: Usage,
    dirty: bool,
    #[cfg(test)]
    reads: usize,
    #[cfg(test)]
    probes: usize,
}

impl File {
    fn restore(kind: AgentKind, saved: SavedCursor) -> Self {
        let mut usage = Usage::default();
        usage.tokens = saved.tokens;
        if let Some(key) = saved.dedupe_key {
            usage.restore_key(kind, key);
        }
        Self {
            lines: Lines::resume(Some(saved.position)),
            usage,
            ..Self::default()
        }
    }

    fn release_partial(&mut self) {
        self.lines = Lines::resume(self.lines.position());
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Mode {
    Hydrate,
    Initial,
    Poll,
    Finish,
    Exit,
}

struct Pass {
    mode: Mode,
    due: Instant,
    started: bool,
    continuation: bool,
    entries: Option<ReadDir>,
    files: VecDeque<String>,
    again: VecDeque<String>,
}

#[derive(Default)]
pub(super) struct Transcripts {
    files: BTreeMap<String, File>,
    hydrate_pending: bool,
    pass: Option<Pass>,
    poll_at: Option<Instant>,
    list_at: Option<Instant>,
    save_at: Option<Instant>,
    saved_at: Option<Instant>,
    metadata_dirty: bool,
    #[cfg(test)]
    lists: usize,
}

impl Transcripts {
    pub(super) fn restore(
        &mut self,
        row: &crate::store::Session,
        files: BTreeMap<String, SavedCursor>,
    ) {
        if let Some(kind) = AgentKind::parse(&row.agent_kind) {
            self.files = files
                .into_iter()
                .map(|(path, file)| (path, File::restore(kind, file)))
                .collect();
        }
        if let Some(path) = &row.transcript_path {
            self.hydrate_pending = true;
            let usage = &mut self.files.entry(path.clone()).or_default().usage;
            usage.model = row.observed_model.clone();
            usage.context = row.context_tokens.unwrap_or(0);
        }
    }

    pub(super) fn totals(&self) -> Tokens {
        self.files
            .values()
            .fold(Tokens::default(), |sum, file| sum.plus(file.usage.tokens))
    }

    pub(super) fn rate(&self, primary_path: Option<&str>) -> f64 {
        primary_path
            .and_then(|path| self.files.get(path))
            .map_or(0.0, |file| file.usage.rate())
    }

    fn request(&mut self, mode: Mode, now: Instant) {
        self.hydrate_pending = false;
        self.pass = Some(Pass {
            mode,
            due: now,
            started: false,
            continuation: false,
            entries: None,
            files: VecDeque::new(),
            again: VecDeque::new(),
        });
    }

    pub(super) fn archive_pending(&self) -> bool {
        self.hydrate_pending
            || self
                .pass
                .as_ref()
                .is_some_and(|pass| matches!(pass.mode, Mode::Hydrate | Mode::Exit))
    }

    fn due(&self, now: Instant, active: bool, hydrated: bool) -> Option<Instant> {
        [
            self.pass.as_ref().map(|pass| pass.due),
            self.save_at,
            (self.hydrate_pending && hydrated).then_some(now),
            (self.pass.is_none() && active)
                .then_some(self.poll_at)
                .flatten(),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    fn dirty(&self) -> bool {
        self.metadata_dirty || self.files.values().any(|file| file.dirty)
    }
}

fn active(session: &Session) -> bool {
    matches!(
        session.lifecycle(),
        Lifecycle::Running | Lifecycle::WaitingInput(_)
    ) && session.row.transcript_path.is_some()
}

fn subagent_dir(path: &str) -> Option<PathBuf> {
    let main = Path::new(path);
    if main.extension()?.to_str()? != "jsonl" {
        return None;
    }
    Some(main.with_extension("").join("subagents"))
}

fn open_subagents(path: &Path) -> Option<ReadDir> {
    // The vendor layout uses real directories. The file opener also rejects
    // symlinks and special files at each transcript's final component.
    if !fs::symlink_metadata(path.parent()?).ok()?.is_dir()
        || !fs::symlink_metadata(path).ok()?.is_dir()
    {
        return None;
    }
    fs::read_dir(path).ok()
}

fn is_subagent(path: &Path) -> bool {
    path.file_name()
        .and_then(|p| p.to_str())
        .and_then(|name| name.strip_prefix("agent-")?.strip_suffix(".jsonl"))
        .is_some_and(|id| !id.is_empty())
}

impl State {
    pub(super) fn transcript_binding_changed(&mut self, index: usize, now: Instant) {
        let s = &mut self.sessions[index];
        let (ended, dormant) = (s.ended(), s.lifecycle() == Lifecycle::Dormant);
        let t = &mut s.transcripts;
        t.pass = None;
        t.hydrate_pending = false;
        t.list_at = None;
        for file in t.files.values_mut() {
            file.release_partial();
            file.usage.forget_timing();
        }
        s.row.observed_model = None;
        s.row.context_tokens = None;
        if let Some(path) = &s.row.transcript_path {
            let usage = &mut t.files.entry(path.clone()).or_default().usage;
            usage.model = None;
            usage.context = 0;
            if !ended && !dormant {
                t.request(Mode::Initial, now);
            }
        }
    }

    pub(super) fn transcript_activity_changed(
        &mut self,
        index: usize,
        boundary: bool,
        now: Instant,
    ) {
        let s = &mut self.sessions[index];
        if s.row.transcript_path.is_some() && boundary {
            s.transcripts.request(Mode::Finish, now);
        }
        if !active(s)
            && s.transcripts
                .pass
                .as_ref()
                .is_some_and(|pass| pass.mode == Mode::Poll)
        {
            s.transcripts.pass = None;
        }
        s.transcripts.poll_at = active(s).then_some(now + POLL);
    }

    pub(super) fn transcript_exit(&mut self, index: usize, now: Instant) {
        let s = &mut self.sessions[index];
        let t = &mut s.transcripts;
        t.poll_at = None;
        if s.row.transcript_path.is_some() {
            t.request(Mode::Exit, now);
        } else if t.dirty() {
            t.save_at = Some(now);
        }
    }

    pub(super) fn stop_transcript(&mut self, index: usize, now: Instant) {
        let t = &mut self.sessions[index].transcripts;
        if !t.archive_pending() {
            t.pass = None;
            for file in t.files.values_mut() {
                file.release_partial();
            }
        }
        t.poll_at = None;
        if t.dirty() {
            t.save_at = Some(now);
        }
    }

    pub(super) fn transcript_deadline(&self, now: Instant) -> Option<Instant> {
        let hydrated = !self.hydrating();
        self.sessions
            .iter()
            .filter_map(|s| s.transcripts.due(now, active(s), hydrated))
            .min()
            .map(|deadline| {
                self.transcript_resume
                    .map_or(deadline, |resume| deadline.max(resume))
            })
    }

    pub(super) fn tick_transcripts(&mut self, now: Instant) -> u64 {
        self.transcript_resume = None;
        let end = Instant::now() + ROUND_TIME;
        let mut remaining = ROUND_BYTES;
        let hydrated = !self.hydrating();
        let len = self.sessions.len();
        if len == 0 {
            return 0;
        }
        self.transcript_turn %= len;
        let mut archive = Vec::new();
        for _ in 0..len {
            if remaining == 0 || Instant::now() >= end {
                self.transcript_resume = Some(Instant::now() + CONTINUE);
                break;
            }
            let index = self.transcript_turn;
            self.transcript_turn = (index + 1) % len;
            let s = &mut self.sessions[index];
            let live = active(s);
            if s.transcripts.hydrate_pending && hydrated {
                s.transcripts.request(Mode::Hydrate, now);
            }
            let t = &mut s.transcripts;
            if live && t.pass.is_none() && t.poll_at.is_some_and(|due| now >= due) {
                t.request(Mode::Poll, now);
            }
            let mut force_save = false;
            if let Some(mut pass) = t.pass.take() {
                if now >= pass.due {
                    if let (Some(path), Some(kind)) =
                        (&s.row.transcript_path, AgentKind::parse(&s.row.agent_kind))
                    {
                        let (bytes, changed) =
                            t.advance(&mut pass, kind, path, now, end, remaining);
                        remaining -= bytes;
                        if let Some(file) = t.files.get(path) {
                            let usage = &file.usage;
                            let context = (usage.context != 0).then_some(usage.context);
                            if s.row.observed_model != usage.model
                                || s.row.context_tokens != context
                            {
                                s.row.observed_model.clone_from(&usage.model);
                                s.row.context_tokens = context;
                                t.metadata_dirty = true;
                                self.push.pending = true;
                            }
                        }
                        self.push.pending |= changed;
                    }
                    if pass.entries.is_some() || !pass.files.is_empty() {
                        pass.due = now.max(Instant::now()) + CONTINUE;
                        t.pass = Some(pass);
                    } else {
                        force_save = (matches!(pass.mode, Mode::Finish | Mode::Exit)
                            && !pass.continuation)
                            || (!live && pass.mode != Mode::Poll && pass.again.is_empty());
                        if pass.again.is_empty() {
                            if live {
                                t.poll_at =
                                    Some(t.poll_at.map_or(now + POLL, |due| due.max(now + POLL)));
                            }
                        } else {
                            pass.files = std::mem::take(&mut pass.again);
                            pass.due = now.max(Instant::now()) + CONTINUE;
                            pass.continuation = true;
                            t.pass = Some(pass);
                        }
                    }
                    if !live && t.pass.is_none() {
                        for file in t.files.values_mut() {
                            file.release_partial();
                        }
                    }
                } else {
                    t.pass = Some(pass);
                }
            }
            if t.dirty() && t.save_at.is_none() {
                t.save_at = Some(t.saved_at.unwrap_or(now) + SAVE_INTERVAL);
            }
            if (force_save || t.save_at.is_some_and(|due| now >= due)) && t.dirty() {
                // Save after the other work has yielded if this slice was full.
                if Instant::now() >= end {
                    t.save_at = Some(now.max(Instant::now()) + CONTINUE);
                } else if let Err(error) = self.save_transcript(index, now) {
                    self.warn(error.into());
                }
            }
            let s = &self.sessions[index];
            if s.row.closing
                && s.ended()
                && !s.transcripts.archive_pending()
                && !s.transcripts.dirty()
            {
                archive.push(index);
            }
        }
        archive.sort_unstable_by(|a, b| b.cmp(a));
        for index in archive {
            if let Err(error) = self.archive(index) {
                self.warn(error);
            }
        }
        ROUND_BYTES - remaining
    }

    pub(super) fn save_transcript(
        &mut self,
        index: usize,
        now: Instant,
    ) -> Result<(), crate::store::Error> {
        let s = &mut self.sessions[index];
        let t = &mut s.transcripts;
        if !t.dirty() {
            return Ok(());
        }
        let writes = t.files.iter().filter_map(|(path, file)| {
            if !file.dirty {
                return None;
            }
            Some(CursorWrite {
                path,
                position: file.lines.position()?,
                tokens: file.usage.tokens,
                dedupe_key: file.usage.key(),
            })
        });
        t.save_at = Some(now + SAVE_INTERVAL);
        self.store.save_transcripts(
            &s.row.id,
            s.row.observed_model.as_deref(),
            s.row.context_tokens,
            writes,
        )?;
        for file in t.files.values_mut() {
            file.dirty = false;
        }
        t.metadata_dirty = false;
        t.saved_at = Some(now);
        t.save_at = None;
        Ok(())
    }
}

impl Transcripts {
    fn advance(
        &mut self,
        pass: &mut Pass,
        kind: AgentKind,
        main: &str,
        now: Instant,
        end: Instant,
        budget: u64,
    ) -> (u64, bool) {
        if !pass.started {
            pass.started = true;
            pass.files.push_back(main.to_owned());
            if kind == AgentKind::Claude
                && let Some(dir) = subagent_dir(main)
            {
                pass.files.extend(
                    self.files
                        .keys()
                        .filter(|path| {
                            let path = Path::new(path);
                            path.parent() == Some(dir.as_path()) && is_subagent(path)
                        })
                        .cloned(),
                );
                if pass.mode != Mode::Poll || self.list_at.is_none_or(|due| now >= due) {
                    self.list_at = Some(now + LIST_INTERVAL);
                    #[cfg(test)]
                    {
                        self.lists += 1;
                    }
                    pass.entries = open_subagents(&dir);
                }
            }
        }
        if let Some(entries) = &mut pass.entries {
            for _ in 0..64 {
                if Instant::now() >= end {
                    break;
                }
                let Some(entry) = entries.next() else {
                    pass.entries = None;
                    break;
                };
                if let Ok(entry) = entry
                    && is_subagent(Path::new(&entry.file_name()))
                    && let Ok(path) = entry.path().into_os_string().into_string()
                    && !self.files.contains_key(&path)
                {
                    self.files.insert(path.clone(), File::default());
                    pass.files.push_back(path);
                }
            }
        }
        let mut remaining = budget;
        let mut changed = false;
        while remaining > 0 && Instant::now() < end {
            let Some(path) = pass.files.pop_front() else {
                break;
            };
            let file = self.files.entry(path.clone()).or_default();
            if pass.mode == Mode::Hydrate && !pass.continuation {
                #[cfg(test)]
                {
                    file.probes += 1;
                }
                if !file.lines.needs_read(Path::new(&path)) {
                    continue;
                }
            }
            let primary = path == main;
            let was = file.lines.position();
            let tokens = file.usage.tokens;
            let rate = file.usage.rate();
            #[cfg(test)]
            {
                file.reads += 1;
            }
            let mut reset = false;
            let batch = file.lines.read::<()>(
                Path::new(&path),
                remaining.min(FILE_BYTES),
                MAX_TRANSCRIPT_LINE,
                Some(end),
                |event| {
                    match event {
                        LineEvent::Reset => {
                            file.usage = Usage::default();
                            reset = true;
                        }
                        LineEvent::Line(line) => file.usage.observe(kind, line, primary),
                    }
                    ControlFlow::Continue(())
                },
            );
            changed |= tokens != file.usage.tokens || (primary && rate != file.usage.rate());
            file.dirty |= reset || was != file.lines.position();
            remaining -= batch.read;
            if batch.more && pass.mode != Mode::Poll {
                pass.again.push_back(path);
            }
        }
        (budget - remaining, changed)
    }
}

#[cfg(test)]
mod tests;

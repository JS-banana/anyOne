use super::{
    Lifecycle, State, Uuid,
    model::Session,
    tap::{self, TapFile},
};
use crate::{
    agents::{
        AgentKind, MAX_TRANSCRIPT_LINE, TitleScan, checked_transcript,
        lines::{LineEvent, Lines, Position},
        matches_recovery,
        usage::{Tokens, Usage},
    },
    store::{
        self, CursorWrite, SavedCursor,
        quotas::{self, Key, Quotas, Window, Windows},
    },
};
use std::{
    collections::{BTreeMap, VecDeque},
    fs::{self, ReadDir},
    io::{Read, Seek},
    ops::ControlFlow,
    os::unix::fs::MetadataExt,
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

pub(super) fn observed_model(row: &store::Session) -> Option<&str> {
    row.tap_model
        .as_deref()
        .filter(|_| row.observed_model.is_none() || row.tap_model_at_ms >= row.observed_model_at_ms)
        .or(row.observed_model.as_deref())
}

#[derive(Default)]
struct File {
    lines: Lines,
    rotated: bool,
    usage: Usage,
    dirty: bool,
    // v7 had already counted tokens up to this point, but saved no costs.
    // Keep that checkpoint visible and durable while rebuilding on the usual budget.
    pi_backfill: Option<(Position, Tokens)>,
    #[cfg(test)]
    reads: usize,
    #[cfg(test)]
    probes: usize,
}

impl File {
    fn checkpoint(&self) -> Option<Position> {
        self.pi_backfill
            .map(|(position, _)| position)
            .or_else(|| self.lines.position())
    }

    fn restore(kind: AgentKind, saved: SavedCursor) -> Self {
        if kind == AgentKind::Pi && !saved.cost_scanned && saved.position.offset > 0 {
            return Self {
                pi_backfill: Some((saved.position, saved.tokens)),
                ..Self::default()
            };
        }
        let mut usage = Usage::default();
        usage.tokens = saved.tokens;
        usage.cost_usd = saved.cost_usd;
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

    fn tokens(&self) -> Tokens {
        self.pi_backfill
            .map_or(self.usage.tokens, |(_, tokens)| tokens)
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Mode {
    Hydrate,
    Initial,
    Poll,
    Finish,
    Exit,
    Title,
}

pub(super) struct ReadRound {
    pub(super) deadline: Instant,
    remaining: u64,
    read: BTreeMap<String, u64>,
}

impl ReadRound {
    pub(super) fn new() -> Self {
        Self {
            deadline: Instant::now() + ROUND_TIME,
            remaining: ROUND_BYTES,
            read: BTreeMap::new(),
        }
    }

    pub(super) fn full(&self) -> bool {
        self.remaining == 0 || Instant::now() >= self.deadline
    }

    pub(super) fn limit(&self, path: &str) -> u64 {
        self.remaining
            .min(FILE_BYTES - self.read.get(path).copied().unwrap_or(0))
    }

    pub(super) fn consume(&mut self, path: &str, bytes: u64) {
        debug_assert!(bytes <= self.limit(path));
        if bytes > 0 {
            self.remaining -= bytes;
            *self.read.entry(path.to_owned()).or_default() += bytes;
        }
    }
}

#[derive(Default)]
struct Scanned {
    changed: bool,
    title: Option<String>,
}

// A foreground poll can drain the backlog it found, but must not chase
// continuously appended output past that point.
enum PollTail {
    Off,
    Measure,
    Until(Position),
}

struct Pass {
    mode: Mode,
    poll_tail: PollTail,
    due: Instant,
    started: bool,
    continuation: bool,
    retry_read: bool,
    waiting_for_title: bool,
    entries: Option<ReadDir>,
    files: VecDeque<String>,
    again: VecDeque<String>,
}

#[derive(Default)]
pub(super) struct Transcripts {
    files: BTreeMap<String, File>,
    restored: bool,
    hydrate_pending: bool,
    pass: Option<Pass>,
    poll_at: Option<Instant>,
    list_at: Option<Instant>,
    save_at: Option<Instant>,
    saved_at: Option<Instant>,
    metadata_dirty: bool,
    pending_title: Option<String>,
    pending_quotas: Quotas,
    tap: TapFile,
    tap_dirty: bool,
    tap_follow_up_at: Option<Instant>,
    #[cfg(test)]
    lists: usize,
}

impl Transcripts {
    pub(super) fn restore(
        &mut self,
        row: &crate::store::Session,
        files: BTreeMap<String, SavedCursor>,
    ) {
        self.hydrate_pending = tap::supported(&row.agent_kind);
        if let Some(kind) = AgentKind::parse(&row.agent_kind) {
            self.files = files
                .into_iter()
                .map(|(path, file)| (path, File::restore(kind, file)))
                .collect();
        }
        if let Some(path) = &row.transcript_path {
            self.restored = true;
            self.hydrate_pending = true;
            let usage = &mut self.files.entry(path.clone()).or_default().usage;
            usage.model = row.observed_model.clone();
            usage.model_at_ms = row.observed_model_at_ms;
            usage.context = row.context_tokens.unwrap_or(0);
        }
    }

    pub(super) fn retire_for_spawn(&mut self) {
        self.tap = TapFile::default();
        self.tap_follow_up_at = None;
        for file in self.files.values_mut() {
            if let Some((checkpoint, _)) = file.pi_backfill.take() {
                file.lines = Lines::resume(Some(checkpoint));
                file.usage = Usage::default();
            }
            file.usage.tokens = Tokens::default();
            file.usage.cost_usd = None;
        }
    }

    pub(super) fn rate(&self, primary_path: Option<&str>) -> f64 {
        primary_path
            .and_then(|path| self.files.get(path))
            .map_or(0.0, |file| file.usage.rate())
    }

    // The status line can switch models before a backlogged transcript
    // catches up. Discard incompatible timings even if the model switches back.
    fn reconcile_speed(&mut self, row: &store::Session) {
        if let Some(path) = &row.transcript_path
            && let Some(file) = self.files.get_mut(path)
            && file.usage.model.as_deref() != observed_model(row)
        {
            file.usage.reset_speed();
        }
    }

    fn hydrate_due(&self, hydrated: bool) -> bool {
        self.hydrate_pending
            && hydrated
            && self
                .pass
                .as_ref()
                .is_none_or(|pass| matches!(pass.mode, Mode::Poll | Mode::Title))
    }

    fn request(&mut self, mode: Mode, now: Instant) {
        self.pass = Some(Pass {
            mode,
            poll_tail: PollTail::Off,
            due: now,
            started: false,
            continuation: false,
            retry_read: false,
            waiting_for_title: false,
            entries: None,
            files: VecDeque::new(),
            again: VecDeque::new(),
        });
    }

    pub(super) fn archive_pending(&self, row: &crate::store::Session) -> bool {
        // Without a binding the remaining tap can be read at archive time.
        row.transcript_path.is_some()
            && (self.hydrate_pending
                || self.pass.as_ref().is_some_and(|pass| {
                    matches!(pass.mode, Mode::Hydrate | Mode::Finish | Mode::Exit)
                }))
    }

    fn due(&self, now: Instant, active: bool, hydrated: bool) -> Option<Instant> {
        [
            self.pass.as_ref().map(|pass| pass.due),
            self.save_at,
            self.tap_follow_up_at,
            self.hydrate_due(hydrated).then_some(now),
            (self.pass.is_none() && active)
                .then_some(self.poll_at)
                .flatten(),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    fn dirty(&self) -> bool {
        self.metadata_dirty
            || self.pending_title.is_some()
            || !self.pending_quotas.is_empty()
            || self.files.values().any(|file| file.dirty)
    }

    fn stage_quotas(
        &mut self,
        source: &str,
        directory: Option<&Path>,
        current: &mut Quotas,
        windows: Windows,
    ) -> bool {
        let mut changed = false;
        for (window, obs) in Window::ALL.into_iter().zip(windows) {
            let Some(obs) = obs else { continue };
            let key = Key {
                agent_kind: source.to_owned(),
                account: quotas::account(directory).into_owned(),
                window,
            };
            if obs.newer_than(current.get(&key).copied()) {
                current.insert(key.clone(), obs);
                self.pending_quotas.insert(key, obs);
                changed = true;
            }
        }
        changed
    }

    fn read_tap(
        &mut self,
        home: &Path,
        uuid: Uuid,
        row: &mut store::Session,
        quotas: &mut Quotas,
    ) -> bool {
        if !tap::supported(&row.agent_kind) {
            return false;
        }
        let previous = observed_model(row).map(str::to_owned);
        let (windows, changed) = self.tap.observe(home, uuid, row);
        if changed
            && previous.as_deref() != observed_model(row)
            && let Some(path) = &row.transcript_path
            && let Some(file) = self.files.get_mut(path)
        {
            file.usage.model_switched(previous.and(row.tap_model_at_ms));
        }
        self.tap_dirty |= changed;
        self.metadata_dirty |= changed;
        let directory = row.vendor_data_dir.as_deref();
        let mut updated = self.stage_quotas(&row.agent_kind, directory, quotas, windows.primary);
        if row.agent_kind == "agy" {
            updated |=
                self.stage_quotas(quotas::AGY_PARTNER, directory, quotas, windows.agy_partner);
        }
        updated || changed
    }
}

impl Session {
    // In-memory identity only. Rendering a toolbar must never stat a transcript.
    pub(super) fn primary_cursor(&self) -> Option<Position> {
        let file = self
            .transcripts
            .files
            .get(self.row.transcript_path.as_deref()?)?;
        if file.rotated {
            return None;
        }
        file.checkpoint()
    }

    pub(super) fn transcript_replaced(&self) -> bool {
        let Some(path) = &self.row.transcript_path else {
            return false;
        };
        self.transcripts
            .files
            .get(path)
            .and_then(File::checkpoint)
            .is_some_and(|pos| fs::symlink_metadata(path).is_ok_and(|meta| !pos.matches(&meta)))
    }

    pub(super) fn token_totals(&self) -> Tokens {
        self.transcripts
            .files
            .values()
            .fold(self.row.retired_usage, |sum, file| sum.plus(file.tokens()))
    }

    fn needs_title(&self) -> bool {
        !self.row.title_is_manual && self.row.title.is_none() && !self.title_scan.is_finished()
    }
}

fn active(session: &Session) -> bool {
    match session.lifecycle() {
        Lifecycle::Running => {
            session.row.transcript_path.is_some() || tap::supported(&session.row.agent_kind)
        }
        Lifecycle::WaitingInput(_) => session.row.transcript_path.is_some(),
        _ => false,
    }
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
    pub(super) fn schedule_title(&mut self, index: usize, now: Instant) {
        let s = &mut self.sessions[index];
        if s.row.transcript_path.is_some()
            && s.needs_title()
            && !s.ended()
            && s.lifecycle() != Lifecycle::Dormant
            && !s.transcripts.hydrate_pending
            && s.transcripts.pass.is_none()
        {
            s.transcripts.request(Mode::Title, now);
        }
    }

    pub(super) fn transcript_binding_changed(&mut self, index: usize, now: Instant) {
        let s = &mut self.sessions[index];
        let (ended, dormant) = (s.ended(), s.lifecycle() == Lifecycle::Dormant);
        let t = &mut s.transcripts;
        t.pass = None;
        t.restored = false;
        t.hydrate_pending = false;
        t.list_at = None;
        for file in t.files.values_mut() {
            file.release_partial();
            file.usage.forget_timing();
        }
        s.row.observed_model = None;
        s.row.observed_model_at_ms = None;
        s.row.context_tokens = None;
        if let Some(path) = &s.row.transcript_path {
            let usage = &mut t.files.entry(path.clone()).or_default().usage;
            usage.model = None;
            usage.model_at_ms = None;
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
        let has_tap = tap::supported(&s.row.agent_kind);
        s.transcripts.tap_follow_up_at = (has_tap
            && matches!(s.lifecycle(), Lifecycle::Ready | Lifecycle::WaitingInput(_)))
        .then_some(now + POLL);
        let pass = boundary && (s.row.transcript_path.is_some() || has_tap);
        if pass {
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
        if has_tap && !pass {
            self.read_session_tap(index);
            let t = &mut self.sessions[index].transcripts;
            if t.tap_dirty || !t.pending_quotas.is_empty() {
                t.save_at = Some(now);
            }
        }
    }

    pub(super) fn transcript_exit(&mut self, index: usize, now: Instant) {
        let s = &mut self.sessions[index];
        let t = &mut s.transcripts;
        t.poll_at = None;
        t.tap_follow_up_at = None;
        if s.row.transcript_path.is_some() || tap::supported(&s.row.agent_kind) {
            t.request(Mode::Exit, now);
        } else if t.dirty() {
            t.save_at = Some(now);
        }
    }

    pub(super) fn stop_transcript(&mut self, index: usize, now: Instant) {
        self.read_session_tap(index);
        let t = &mut self.sessions[index].transcripts;
        let keep_pass = t
            .pass
            .as_ref()
            .is_some_and(|pass| matches!(pass.mode, Mode::Hydrate | Mode::Finish | Mode::Exit));
        if !keep_pass {
            t.pass = None;
            for file in t.files.values_mut() {
                file.release_partial();
            }
        }
        t.poll_at = None;
        t.tap_follow_up_at = None;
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

    pub(super) fn read_session_tap(&mut self, index: usize) {
        let session = &mut self.sessions[index];
        self.push.pending |= session.transcripts.read_tap(
            &self.home,
            session.uuid,
            &mut session.row,
            &mut self.quotas,
        );
    }

    #[cfg(test)]
    pub(super) fn tick_transcripts(&mut self, now: Instant) -> u64 {
        ROUND_BYTES - self.read_transcripts(now).remaining
    }

    pub(super) fn read_transcripts(&mut self, now: Instant) -> ReadRound {
        self.transcript_resume = None;
        let mut round = ReadRound::new();
        let hydrated = !self.hydrating();
        let len = self.sessions.len();
        if len == 0 {
            return round;
        }
        self.transcript_turn %= len;
        let mut archive = Vec::new();
        for _ in 0..len {
            if round.full() {
                self.transcript_resume = Some(Instant::now() + CONTINUE);
                break;
            }
            let index = self.transcript_turn;
            self.transcript_turn = (index + 1) % len;
            let s = &mut self.sessions[index];
            let live = active(s);
            let running = s.lifecycle() == Lifecycle::Running;
            if s.transcripts.hydrate_due(hydrated) {
                s.transcripts.request(Mode::Hydrate, now);
            }
            let scan_title = s.needs_title();
            let foreground = running
                && self.app_active
                && self.system.window_visible
                && self.focused == Some(s.uuid)
                && s.visible
                && !s.displaced
                && !s.replaying;
            let t = &mut s.transcripts;
            let poll_due = t.poll_at.is_some_and(|due| now >= due);
            // A new regular poll or a focus change supersedes extra reads.
            if (!foreground || poll_due)
                && t.pass
                    .as_ref()
                    .is_some_and(|pass| pass.mode == Mode::Poll && pass.continuation)
            {
                t.pass = None;
            }
            if live && t.pass.is_none() && poll_due {
                t.request(Mode::Poll, now);
            }
            let follow_up = t.tap_follow_up_at.is_some_and(|at| now >= at);
            let mut force_save = false;
            if follow_up {
                t.tap_follow_up_at = None;
                self.push.pending |= t.read_tap(&self.home, s.uuid, &mut s.row, &mut self.quotas);
                force_save = t.tap_dirty || !t.pending_quotas.is_empty();
            }
            if let Some(mut pass) = t.pass.take() {
                if now >= pass.due {
                    if pass.mode == Mode::Poll {
                        if !foreground {
                            // Finish the ordinary visit to unvisited subagents.
                            pass.poll_tail = PollTail::Off;
                            pass.again.clear();
                        } else if !pass.started {
                            pass.poll_tail = PollTail::Measure;
                        }
                    }
                    if !follow_up
                        && !pass.started
                        && pass.mode != Mode::Title
                        && (pass.mode != Mode::Poll || running)
                    {
                        self.push.pending |=
                            t.read_tap(&self.home, s.uuid, &mut s.row, &mut self.quotas);
                    }
                    if let Some(path) = &s.row.transcript_path
                        && let Some(kind) = AgentKind::parse(&s.row.agent_kind)
                    {
                        let scanned = t.advance(
                            &mut pass,
                            kind,
                            &s.row,
                            scan_title.then_some(&mut s.title_scan),
                            now,
                            &mut round,
                        );
                        if let Some(title) = scanned.title {
                            t.pending_title = Some(title);
                            force_save = true;
                        }
                        if let Some(file) = t.files.get_mut(path) {
                            let usage = &mut file.usage;
                            let context = (usage.context != 0).then_some(usage.context);
                            if s.row.observed_model != usage.model
                                || s.row.observed_model_at_ms != usage.model_at_ms
                                || s.row.context_tokens != context
                            {
                                s.row.observed_model.clone_from(&usage.model);
                                s.row.observed_model_at_ms = usage.model_at_ms;
                                s.row.context_tokens = context;
                                t.metadata_dirty = true;
                                self.push.pending = true;
                            }
                            let windows = std::mem::take(&mut usage.quotas);
                            self.push.pending |= t.stage_quotas(
                                &s.row.agent_kind,
                                s.row.vendor_data_dir.as_deref(),
                                &mut self.quotas,
                                windows,
                            );
                        }
                        if kind == AgentKind::Pi {
                            let cost = t
                                .files
                                .values()
                                .filter_map(|file| {
                                    file.pi_backfill
                                        .is_none()
                                        .then_some(file.usage.cost_usd)
                                        .flatten()
                                })
                                .reduce(|a, b| a + b)
                                .filter(|total| total.is_finite());
                            if s.row.cost_usd != cost {
                                s.row.cost_usd = cost;
                                t.metadata_dirty = true;
                                self.push.pending = true;
                            }
                        }
                        t.reconcile_speed(&s.row);
                        self.push.pending |= scanned.changed;
                    }
                    if pass.entries.is_some() || !pass.files.is_empty() {
                        pass.due = now.max(Instant::now()) + CONTINUE;
                        t.pass = Some(pass);
                    } else {
                        force_save |= (matches!(pass.mode, Mode::Finish | Mode::Exit)
                            && (!pass.continuation || pass.again.is_empty()))
                            || (!live
                                && !matches!(pass.mode, Mode::Poll | Mode::Title)
                                && pass.again.is_empty());
                        // Keep the regular clock independent of the optional tail.
                        let schedule_poll = match pass.mode {
                            Mode::Title => false,
                            Mode::Poll => !pass.continuation,
                            _ => pass.again.is_empty(),
                        };
                        if live && schedule_poll {
                            t.poll_at =
                                Some(t.poll_at.map_or(now + POLL, |due| due.max(now + POLL)));
                        }
                        if pass.again.is_empty() && pass.mode == Mode::Hydrate {
                            t.hydrate_pending = false;
                        }
                        if !pass.again.is_empty() {
                            pass.files = std::mem::take(&mut pass.again);
                            let delay = if std::mem::take(&mut pass.retry_read) {
                                POLL
                            } else {
                                CONTINUE
                            };
                            pass.due = now.max(Instant::now()) + delay;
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
                // If usage has reached EOF while the title scan still has bytes,
                // a restart at that checkpoint would only stat the file.
                if let Some(pass) = t.pass.as_ref().filter(|pass| pass.waiting_for_title) {
                    t.save_at = Some(pass.due);
                } else if Instant::now() >= round.deadline {
                    t.save_at = Some(now.max(Instant::now()) + CONTINUE);
                } else if let Err(error) = self.save_transcript(index, now) {
                    self.warn(error.into());
                }
            }
            if self.sessions[index].row.closing {
                archive.push(index);
            }
        }
        archive.sort_unstable_by(|a, b| b.cmp(a));
        for index in archive {
            if let Err(error) = self.try_archive_closed(index) {
                self.warn(error);
            }
        }
        #[cfg(test)]
        assert!(round.read.values().all(|&bytes| bytes <= FILE_BYTES));
        round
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
                cost_usd: file.usage.cost_usd,
            })
        });
        let apply_title = !s.row.title_is_manual && s.row.title.is_none();
        t.save_at = Some(now + SAVE_INTERVAL);
        self.store.save_transcripts(
            &s.row,
            t.pending_title.as_deref().filter(|_| apply_title),
            writes,
            &t.pending_quotas,
        )?;
        for file in t.files.values_mut() {
            file.dirty = false;
        }
        if let Some(title) = t.pending_title.take().filter(|_| apply_title) {
            s.row.title = Some(title);
            self.push.pending = true;
        }
        t.metadata_dirty = false;
        t.tap_dirty = false;
        t.pending_quotas.clear();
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
        row: &store::Session,
        mut title_scan: Option<&mut TitleScan>,
        now: Instant,
        round: &mut ReadRound,
    ) -> Scanned {
        let main = row.transcript_path.as_deref().expect("bound transcript");
        if !pass.started {
            pass.started = true;
            pass.files.push_back(main.to_owned());
            if pass.mode != Mode::Title
                && kind == AgentKind::Claude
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
                if Instant::now() >= round.deadline {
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
        let mut scanned = Scanned::default();
        let mut deferred = VecDeque::new();
        let mut parent_verified = None;
        while !round.full() {
            let Some(path) = pass.files.pop_front() else {
                break;
            };
            let mut budget = round.limit(&path);
            if budget == 0 {
                deferred.push_back(path);
                continue;
            }
            let primary = path == main;
            // A replacement can bring its own subagents directory. Consult
            // the main cursor after the primary read, once per read round.
            if self.restored
                && !primary
                && self.files.get(&path).and_then(File::checkpoint).is_none()
                && !*parent_verified.get_or_insert_with(|| {
                    self.files
                        .get(main)
                        .and_then(File::checkpoint)
                        .is_some_and(|saved| {
                            fs::symlink_metadata(main).is_ok_and(|meta| saved.matches(&meta))
                        })
                })
            {
                continue;
            }
            let file = self.files.entry(path.clone()).or_default();
            if pass.mode == Mode::Hydrate && !pass.continuation {
                #[cfg(test)]
                {
                    file.probes += 1;
                }
                match file.lines.needs_read(Path::new(&path), file.checkpoint()) {
                    Ok(true) => (),
                    Ok(false) => continue,
                    Err(_) => {
                        pass.retry_read = true;
                        pass.again.push_back(path);
                        continue;
                    }
                }
            }
            // Open once for both title and usage. A daemon can report Exit
            // before Hydrate, and the file can change between read rounds.
            let mut input = match checked_transcript(Path::new(&path)) {
                Ok(file) => file,
                Err(error) => {
                    if pass.mode == Mode::Hydrate && !crate::agents::lines::unavailable(&error) {
                        pass.retry_read = true;
                        pass.again.push_back(path);
                    }
                    continue;
                }
            };
            let tail = if primary {
                match pass.poll_tail {
                    PollTail::Off => None,
                    PollTail::Measure => input.metadata().ok().map(|meta| {
                        let end = Position {
                            dev: meta.dev(),
                            inode: meta.ino(),
                            offset: meta.len(),
                        };
                        pass.poll_tail = PollTail::Until(end);
                        end
                    }),
                    PollTail::Until(end) => {
                        if !input.metadata().is_ok_and(|meta| end.matches(&meta)) {
                            continue;
                        }
                        Some(end)
                    }
                }
            } else {
                None
            };
            if self.restored {
                let checkpoint = file.checkpoint();
                let changed = checkpoint
                    .is_some_and(|saved| !input.metadata().is_ok_and(|meta| saved.matches(&meta)));
                // Only an attached live session may rotate its transcript.
                // An old binding without a cursor also needs positive proof.
                if changed && (pass.mode != Mode::Poll || row.pid.is_none()) {
                    continue;
                }
                if primary && (changed || checkpoint.is_none()) {
                    let Some(id) = row.vendor_session_id.as_deref() else {
                        continue;
                    };
                    let verified = matches_recovery(
                        kind,
                        Path::new(&path),
                        (&input).take(budget),
                        id,
                        &row.cwd,
                    );
                    let charged = input.stream_position().unwrap_or(budget).min(budget);
                    round.consume(&path, charged);
                    budget -= charged;
                    if !verified {
                        continue;
                    }
                }
            }
            let title_only = pass.mode == Mode::Title;
            // A saved usage cursor at EOF suppresses the next hydration.
            // Let the title scan advance too, charging both readers to the
            // shared budget and capping each at the original end.
            let mut title_budget = if title_only { budget } else { budget / 2 };
            if let (Some(end), Some(scan)) = (tail, title_scan.as_deref()) {
                title_budget = title_budget.min(end.offset - scan.read_offset(end));
            }
            let title_batch = if primary && title_budget > 0 {
                title_scan
                    .as_deref_mut()
                    .map(|scan| scan.read_bounded(kind, &input, title_budget, Some(round.deadline)))
                    .unwrap_or_default()
            } else {
                Default::default()
            };
            round.consume(&path, title_batch.read);
            let mut more = title_batch.more;
            if title_batch.result.is_some() {
                scanned.title = title_batch.result;
                pass.waiting_for_title = false;
            }
            if !title_only {
                if !round.full() {
                    let was = file.lines.position();
                    let tokens = file.tokens();
                    let rate = file.usage.rate();
                    #[cfg(test)]
                    {
                        file.reads += 1;
                    }
                    let mut reset = false;
                    let mut usage_budget = budget - title_batch.read;
                    if let Some(end) = tail {
                        // A restored usage checkpoint can lead the title scan.
                        // Never let a foreground catch-up save past an unread title.
                        let limit = if title_batch.more
                            && let Some(scan) = title_scan.as_deref()
                        {
                            scan.read_offset(end)
                        } else {
                            end.offset
                        };
                        usage_budget =
                            usage_budget.min(limit.saturating_sub(file.lines.read_offset(end)));
                    }
                    let batch = file.lines.read_file::<()>(
                        &input,
                        usage_budget,
                        MAX_TRANSCRIPT_LINE,
                        Some(round.deadline),
                        |event| {
                            match event {
                                LineEvent::Reset => {
                                    file.usage = Usage::default();
                                    reset = true;
                                }
                                LineEvent::Line(line) => file.usage.observe(kind, line, primary),
                                LineEvent::Skipped => file.usage.skipped_line(kind),
                            }
                            ControlFlow::Continue(())
                        },
                    );
                    let position = file.lines.position();
                    let backfill_finished = file.pi_backfill.is_some_and(|(saved, _)| {
                        position.is_some_and(|new| {
                            !batch.failed
                                && ((new.dev, new.inode) != (saved.dev, saved.inode)
                                    || new.offset >= saved.offset
                                    || !batch.more)
                        })
                    });
                    if backfill_finished {
                        file.pi_backfill = None;
                    }
                    file.rotated |= reset;
                    scanned.changed |= tokens != file.tokens()
                        || (primary
                            && (rate != file.usage.rate()
                                || reset
                                || (was.is_none() && position.is_some())));
                    file.dirty |= file.pi_backfill.is_none()
                        && (reset || backfill_finished || was != position);
                    round.consume(&path, batch.read);
                    if let Some(end) = tail
                        && (batch.consumed != 0 || title_batch.consumed != 0)
                        && !reset
                        && !batch.failed
                        && file.lines.read_offset(end) < end.offset
                    {
                        pass.again.push_back(path.clone());
                    }
                    if primary && pass.mode != Mode::Poll {
                        pass.waiting_for_title = title_batch.more && !batch.more && !batch.failed;
                    }
                    if pass.mode == Mode::Hydrate && batch.failed {
                        pass.retry_read = true;
                        more = true;
                    }
                    more |= batch.more;
                } else {
                    more = true;
                }
            }
            if more && pass.mode != Mode::Poll {
                pass.again.push_back(path);
            }
        }
        pass.files.extend(deferred);
        scanned
    }
}

#[cfg(test)]
mod tests;

use super::{
    reconcile::{GitJob, Inventory},
    snapshot::Push,
    *,
};
use anyoned::protocol::Exit;
use std::{
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub(super) fn uuid_text(uuid: &Uuid) -> &str {
    std::str::from_utf8(uuid.as_bytes()).expect("protocol UUID is ASCII")
}

pub(super) fn db_path(path: &Path) -> Result<&str, Error> {
    path.to_str()
        .filter(|path| !path.contains('\0'))
        .ok_or(Error::Invalid)
}

fn since_epoch() -> Result<Duration, Error> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| Error::Store(store::Error::InvalidClock))
}

pub(super) fn dispatch_time() -> Result<i64, Error> {
    i64::try_from(since_epoch()?.as_micros()).map_err(|_| Error::Store(store::Error::InvalidClock))
}

pub(super) fn now() -> Result<i64, Error> {
    i64::try_from(since_epoch()?.as_millis()).map_err(|_| Error::Store(store::Error::InvalidClock))
}

pub(super) struct Session {
    pub uuid: Uuid,
    pub row: store::Session,
    pub core_id: Option<u64>,
    pub replaying: bool,
    /// Present only after a completed replay of this attachment.
    pub replay_truncated: Option<bool>,
    pub remote: Option<Size>,
    pub uuid_released: bool,
    pub close_ticket: Option<u64>,
    pub archive_retry_at: Option<Instant>,
    pub remaining_processes: bool,
    pub workers: Option<Vec<crate::observe::processes::Fingerprint>>,
    pub terminal_sid: Option<i32>,
    pub exit_screen_empty: bool,
    pub check_exit_screen: bool,
    pub visible: bool,
    pub displaced: bool,
    pub queued_launch: Option<Box<git::LaunchDirectory>>,
    pub agy_auth_grace: Option<Instant>,
    pub pending_auth: Option<(io::StatusChange, bool)>,
    pub read_version: u64,
    pub vendor_lookup: metadata::VendorLookup,
    pub title_scan: crate::agents::TitleScan,
    pub terminal_title: Option<String>,
    pub shell: shell::Shell,
    pub transcripts: transcripts::Transcripts,
}

impl Session {
    pub(super) fn new(uuid: Uuid, row: store::Session) -> Self {
        let agy_auth_grace = Self::saved_auth_grace(&row);
        Self {
            uuid,
            row,
            core_id: None,
            replaying: false,
            replay_truncated: None,
            remote: None,
            uuid_released: false,
            close_ticket: None,
            archive_retry_at: None,
            remaining_processes: false,
            workers: None,
            terminal_sid: None,
            exit_screen_empty: false,
            check_exit_screen: false,
            visible: false,
            displaced: false,
            queued_launch: None,
            agy_auth_grace,
            pending_auth: None,
            read_version: 1,
            vendor_lookup: metadata::VendorLookup::default(),
            title_scan: crate::agents::TitleScan::default(),
            terminal_title: None,
            shell: shell::Shell::default(),
            transcripts: transcripts::Transcripts::default(),
        }
    }

    pub(super) fn saved_auth_grace(row: &store::Session) -> Option<Instant> {
        if row.agent_kind != "agy" || Lifecycle::from_row(row) != Lifecycle::Starting {
            return None;
        }
        let grace = Duration::from_secs(1);
        let started =
            UNIX_EPOCH.checked_add(Duration::from_micros(row.pid_started_at?.try_into().ok()?))?;
        let remaining = started
            .checked_add(grace)?
            .duration_since(SystemTime::now())
            .ok()?;
        Some(Instant::now() + remaining.min(grace))
    }

    pub(super) fn lifecycle(&self) -> Lifecycle {
        if self.row.closing {
            return Lifecycle::Closing;
        }
        Lifecycle::from_row(&self.row)
    }

    /// A session UUID can be reused by recovery. Bind an exit action to
    /// the dispatch the user actually saw, never to a later process.
    pub(super) fn finished_run(&self) -> Option<i64> {
        let row = &self.row;
        if !self.ended()
            || row.closing
            || row.pid.is_some()
            || row.spawn_uncertain
            || (row.last_error.is_some()
                && row.last_exit_code.is_none()
                && row.last_exit_signal.is_none())
        {
            return None;
        }
        Some(self.run_us())
    }

    pub(super) fn run_us(&self) -> i64 {
        self.row
            .dispatched_at
            .unwrap_or_else(|| self.row.created_at.saturating_mul(1000))
            .max(1)
    }

    pub(super) fn readable(&self) -> bool {
        !self.row.closing
            && !self.replaying
            && !self.displaced
            && (!self.check_exit_screen || self.remaining_processes)
            && self.lifecycle() != Lifecycle::Dormant
            && ((self.visible && self.core_id.is_some())
                || (self.finished_run().is_some()
                    && (self.exit_screen_empty
                        || (self.remote.is_none() && self.core_id.is_none()))))
    }

    pub(super) fn has_background_work(&self) -> bool {
        self.remaining_processes
            || self
                .workers
                .as_ref()
                .is_some_and(|workers| !workers.is_empty())
    }

    pub(super) fn ended(&self) -> bool {
        matches!(self.row.state.as_str(), "Exited")
            || (self.row.state == "Error" && self.row.pid.is_none())
    }
}

pub(super) struct State {
    pub store: store::Store,
    pub runtime: Arc<Runtime>,
    pub mailbox: Arc<Mailbox>,
    pub home: PathBuf,
    pub tap_executable: Option<PathBuf>,
    pub events: Arc<Events>,
    pub projects: Vec<store::Project>,
    pub profiles: Vec<store::LaunchProfile>,
    // Reject a picker opened before an edit or a delete/recreate with the same ID.
    pub profiles_revision: u64,
    pub sessions: Vec<Session>,
    pub has_archived_sessions: bool,
    pub history_revision: u64,
    pub inspections: history::Inspections,
    pub quotas: store::quotas::Quotas,
    pub focused: Option<Uuid>,
    pub app_active: bool,
    pub reading_window_visible: bool,
    pub reader: Option<Reading>,
    pub foreground: Vec<(Instant, Option<Uuid>)>,
    pub activity_delivered: Option<Instant>,
    pub hydrated: Option<env::Hydrated>,
    pub environment_refresh: Option<(bool, u64)>,
    hydration: Option<JoinHandle<()>>,
    awaiting_hydration: VecDeque<(CommandId, Uuid)>,
    pub git_thread: Option<(GitJob, JoinHandle<()>)>,
    pub git_pending: VecDeque<(GitJob, PathBuf)>,
    pub directory_preview: Option<(CommandId, i64, Box<git::LaunchDirectory>)>,
    pub git_changes: git_changes::Changes,
    pub excerpt: excerpt::Reader,
    pub inventory: Inventory,
    pub closing: super::closing::Closing,
    pub daemon_restart: Option<daemon_update::DaemonRestart>,
    pub attachments: attach::Attachments,
    pub recovery: Option<recovery::Recovery>,
    pub spawning: Option<commands::Launch>,
    pub launch_review: Option<(CommandId, commands::ReviewedLaunch)>,
    pub subcalls: subcalls::Observer,
    pub system: system::Telemetry,
    pub companion: Option<super::companion::Companion>,
    #[cfg(test)]
    pub scan_session: fn(&[u8]) -> std::io::Result<crate::observe::SessionProcess>,
    pub push: Push,
    pub transcript_turn: usize,
    pub transcript_resume: Option<Instant>,
}

impl State {
    pub(super) fn new(
        store: store::Store,
        mut model: store::Workspace,
        runtime: Arc<Runtime>,
        mailbox: Arc<Mailbox>,
        home: PathBuf,
        events: Arc<Events>,
    ) -> Self {
        let hydrated = env::cached_at(&home);
        let state = Self {
            store,
            runtime,
            mailbox,
            home,
            tap_executable: None,
            events,
            hydrated,
            environment_refresh: None,
            hydration: None,
            awaiting_hydration: VecDeque::new(),
            projects: model.projects,
            profiles: model.profiles,
            profiles_revision: 1,
            sessions: model
                .sessions
                .into_iter()
                .filter_map(|row| {
                    let uuid = Uuid::new(row.id.as_bytes().try_into().ok()?)?;
                    let mut session = Session::new(uuid, row);
                    let files = model
                        .transcripts
                        .remove(&session.row.id)
                        .unwrap_or_default();
                    session.transcripts.restore(&session.row, files);
                    Some(session)
                })
                .collect(),
            quotas: model.quotas,
            has_archived_sessions: model.has_archived_sessions,
            history_revision: 0,
            inspections: history::Inspections::default(),
            focused: None,
            app_active: false,
            reading_window_visible: false,
            reader: None,
            foreground: Vec::new(),
            activity_delivered: None,
            git_thread: None,
            git_pending: VecDeque::new(),
            directory_preview: None,
            git_changes: git_changes::Changes::default(),
            excerpt: excerpt::Reader::default(),
            inventory: Inventory::default(),
            closing: super::closing::Closing::default(),
            daemon_restart: None,
            attachments: attach::Attachments::default(),
            recovery: None,
            spawning: None,
            launch_review: None,
            subcalls: subcalls::Observer::default(),
            system: system::Telemetry::default(),
            companion: None,
            #[cfg(test)]
            scan_session: crate::observe::session_process,
            push: Push::default(),
            transcript_turn: 0,
            transcript_resume: None,
        };
        super::tap::remove_orphans(&state.home, &state.sessions);
        state
    }

    pub(super) fn start_hydration(&mut self, hydrate: Box<Hydrate>) {
        let home = self.home.clone();
        let mailbox = self.mailbox.clone();
        match thread::Builder::new()
            .name("anyone-env".into())
            .spawn(move || {
                let start = Instant::now();
                let result = io::utility_qos()
                    .ok()
                    .and_then(|()| hydrate(&home, &|| mailbox.is_stopped()).ok());
                let ms = start.elapsed().as_millis().try_into().unwrap_or(u64::MAX);
                let _ = mailbox.send(Message::Hydrated(result.map(Box::new), ms));
            }) {
            Ok(thread) => self.hydration = Some(thread),
            Err(error) => {
                self.environment_refresh = Some((false, 0));
                self.warn(error.into());
            }
        }
    }

    pub(super) fn finish_hydration(&mut self, result: Option<Box<env::Hydrated>>, ms: u64) {
        self.environment_refresh = Some((result.is_some(), ms));
        self.push.pending = true;
        if let Some(thread) = self.hydration.take() {
            let _ = thread.join();
        }
        if let Some(hydrated) = result {
            self.hydrated = Some(*hydrated);
        }
        self.wake_recovery_after_hydration();
        for (request, uuid) in self.awaiting_hydration.drain(..) {
            let _ = self.mailbox.send(Message::Launch(request, uuid));
        }
    }

    pub(super) fn hydrating(&self) -> bool {
        self.hydration.is_some()
    }

    pub(super) fn reject_pending_launches_for_update(&mut self) {
        self.cancel_launch_checks_for_update();
        for (request, uuid) in std::mem::take(&mut self.awaiting_hydration) {
            self.reject_launch_for_update(request, uuid);
        }
    }

    pub(super) fn run(&mut self, hydrate: Option<Box<Hydrate>>) {
        if let Some(hydrate) = hydrate {
            self.start_hydration(hydrate);
        }
        self.list_sessions();
        let mut deferred = VecDeque::new();
        while !self.mailbox.is_stopped() {
            // Honor selections received during List before filling an idle slot.
            self.tick_daemon_restart(Instant::now());
            let allow_attach = self.daemon_restart.is_none()
                && (!self.attachments.has_work()
                    || !(deferred.iter().any(Message::is_focus)
                        || self.mailbox.has_pending_focus()));
            self.tick_attach(allow_attach);
            if !self.listing()
                && self
                    .auth_deadline()
                    .is_some_and(|due| Instant::now() >= due)
            {
                self.tick_auth();
            }
            // A delayed restart can cancel a later dormant focus. Give
            // ordered commands their turn before reusing the launch slot.
            if !self.listing()
                && deferred.is_empty()
                && self
                    .recovery_deadline()
                    .is_some_and(|due| Instant::now() >= due)
            {
                self.tick_recovery();
            }
            if !self.listing()
                && self
                    .vendor_deadline()
                    .is_some_and(|due| Instant::now() >= due)
            {
                self.tick_vendor_lookup(Instant::now());
            }
            let now = Instant::now();
            if self.system.tick(now) {
                self.push.pending = true;
            }
            self.tick_git_changes(now);
            self.check_excerpt();
            let reads = (!self.listing()
                && self.transcript_deadline(now).is_some_and(|due| due <= now))
            .then(|| self.read_transcripts(now));
            if !self.listing() && self.archive_retry_deadline().is_some_and(|due| due <= now) {
                self.retry_archives(now);
            }
            if self.shell_deadline().is_some_and(|due| due <= now) {
                self.tick_shells(now);
            }
            if self.subcall_deadline(now).is_some_and(|due| due <= now) {
                self.tick_subcalls(now, reads);
            }
            if !self.listing() && self.daemon_restart.is_none() && self.spawning.is_none() {
                self.tick_finish();
            }
            if self
                .push
                .deadline()
                .is_some_and(|due| Instant::now() >= due)
            {
                self.push_snapshot();
            }
            if self
                .list_deadline()
                .is_some_and(|due| Instant::now() >= due)
            {
                self.list_sessions();
            }
            let deadline = self
                .push
                .deadline()
                .into_iter()
                .chain(self.daemon_restart_deadline())
                .chain(self.system.deadline())
                .chain(self.list_deadline())
                .chain(
                    (!self.listing())
                        .then(|| self.archive_retry_deadline())
                        .flatten(),
                )
                .chain(self.attach_deadline(allow_attach))
                .chain(self.git_changes.deadline(self.git_thread.is_some()))
                .chain(self.shell_deadline())
                .chain(self.subcall_deadline(Instant::now()))
                .chain(
                    (!self.listing())
                        .then(|| self.transcript_deadline(Instant::now()))
                        .flatten(),
                )
                .chain((!self.listing()).then(|| self.auth_deadline()).flatten())
                .chain((!self.listing()).then(|| self.vendor_deadline()).flatten())
                .chain(
                    (!self.listing() && deferred.is_empty())
                        .then(|| self.recovery_deadline())
                        .flatten(),
                )
                .min();
            // Preserve dispatch order and keep a priority Close from
            // overtaking its Spawn. Other terminals continue to progress.
            let waits_for_spawn = |message: &Message| {
                self.spawning.as_ref().is_some_and(|launch| {
                    matches!(message, Message::Launch(..) | Message::Command(_, Action::RestartDaemon { .. }))
                        || matches!(message, Message::Command(_, Action::CloseSession(uuid)) if *uuid == launch.uuid)
                })
            };
            let ready = if self.listing() {
                None
            } else if self.spawning.is_some() {
                deferred
                    .iter()
                    .position(|m| !waits_for_spawn(m))
                    .and_then(|i| deferred.remove(i))
            } else {
                deferred.pop_front()
            };
            let from_inbox = ready.is_none();
            let message = match ready {
                Some(message) => message,
                None => {
                    let received = self.mailbox.receive(deadline);
                    #[cfg(test)]
                    if let Ok(message) = &received {
                        super::tests::benchmark::idle_receive(message.is_none());
                    }
                    match received {
                        Ok(Some(message)) => message,
                        Ok(None) => continue,
                        Err(_) => break,
                    }
                }
            };
            if waits_for_spawn(&message) {
                deferred.push_back(message);
                continue;
            }
            if self.daemon_restart.is_some() {
                match message {
                    Message::Command(request, ref action)
                        if action.blocked_during_daemon_update() =>
                    {
                        self.complete(request, Err(Error::DaemonUpdating));
                        continue;
                    }
                    Message::Launch(request, uuid) => {
                        self.reject_launch_for_update(request, uuid);
                        continue;
                    }
                    _ => (),
                }
            }
            // A first spawn can precede the scheduled inventory refresh. Let
            // a click expedite that one List, but never loop on List failure.
            if from_inbox
                && matches!(message, Message::Command(_, Action::VisitNotification(..)))
                && !self.inventory.known
                && self.list_deadline().is_some()
            {
                self.list_sessions();
            }
            // A click withdrawn behind the barrier must not momentarily
            // publish a stale focus when the list arrives.
            if let Message::Command(request, Action::WithdrawNotification(id)) = message {
                if let Some(pos) = deferred.iter().position(|m| {
                    matches!(m, Message::Command(queued, Action::VisitNotification(..)) if *queued == id)
                }) {
                    deferred.remove(pos);
                    self.complete(id, Err(Error::Invalid));
                    self.complete(request, Ok(Outcome::Done));
                    continue;
                }
                if self.attachments.pending_visit(id) {
                    self.command(request, Action::WithdrawNotification(id));
                    continue;
                }
            }
            // Preferences must be able to stop sampling or withdraw an
            // automatic archive while the daemon is preparing its List.
            let message = match message {
                Message::Command(request, action @ Action::SetWindowVisible(visible, at)) => {
                    self.command(request, action);
                    // Only telemetry may overtake List. Apply the same window
                    // event in order with reader grants, revocations and output.
                    Message::ReadingWindow(visible, at)
                }
                Message::Command(
                    request,
                    action @ (Action::SetSystemMetrics(_) | Action::SetAutoArchive(_)),
                ) => {
                    self.command(request, action);
                    continue;
                }
                other => other,
            };
            if self.listing()
                && let Message::Command(request, Action::FinishExited(ref runs, reopen)) = message
                && self.closing.claim_automatic(request, runs, reopen)
            {
                continue;
            }
            // Keep final exits for closing sessions in socket order. The next
            // List can already omit their UUID and allow the row to be archived.
            let closing_exit = matches!(&message, Message::Summary(id, summary)
                if !summary.io_error && summary.exit.is_some()
                    && self.sessions.iter().any(|s| s.core_id == Some(*id) && s.row.closing));
            // Other commands and summaries still wait for the List barrier.
            if self.listing()
                && !closing_exit
                && matches!(
                    message,
                    Message::Command(..)
                        | Message::ReadingWindow(..)
                        | Message::Launch(..)
                        | Message::Summary(..)
                        | Message::Remote(io::RemoteEvent::ReplayReset(_))
                        | Message::Remote(io::RemoteEvent::ActivityDelivered(_))
                )
            {
                deferred.push_back(message);
                continue;
            }
            match message {
                Message::Command(request, command) => self.command(request, command),
                Message::ReadingWindow(visible, at) => self.set_reading_window(visible, at),
                Message::Launch(request, uuid) => {
                    if self.hydrated.is_none() && self.hydration.is_some() {
                        self.awaiting_hydration.push_back((request, uuid));
                    } else if let Err(error) = self.launch(request, uuid) {
                        self.complete(request, Err(error));
                    }
                }
                Message::SpawnResult(request, result) => self.spawn_result(request, result),
                Message::Hydrated(result, ms) => self.finish_hydration(result, ms),
                Message::Inspected(request, report) => self.inspected(request, report),
                Message::ProjectResolved(result) => self.project_resolved(result),
                Message::FileRead(request, result) => self.preview_finished(request, result),
                Message::ExcerptReady(request, turns) => self.excerpt_ready(request, &turns),
                Message::ExcerptEnded(request, reason) => self.excerpt_ended(request, reason),
                Message::WithdrawExcerpt(request, notify) => {
                    self.stop_excerpt(request);
                    if notify {
                        (self.events)(Event::Excerpt {
                            request,
                            result: Err(ExcerptProblem::Changed),
                        });
                    }
                }
                Message::ChangesCollected(project, result) => {
                    self.changes_collected(project, result)
                }
                Message::Sessions(result) => self.listed(result),
                Message::Remote(event) => self.remote_event(event),
                Message::RuntimeFailed => {
                    if let Some(launch) = &self.spawning {
                        self.spawn_result(launch.request, Err(io::SpawnError::Uncertain));
                    }
                    self.inventory.listing = false;
                    self.finish_list_failed();
                    self.inventory.due = None;
                    self.inventory.known = false;
                    self.invalidate_uuid_releases();
                    self.finish_daemon_restart(Err(Error::Runtime(RuntimeError::System)));
                    self.warn(Error::Runtime(RuntimeError::System));
                }
                Message::Detached(id) => {
                    if let Some(session) = self.sessions.iter_mut().find(|s| s.core_id == Some(id))
                        && !session.row.closing
                    {
                        session.displaced = true;
                        session.replaying = false;
                        session.pending_auth = None;
                        self.push.pending = true;
                        if let Some(pid) = session.row.pid {
                            let _ = self.runtime.watch_exit(session.uuid, pid as i32);
                        }
                        let uuid = session.uuid;
                        self.warn(Error::SessionDisplaced(uuid));
                    }
                    self.attach_interrupted(id);
                }
                Message::Summary(id, summary) => {
                    if let Err(error) = self.summary(id, &summary) {
                        self.warn(error);
                    }
                }
            }
        }
    }

    pub(super) fn warn(&self, error: Error) {
        (self.events)(Event::Warning(error));
    }

    pub(super) fn complete(&self, request: CommandId, result: Result<Outcome, Error>) {
        (self.events)(Event::Command { request, result });
    }

    pub(super) fn index(&self, uuid: Uuid) -> Result<usize, Error> {
        self.sessions
            .iter()
            .position(|s| s.uuid == uuid)
            .ok_or(Error::NotFound)
    }

    pub(super) fn insert_ordered_session(&mut self, session: Session) -> usize {
        let key = (session.row.created_at, session.uuid);
        let index = self
            .sessions
            .partition_point(|s| (s.row.created_at, s.uuid) < key);
        self.sessions.insert(index, session);
        index
    }

    fn summary(&mut self, id: u64, summary: &Summary) -> Result<(), Error> {
        let Some(index) = self.sessions.iter().position(|s| s.core_id == Some(id)) else {
            return Ok(());
        };
        if summary.replay_baseline || summary.io_error || summary.exit.is_some() {
            let s = &mut self.sessions[index];
            s.replaying = false;
            if summary.replay_baseline {
                s.replay_truncated = summary.replay_truncated;
                self.push.pending = true;
            }
        }
        self.observe_shell(index, summary);
        if summary.io_error {
            // A lost transport is not a process exit.
            let _ = self.runtime.release(id);
            self.sessions[index].core_id = None;
            self.sessions[index].pending_auth = None;
            self.push.pending = true;
            if !self.sessions[index].row.closing {
                self.schedule_list();
            }
            self.attach_interrupted(id);
        } else {
            self.update_terminal_title(index, summary);
            if let Err(error) = self.apply_statuses(index, summary) {
                self.warn(error);
            }
            if let Err(error) = self.apply_terminal_notification(index, summary) {
                self.warn(error);
            }
            if let Some(exit) = summary.exit {
                // List can precede attachment. Only an ordered exit after
                // replay may inspect the grid. A writer may still own the
                // slave, so leave its active screen untouched until drained.
                let s = &mut self.sessions[index];
                s.check_exit_screen = !s.row.closing && s.row.agent_kind != "shell";
                if !s.row.closing
                    && (self.inventory.release_exited || self.inventory.daemon_outdated())
                {
                    self.inventory.due = Some(Instant::now());
                } else {
                    self.finish_exit_screen(index);
                }
                self.exited(index, exit)?;
            }
            if summary.replay_baseline || summary.exit.is_some() {
                self.attach_replay_finished(id);
            }
        }
        Ok(())
    }

    pub(super) fn finish_exit_screen(&mut self, index: usize) {
        let s = &mut self.sessions[index];
        if s.remaining_processes || !s.check_exit_screen {
            return;
        }
        let Some(id) = s.core_id else { return };
        s.check_exit_screen = false;
        s.exit_screen_empty = self.runtime.exit_screen_empty(id).unwrap_or(false);
        if s.visible && !s.exit_screen_empty {
            (self.events)(Event::Io {
                id,
                event: IoEvent::Dirty,
            });
        }
        self.push.pending = true;
    }

    pub(super) fn exited(&mut self, index: usize, exit: Exit) -> Result<(), Error> {
        let newly_ended = !self.sessions[index].ended();
        self.lookup_vendor_on_exit(index);
        let s = &mut self.sessions[index];
        let (code, signal) = match exit {
            Exit::Code(code) => (Some(code), None),
            Exit::Signal(signal) => (None, Some(signal)),
            Exit::Unknown => (None, None),
        };
        let error = if s.row.closing {
            None
        } else {
            match exit {
                Exit::Code(code) if code != 0 => Some(format!("退出码 {code}")),
                Exit::Signal(signal) => Some(format!("信号 {signal}")),
                _ => None,
            }
        };
        let lifecycle = if error.is_some() {
            Lifecycle::Error
        } else {
            Lifecycle::Exited
        };
        if s.row.state != lifecycle.as_str()
            || s.row.last_error != error
            || (s.row.last_exit_code, s.row.last_exit_signal) != (code, signal)
            || s.row.pid.is_some()
            || s.row.pid_started_at.is_some()
            || s.row.spawn_uncertain
        {
            let last_active_at = now()?;
            let unread = s.row.unread || (newly_ended && error.is_some());
            self.store.record_exit(
                &s.row.id,
                store::SessionStatus {
                    state: lifecycle.as_str(),
                    unread,
                    last_active_at,
                },
                code,
                signal,
                error.as_deref(),
            )?;
            s.row.state = lifecycle.as_str().into();
            if newly_ended {
                s.read_version += 1;
            }
            s.row.unread = unread;
            s.row.last_active_at = last_active_at;
            s.row.last_exit_code = code;
            s.row.last_exit_signal = signal;
            s.row.last_error = error;
            s.row.pid = None;
            s.row.pid_started_at = None;
            s.row.spawn_uncertain = false;
            self.subcalls.request_scan();
            self.push.pending = true;
        }
        s.pending_auth = None;
        let closing = s.row.closing;
        if newly_ended {
            self.closing.observe_agent_exit(s);
            self.git_changes
                .request(s.row.project_id, None, Instant::now());
            self.transcript_exit(index, Instant::now());
        }
        if newly_ended && !closing && self.inventory.daemon_outdated() {
            self.schedule_list();
        }
        self.try_archive_closed(index)
    }
}

impl Drop for State {
    fn drop(&mut self) {
        self.mailbox.stop();
        if let Some(thread) = self.hydration.take() {
            let _ = thread.join();
        }
        if let Some((_, thread)) = self.git_thread.take() {
            let _ = thread.join();
        }
    }
}

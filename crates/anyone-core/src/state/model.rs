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
    pub remote: Option<Size>,
    pub visible: bool,
    pub displaced: bool,
    pub queued_launch: bool,
    pub agy_auth_grace: Option<Instant>,
    pub pending_auth: Option<(io::StatusChange, bool)>,
    pub last_viewed: Option<Instant>,
    pub vendor_lookup: metadata::VendorLookup,
    pub title_scan: crate::agents::TitleScan,
    pub terminal_title: Option<String>,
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
            remote: None,
            visible: false,
            displaced: false,
            queued_launch: false,
            agy_auth_grace,
            pending_auth: None,
            last_viewed: None,
            vendor_lookup: metadata::VendorLookup::default(),
            title_scan: crate::agents::TitleScan::default(),
            terminal_title: None,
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
    pub sessions: Vec<Session>,
    pub has_archived_sessions: bool,
    pub history_revision: u64,
    pub quotas: store::quotas::Quotas,
    pub focused: Option<Uuid>,
    pub app_active: bool,
    pub foreground: Vec<(Instant, Option<Uuid>)>,
    pub activity_delivered: Option<Instant>,
    pub hydrated: Option<env::Hydrated>,
    pub environment_refresh: Option<(bool, u64)>,
    hydration: Option<JoinHandle<()>>,
    awaiting_hydration: VecDeque<(CommandId, Uuid)>,
    pub git_thread: Option<(GitJob, JoinHandle<()>)>,
    pub git_pending: VecDeque<(GitJob, PathBuf)>,
    pub git_changes: git_changes::Changes,
    pub inventory: Inventory,
    pub daemon_restart: Option<daemon_update::DaemonRestart>,
    pub attachments: attach::Attachments,
    pub recovery: Option<recovery::Recovery>,
    pub subcalls: subcalls::Observer,
    pub system: system::Telemetry,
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
            focused: None,
            app_active: false,
            foreground: Vec::new(),
            activity_delivered: None,
            git_thread: None,
            git_pending: VecDeque::new(),
            git_changes: git_changes::Changes::default(),
            inventory: Inventory::default(),
            daemon_restart: None,
            attachments: attach::Attachments::default(),
            recovery: None,
            subcalls: subcalls::Observer::default(),
            system: system::Telemetry::default(),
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
            if !self.listing()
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
            if !self.listing() && self.transcript_deadline(now).is_some_and(|due| due <= now) {
                self.tick_transcripts(now);
            }
            if self.subcall_deadline(now).is_some_and(|due| due <= now) {
                self.tick_subcalls(now);
            }
            if self
                .push
                .deadline()
                .is_some_and(|due| Instant::now() >= due)
            {
                self.push_snapshot();
            }
            if self.daemon_restart.is_none()
                && self
                    .inventory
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
                .chain(
                    self.daemon_restart
                        .is_none()
                        .then(|| self.inventory.list_deadline())
                        .flatten(),
                )
                .chain(self.attach_deadline(allow_attach))
                .chain(self.git_changes.deadline(self.git_thread.is_some()))
                .chain(self.subcall_deadline(Instant::now()))
                .chain(
                    (!self.listing())
                        .then(|| self.transcript_deadline(Instant::now()))
                        .flatten(),
                )
                .chain((!self.listing()).then(|| self.auth_deadline()).flatten())
                .chain((!self.listing()).then(|| self.vendor_deadline()).flatten())
                .chain(
                    (!self.listing())
                        .then(|| self.recovery_deadline())
                        .flatten(),
                )
                .min();
            let message = match (!self.listing()).then(|| deferred.pop_front()).flatten() {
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
            // Window telemetry is independent of the daemon inventory. Stop
            // sampling promptly even while waiting for a List reply.
            if let Message::Command(request, Action::SetWindowVisible(visible)) = message {
                self.command(request, Action::SetWindowVisible(visible));
                continue;
            }
            // Don't apply commands/exits against a List snapshot taken before
            // those mutations. Forwarded IO events never wait for this barrier.
            if self.listing()
                && matches!(
                    message,
                    Message::Command(..)
                        | Message::Launch(..)
                        | Message::Summary(..)
                        | Message::Remote(io::RemoteEvent::ActivityDelivered(_))
                )
            {
                deferred.push_back(message);
                continue;
            }
            match message {
                Message::Command(request, command) => self.command(request, command),
                Message::Launch(request, uuid) => {
                    if self.hydrated.is_none() && self.hydration.is_some() {
                        self.awaiting_hydration.push_back((request, uuid));
                    } else {
                        let result = self.launch(uuid);
                        self.complete(request, result);
                    }
                }
                Message::Hydrated(result, ms) => self.finish_hydration(result, ms),
                Message::ProjectResolved(result) => self.project_resolved(result),
                Message::ChangesCollected(project, result) => {
                    self.changes_collected(project, result)
                }
                Message::Sessions(result) => self.listed(result),
                Message::Remote(event) => self.remote_event(event),
                Message::RuntimeFailed => {
                    self.inventory.listing = false;
                    self.inventory.due = None;
                    self.inventory.known = false;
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

    fn summary(&mut self, id: u64, summary: &Summary) -> Result<(), Error> {
        let Some(index) = self.sessions.iter().position(|s| s.core_id == Some(id)) else {
            return Ok(());
        };
        if summary.replay_baseline || summary.io_error || summary.exit.is_some() {
            self.sessions[index].replaying = false;
        }
        if summary.io_error {
            // A lost transport is not a process exit.
            self.attach_interrupted(id);
            let _ = self.runtime.release(id);
            self.sessions[index].core_id = None;
            self.sessions[index].pending_auth = None;
            self.push.pending = true;
            self.schedule_list();
        } else {
            self.update_terminal_title(index, &summary.title);
            if let Err(error) = self.apply_statuses(index, summary) {
                self.warn(error);
            }
            if let Err(error) = self.apply_terminal_notification(index, summary) {
                self.warn(error);
            }
            if let Some(exit) = summary.exit {
                self.exited(index, exit)?;
            }
            if summary.replay_baseline || summary.exit.is_some() {
                self.attach_replay_finished(id);
            }
        }
        Ok(())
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
        {
            let last_active_at = now()?;
            self.store.record_exit(
                &s.row.id,
                store::SessionStatus {
                    state: lifecycle.as_str(),
                    unread: s.row.unread,
                    last_active_at,
                },
                code,
                signal,
                error.as_deref(),
            )?;
            s.row.state = lifecycle.as_str().into();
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
        if newly_ended {
            self.git_changes
                .request(s.row.project_id, None, Instant::now());
            self.transcript_exit(index, Instant::now());
        }
        if self.sessions[index].row.closing {
            self.archive(index)?;
        }
        if newly_ended && self.inventory.daemon_outdated() {
            self.schedule_list();
        }
        Ok(())
    }

    pub(super) fn archive(&mut self, index: usize) -> Result<(), Error> {
        let session = &self.sessions[index];
        // Exit can arrive before the daemon releases the UUID. An archive
        // must be safe to reopen immediately under that same UUID.
        if session.remote.is_some() {
            self.schedule_list();
            return Ok(());
        }
        if session.row.transcript_path.is_some() && session.transcripts.archive_pending() {
            return Ok(());
        }
        self.read_session_tap(index);
        self.save_transcript(index, Instant::now())?;
        let s = &self.sessions[index];
        self.store.archive_session(&s.row.id, now()?)?;
        self.has_archived_sessions = true;
        self.history_revision = self.history_revision.wrapping_add(1);
        super::tap::remove(&self.home, s.uuid);
        if let Some(id) = s.core_id {
            let _ = self.runtime.release(id);
        }
        if self.focused == Some(s.uuid) {
            self.focused = None;
        }
        let removed = self.sessions.remove(index);
        self.subcalls.remove_session(removed.uuid);
        self.remove_attach(removed.uuid);
        self.record_foreground(Instant::now());
        if self
            .recovery
            .as_ref()
            .is_some_and(|job| job.uuid == removed.uuid)
        {
            self.cancel_recovery();
        }
        self.push.pending = true;
        Ok(())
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

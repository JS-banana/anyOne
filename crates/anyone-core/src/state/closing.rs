use super::{model::now, *};
use std::{collections::HashSet, time::Duration};

const CHECK_INTERVAL: Duration = Duration::from_millis(250);
const MAX_CHECK_INTERVAL: Duration = Duration::from_secs(5);
const COMMIT_RETRY: Duration = Duration::from_secs(1);

#[derive(Default)]
pub(super) struct Closing {
    list: Option<(Instant, Duration)>,
    next_ticket: u64,
    auto_archive: bool,
    waiting: VecDeque<Finish>,
    releasing: Option<Finish>,
    checking: Option<Finish>,
    confirming: Option<(CommandId, Outcome)>,
}

enum FinishAction {
    Archive(CommandId),
    Reopen(CommandId),
    Automatic,
    Cancelled,
}

impl FinishAction {
    fn manual(request: CommandId, reopen: bool) -> Self {
        if reopen {
            Self::Reopen(request)
        } else {
            Self::Archive(request)
        }
    }
}

struct Finish {
    action: FinishAction,
    runs: Vec<(Uuid, i64)>,
}

impl Finish {
    fn request(&self) -> Option<CommandId> {
        match self.action {
            FinishAction::Archive(id) | FinishAction::Reopen(id) => Some(id),
            FinishAction::Automatic | FinishAction::Cancelled => None,
        }
    }
}

impl Closing {
    pub(super) fn set_auto_archive(&mut self, enabled: bool) {
        self.auto_archive = enabled;
        if !enabled {
            self.waiting.retain(|job| job.request().is_some());
            // Keep the List barrier until we can cancel the matching reservation.
            // Turning the preference back on must not revive this dispatch.
            if let Some(job) = &mut self.releasing
                && matches!(job.action, FinishAction::Automatic)
            {
                job.action = FinishAction::Cancelled;
            }
        }
    }

    pub(super) fn observe_agent_exit(&mut self, session: &model::Session) {
        if self.auto_archive
            && session.row.agent_kind != "shell"
            && !session.displaced
            && let Some(start) = session.finished_run()
        {
            self.waiting.push_back(Finish {
                action: FinishAction::Automatic,
                runs: vec![(session.uuid, start)],
            });
        }
    }

    fn withdraw_automatic(&mut self, runs: &[(Uuid, i64)]) {
        self.waiting
            .retain(|job| job.request().is_some() || !runs.contains(&job.runs[0]));
    }

    // Accept user intent before deferring commands behind List. The same
    // dispatch can reuse its in-flight reservation. A larger batch needs
    // its own all-or-nothing check after cancelling the single reservation.
    pub(super) fn claim_automatic(
        &mut self,
        request: CommandId,
        runs: &[(Uuid, i64)],
        reopen: bool,
    ) -> bool {
        self.withdraw_automatic(runs);
        let Some(job) = &mut self.releasing else {
            return false;
        };
        if !matches!(job.action, FinishAction::Automatic) || !runs.contains(&job.runs[0]) {
            return false;
        }
        if job.runs == runs {
            job.action = FinishAction::manual(request, reopen);
            return true;
        }
        job.action = FinishAction::Cancelled;
        false
    }

    pub(super) fn finishing(&self, uuid: Uuid) -> bool {
        self.waiting
            .iter()
            // A pending auto archive never blocks an explicit user decision.
            .filter(|job| job.request().is_some())
            .chain(&self.releasing)
            .chain(&self.checking)
            .any(|job| job.runs.iter().any(|(id, _)| *id == uuid))
    }
}

impl State {
    pub(super) fn awaiting_uuid_release(&self) -> bool {
        self.sessions
            .iter()
            .any(|s| s.row.closing && !s.uuid_released)
    }

    fn awaiting_release_or_output(&self) -> bool {
        self.awaiting_uuid_release() || self.sessions.iter().any(|s| s.has_background_work())
    }

    // Recheck only newly ended sessions and ones known to have workers.
    // A settled, idle workspace does not poll process environments.
    pub(super) fn check_exited_workers(&mut self) {
        let targets = self
            .sessions
            .iter()
            .filter(|s| {
                s.finished_run().is_some()
                    && !s.remaining_processes
                    && s.workers.as_ref().is_none_or(|workers| !workers.is_empty())
            })
            .map(|s| s.uuid)
            .collect();
        if let Err(error) = self.refresh_workers(&targets) {
            self.warn(error);
        }
    }

    fn refresh_workers(&mut self, targets: &HashSet<Uuid>) -> Result<(), Error> {
        use crate::observe::{self, OldProcess};
        if targets.is_empty() {
            return Ok(());
        }
        let mut terminals = std::collections::HashMap::new();
        for s in &self.sessions {
            // A recycled leader PID must never identify a new session.
            if targets.contains(&s.uuid)
                && let Some(sid) = s.terminal_sid
                && observe::start_time(sid)
                    .map_err(|_| Error::OldProcessUnavailable)?
                    .is_none()
            {
                terminals.insert(sid, s.uuid);
            }
        }
        let mut found = observe::session_workers(targets, &terminals)
            .map_err(|_| Error::OldProcessUnavailable)?;
        for s in &mut self.sessions {
            if !targets.contains(&s.uuid) {
                continue;
            }
            let was_busy = s.has_background_work();
            let mut workers = found.remove(&s.uuid).unwrap_or_default();
            // Once attributed, keep an exec'd or temporarily unreadable worker
            // until its original PID/start-time fingerprint has actually gone.
            for old in s.workers.take().into_iter().flatten() {
                if !workers.contains(&old)
                    && !matches!(
                        observe::confirm_old_process(old.pid, old.started_at),
                        Ok(OldProcess::Gone)
                    )
                {
                    workers.push(old);
                }
            }
            s.workers = Some(workers);
            self.push.pending |= s.has_background_work() != was_busy;
        }
        Ok(())
    }

    fn check_batch_workers(&mut self, job: &Finish) -> Result<(), Error> {
        let targets = job.runs.iter().map(|(id, _)| *id).collect();
        self.refresh_workers(&targets)?;
        if self
            .sessions
            .iter()
            .any(|s| targets.contains(&s.uuid) && s.has_background_work())
        {
            self.schedule_close_list();
            return Err(Error::OldProcessRunning);
        }
        Ok(())
    }

    fn schedule_close_list(&mut self) {
        self.closing
            .list
            .get_or_insert_with(|| (Instant::now() + CHECK_INTERVAL, CHECK_INTERVAL));
    }

    pub(super) fn close_list_finished(&mut self, now: Instant) {
        self.closing.list = self.awaiting_release_or_output().then(|| {
            let interval = self.closing.list.map_or(CHECK_INTERVAL, |(_, interval)| {
                (interval * 2).min(MAX_CHECK_INTERVAL)
            });
            (now + interval, interval)
        });
    }

    pub(super) fn list_deadline(&self) -> Option<Instant> {
        if self.daemon_restart.is_some() || self.inventory.listing || self.spawning.is_some() {
            return None;
        }
        self.inventory
            .list_deadline()
            .into_iter()
            .chain(
                self.closing
                    .list
                    .filter(|_| self.awaiting_release_or_output())
                    .map(|(at, _)| at),
            )
            .min()
    }

    pub(super) fn send_close(&mut self, index: usize) -> Result<(), Error> {
        let s = &mut self.sessions[index];
        let ticket = *s.close_ticket.get_or_insert_with(|| {
            self.closing.next_ticket += 1;
            self.closing.next_ticket
        });
        self.runtime
            .close_remote(s.uuid, Some(ticket))
            .map_err(Error::Runtime)
    }

    pub(super) fn close_unknown(&mut self, uuid: Uuid, ticket: u64) {
        if let Ok(index) = self.index(uuid)
            && self.sessions[index].close_ticket == Some(ticket)
        {
            self.confirm_uuid_released(index);
            if let Err(error) = self.try_archive_closed(index) {
                self.warn(error);
            }
        }
    }

    pub(super) fn confirm_uuid_released(&mut self, index: usize) {
        let s = &mut self.sessions[index];
        s.remote = None;
        if !std::mem::replace(&mut s.uuid_released, true)
            && s.row.closing
            && !s.ended()
            && Lifecycle::from_row(&s.row) != Lifecycle::Dormant
        {
            self.stop_vendor_lookup(index);
            self.transcript_exit(index, Instant::now());
        }
    }

    pub(super) fn invalidate_uuid_releases(&mut self) {
        // A projected inventory and its reservation belong to one socket.
        // The worker may still return, but no release is authorized by then.
        if let Some(job) = self.closing.checking.take() {
            self.inventory.listing = false;
            self.finish_result(job, Err(Error::OldProcessUnavailable));
        }
        for session in &mut self.sessions {
            session.uuid_released = false;
        }
        if self.awaiting_uuid_release() {
            self.schedule_close_list();
        }
    }

    pub(super) fn archive_retry_deadline(&self) -> Option<Instant> {
        self.sessions
            .iter()
            .filter_map(|s| s.archive_retry_at)
            .min()
    }

    pub(super) fn retry_archives(&mut self, now: Instant) {
        for index in (0..self.sessions.len()).rev() {
            if self.sessions[index]
                .archive_retry_at
                .is_some_and(|at| at <= now)
            {
                self.sessions[index].archive_retry_at = None;
                if let Err(error) = self.try_archive_closed(index) {
                    self.warn(error);
                }
            }
        }
    }

    // A closing row needs current release evidence and a finished transcript.
    // A peer List or a wire UnknownSession from Attach/Close proves release
    // until disconnect or replacement. A missing listener alone does not
    // prove absence. Pending UUIDs keep their own List deadline.
    pub(super) fn try_archive_closed(&mut self, index: usize) -> Result<(), Error> {
        let s = &self.sessions[index];
        if !s.row.closing {
            return Ok(());
        }
        if !s.uuid_released {
            self.schedule_close_list();
            return Ok(());
        }
        if self.closing.list.is_some() && !self.awaiting_release_or_output() {
            self.closing.list = None;
        }
        if s.archive_retry_at.is_some() {
            return Ok(());
        }
        let result = (|| {
            if self.sessions[index].row.spawn_uncertain {
                self.fail_launch(index, "连接中断后，守护进程未找到本次启动的会话".into())?;
            }
            let s = &self.sessions[index];
            if s.transcripts.archive_pending(&s.row) {
                return Ok(false);
            }
            self.read_session_tap(index);
            self.save_transcript(index, Instant::now())?;
            let s = &self.sessions[index];
            self.store.archive_session(&s.row.id, now()?)?;
            Ok(true)
        })();
        match result {
            Ok(false) => return Ok(()),
            Err(error) => {
                self.sessions[index].archive_retry_at = Some(Instant::now() + COMMIT_RETRY);
                return Err(error);
            }
            Ok(true) => (),
        }
        self.remove_archived(index);
        Ok(())
    }

    fn remove_archived(&mut self, index: usize) {
        self.has_archived_sessions = true;
        self.history_revision = self.history_revision.wrapping_add(1);
        let removed = self.sessions.remove(index);
        super::tap::remove(&self.home, removed.uuid);
        if let Some(id) = removed.core_id {
            let _ = self.runtime.release(id);
        }
        if self.focused == Some(removed.uuid) {
            self.focused = None;
        }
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
    }

    // A user's decision refers to the exact exits they saw. Neither a new
    // process with the same UUID nor another project may inherit it.
    fn validate_finish(&self, job: &Finish) -> Result<(), Error> {
        let [(first, _), ..] = job.runs.as_slice() else {
            return Err(Error::Invalid);
        };
        let project = self.sessions[self.index(*first)?].row.project_id;
        let mut seen = HashSet::new();
        for &(uuid, start) in &job.runs {
            let s = &self.sessions[self.index(uuid)?];
            if !seen.insert(uuid)
                || s.row.project_id != project
                || s.finished_run() != Some(start)
                || s.displaced
                || self.subcalls.has_running(uuid)
                || (matches!(job.action, FinishAction::Reopen(_))
                    && (job.runs.len() != 1 || s.row.agent_kind == "shell"))
            {
                return Err(Error::Invalid);
            }
            if s.has_background_work() {
                return Err(Error::OldProcessRunning);
            }
        }
        Ok(())
    }

    pub(super) fn request_finish(
        &mut self,
        request: CommandId,
        runs: Vec<(Uuid, i64)>,
        reopen: bool,
    ) {
        let job = Finish {
            action: FinishAction::manual(request, reopen),
            runs,
        };
        if job.runs.iter().any(|(id, _)| self.closing.finishing(*id)) {
            return self.complete(request, Err(Error::Invalid));
        }
        if let Err(error) = self.validate_finish(&job) {
            return self.complete(request, Err(error));
        }
        self.closing.withdraw_automatic(&job.runs);
        self.closing.waiting.push_back(job);
    }

    fn finish_result(&mut self, job: Finish, result: Result<Outcome, Error>) {
        if matches!(job.action, FinishAction::Cancelled) {
            return;
        }
        if let Some(request) = job.request() {
            self.complete(request, result);
        } else if matches!(result, Err(Error::OldProcessRunning)) {
            // Worker and group tracking already arrange the next List.
            self.closing.waiting.push_back(job);
        } else if let Err(error) = result {
            self.warn(error);
        }
    }

    // Let transcript completion drive this, without a polling timer. After
    // submission List's existing ordering barrier serializes release and
    // reconciliation with all other commands, including daemon replacement.
    pub(super) fn tick_finish(&mut self) {
        for _ in 0..self.closing.waiting.len() {
            let Some(job) = self.closing.waiting.pop_front() else {
                break;
            };
            if job.request().is_none() {
                let (id, started) = job.runs[0];
                let Ok(index) = self.index(id) else { continue };
                let session = &self.sessions[index];
                if session.finished_run() != Some(started) || session.displaced {
                    continue;
                }
                // Only reconsider these on existing inventory, child or
                // transcript events. There is no automatic-archive timer.
                if !self.inventory.known
                    || session.has_background_work()
                    || (session.check_exit_screen && session.core_id.is_some())
                    || self.subcalls.has_running(id)
                {
                    self.closing.waiting.push_back(job);
                    continue;
                }
            }
            match self.prepare_finish(&job) {
                Ok(false) => self.closing.waiting.push_back(job),
                Ok(true) => {
                    self.closing.releasing = Some(job);
                    self.inventory.listing = true;
                    return;
                }
                Err(error) => self.finish_result(job, Err(error)),
            }
        }
    }

    fn prepare_finish(&mut self, job: &Finish) -> Result<bool, Error> {
        self.validate_finish(job)?;
        for &(uuid, _) in &job.runs {
            let index = self.index(uuid)?;
            let s = &self.sessions[index];
            if s.transcripts.archive_pending(&s.row) {
                return Ok(false);
            }
            self.read_session_tap(index);
            self.save_transcript(index, Instant::now())?;
        }
        self.check_batch_workers(job)?;
        let ids = job.runs.iter().map(|&(id, _)| id).collect();
        self.runtime.reserve_exited(ids).map_err(Error::Runtime)?;
        Ok(true)
    }

    pub(super) fn finish_list_failed(&mut self) {
        if let Some((request, _)) = self.closing.confirming.take() {
            self.complete(request, Err(Error::Runtime(RuntimeError::System)));
        }
        if let Some(job) = self
            .closing
            .releasing
            .take()
            .or_else(|| self.closing.checking.take())
        {
            let _ = self.runtime.resolve_exited(false);
            self.finish_result(job, Err(Error::Runtime(RuntimeError::System)));
        }
    }

    pub(super) fn finish_reservation(
        &mut self,
        reply: &Result<Vec<anyoned::protocol::Session>, RuntimeError>,
    ) -> bool {
        let Some(job) = self.closing.releasing.take() else {
            return false;
        };
        let projected = reply.as_ref().is_ok_and(|rows| {
            !rows
                .iter()
                .any(|r| job.runs.iter().any(|(id, _)| r.uuid == *id))
        });
        // A transcript can disappear while the daemon prepares its
        // reservation. Keep the screen and the List barrier until checked.
        if projected && let FinishAction::Reopen(request) = job.action {
            let (uuid, run) = job.runs[0];
            self.inventory.listing = true;
            self.closing.checking = Some(job);
            self.inspect(request, history::Query::Commit(uuid, run));
            return true;
        }
        let result = match reply {
            Err(error) => Err(Error::Runtime(error.clone())),
            Ok(_) if matches!(job.action, FinishAction::Cancelled) => Err(Error::Invalid),
            Ok(rows) => self.commit_finish(&job, rows),
        };
        self.resolve_finish(job, result, projected)
    }

    pub(super) fn finish_checked(&mut self, request: CommandId, check: Result<(), Error>) {
        let Some(job) = self
            .closing
            .checking
            .take_if(|job| job.request() == Some(request))
        else {
            return;
        };
        self.inventory.listing = false;
        // The projected inventory excluded every member of this job.
        let result = check.and_then(|()| self.commit_finish(&job, &[]));
        self.resolve_finish(job, result, true);
    }

    fn resolve_finish(
        &mut self,
        job: Finish,
        result: Result<Outcome, Error>,
        projected: bool,
    ) -> bool {
        // The socket command is ordered before any subsequent focus/launch.
        // On a lost connection the daemon cancels its reservation instead.
        if let Err(error) = self.runtime.resolve_exited(result.is_ok()) {
            self.warn(Error::Runtime(error));
        }
        if let Ok(outcome) = &result
            && self.inventory.release_exited
        {
            // A projected List does not prove that a UUID can be reused.
            // Keep subsequent actions behind the ordinary List barrier until
            // the owner has processed the commit, even across reconnection.
            self.closing.confirming = job.request().map(|request| (request, outcome.clone()));
            self.list_sessions();
            return true;
        }
        self.push_snapshot();
        self.finish_result(job, result);
        projected
    }

    pub(super) fn confirm_finish(&mut self) {
        let Some((request, outcome)) = self.closing.confirming.take() else {
            return;
        };
        let result = match outcome {
            Outcome::Session(id)
                if !self.inventory.known
                    || !self.index(id).is_ok_and(|i| {
                        self.sessions[i].uuid_released
                            && self.sessions[i].lifecycle() == Lifecycle::Dormant
                    }) =>
            {
                Err(Error::OldProcessUnavailable)
            }
            _ => Ok(outcome),
        };
        self.push_snapshot();
        self.complete(request, result);
    }

    fn commit_finish(
        &mut self,
        job: &Finish,
        rows: &[anyoned::protocol::Session],
    ) -> Result<Outcome, Error> {
        self.validate_finish(job)?;
        let mut indices = Vec::with_capacity(job.runs.len());
        for &(uuid, _) in &job.runs {
            let index = self.index(uuid)?;
            let s = &self.sessions[index];
            if let Some(remote) = rows.iter().find(|r| r.uuid == uuid) {
                return Err(if remote.group_alive {
                    Error::OldProcessRunning
                } else if self.inventory.release_exited {
                    Error::Invalid
                } else {
                    Error::Runtime(RuntimeError::DaemonChanged)
                });
            }
            if s.transcripts.archive_pending(&s.row) {
                return Err(Error::Invalid);
            }
            indices.push(index);
        }
        self.check_batch_workers(job)?;
        let (first, _) = &job.runs[0];
        let reopened = self.store.archive_finished(
            job.runs.iter().map(|(id, _)| model::uuid_text(id)),
            now()?,
            matches!(job.action, FinishAction::Reopen(_)).then(|| model::uuid_text(first)),
        )?;
        indices.sort_unstable();
        for index in indices.into_iter().rev() {
            self.remove_archived(index);
        }
        if let Some(row) = reopened {
            self.restore_reopened(*first, row);
            Ok(Outcome::Session(*first))
        } else {
            Ok(Outcome::Done)
        }
    }
}

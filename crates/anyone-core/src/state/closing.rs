use super::{model::now, *};
use std::{collections::HashSet, time::Duration};

const CHECK_INTERVAL: Duration = Duration::from_millis(250);
const MAX_CHECK_INTERVAL: Duration = Duration::from_secs(5);
const COMMIT_RETRY: Duration = Duration::from_secs(1);

#[derive(Default)]
pub(super) struct Closing {
    list: Option<(Instant, Duration)>,
    next_ticket: u64,
    waiting: VecDeque<Finish>,
    releasing: Option<Finish>,
}

struct Finish {
    request: CommandId,
    runs: Vec<(Uuid, i64)>,
    reopen: bool,
}

impl Closing {
    pub(super) fn finishing(&self, uuid: Uuid) -> bool {
        self.waiting
            .iter()
            .chain(&self.releasing)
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
        self.awaiting_uuid_release() || self.sessions.iter().any(|s| s.remaining_processes)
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
        if self.daemon_restart.is_some() || self.inventory.listing {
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
    // until disconnect or replacement. List with no listener yields a fresh
    // empty inventory. Pending UUIDs keep their own List deadline.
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
                || (job.reopen && (job.runs.len() != 1 || s.row.agent_kind == "shell"))
            {
                return Err(Error::Invalid);
            }
            if s.remaining_processes {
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
            request,
            runs,
            reopen,
        };
        if job.runs.iter().any(|(id, _)| self.closing.finishing(*id)) {
            return self.complete(request, Err(Error::Invalid));
        }
        if let Err(error) = self.validate_finish(&job) {
            return self.complete(request, Err(error));
        }
        self.closing.waiting.push_back(job);
    }

    // Let transcript completion drive this, without a polling timer. After
    // submission List's existing ordering barrier serializes release and
    // reconciliation with all other commands, including daemon replacement.
    pub(super) fn tick_finish(&mut self) {
        for _ in 0..self.closing.waiting.len() {
            let Some(job) = self.closing.waiting.pop_front() else {
                break;
            };
            match self.prepare_finish(&job) {
                Ok(false) => self.closing.waiting.push_back(job),
                Ok(true) => {
                    self.closing.releasing = Some(job);
                    self.inventory.listing = true;
                    return;
                }
                Err(error) => self.complete(job.request, Err(error)),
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
        let ids = job.runs.iter().map(|&(id, _)| id).collect();
        self.runtime.release_exited(ids).map_err(Error::Runtime)?;
        Ok(true)
    }

    pub(super) fn finish_list_failed(&mut self) {
        if let Some(job) = self.closing.releasing.take() {
            self.complete(job.request, Err(Error::Runtime(RuntimeError::System)));
        }
    }

    pub(super) fn finish_listed(&mut self) {
        let Some(job) = self.closing.releasing.take() else {
            return;
        };
        let result = self.commit_finish(&job);
        self.push_snapshot();
        self.complete(job.request, result);
    }

    fn commit_finish(&mut self, job: &Finish) -> Result<Outcome, Error> {
        self.validate_finish(job)?;
        let mut indices = Vec::with_capacity(job.runs.len());
        for &(uuid, _) in &job.runs {
            let index = self.index(uuid)?;
            let s = &self.sessions[index];
            if !s.uuid_released {
                return Err(if self.inventory.release_exited {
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
        self.store
            .archive_finished(job.runs.iter().map(|(id, _)| model::uuid_text(id)), now()?)?;
        indices.sort_unstable();
        for index in indices.into_iter().rev() {
            self.remove_archived(index);
        }
        if job.reopen {
            // Reuse history's transaction. Only an explicit and still-current
            // foreground selection can launch the CLI.
            self.reopen_session(Some(job.runs[0].0))
                .map(Outcome::Session)
        } else {
            Ok(Outcome::Done)
        }
    }
}

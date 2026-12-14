use super::{model::now, *};
use std::time::Duration;

const CHECK_INTERVAL: Duration = Duration::from_millis(250);
const MAX_CHECK_INTERVAL: Duration = Duration::from_secs(5);
const COMMIT_RETRY: Duration = Duration::from_secs(1);

#[derive(Default)]
pub(super) struct Closing {
    list: Option<(Instant, Duration)>,
    next_ticket: u64,
}

impl State {
    pub(super) fn awaiting_uuid_release(&self) -> bool {
        self.sessions
            .iter()
            .any(|s| s.row.closing && !s.uuid_released)
    }

    fn schedule_close_list(&mut self) {
        self.closing
            .list
            .get_or_insert_with(|| (Instant::now() + CHECK_INTERVAL, CHECK_INTERVAL));
    }

    pub(super) fn close_list_finished(&mut self, now: Instant) {
        self.closing.list = self.awaiting_uuid_release().then(|| {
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
                    .filter(|_| self.awaiting_uuid_release())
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
        if self.closing.list.is_some() && !self.awaiting_uuid_release() {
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
        if let Some(request) = removed.reopen_request {
            // Reuse history's transaction and recovery safeguards. Only a
            // subsequent, still-current foreground selection may start the CLI.
            let result = self
                .reopen_session(Some(removed.uuid))
                .map(Outcome::Session);
            self.push_snapshot();
            self.complete(request, result);
        }
        Ok(())
    }
}

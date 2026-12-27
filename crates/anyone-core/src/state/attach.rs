//! Workspace attaches share one slot from request through replay completion.
use super::*;
use crate::io::AttachFailure;
use std::{collections::HashSet, time::Duration};

const ATTACH_TIMEOUT: Duration = Duration::from_secs(5);
const REPLAY_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_ATTEMPTS: u8 = 3;

#[derive(Default)]
pub(super) struct Attachments {
    queue: VecDeque<Queued>,
    active: Option<Active>,
    exhausted: HashSet<Uuid>,
    focus: Option<(Uuid, CommandId)>,
    notification: Option<PendingVisit>,
    notification_focus: Option<NotificationFocus>,
    ticket: u64,
}

struct PendingVisit {
    request: CommandId,
    target: NotificationTarget,
    at: Instant,
    inventory_deadline: Option<Instant>,
}

struct NotificationFocus {
    request: CommandId,
    previous: Option<(Uuid, i64)>,
}

impl Attachments {
    fn awaiting_notification(&self, uuid: Uuid) -> bool {
        self.notification
            .as_ref()
            .is_some_and(|visit| visit.target.uuid == uuid)
    }

    pub(super) fn pending_visit(&self, id: CommandId) -> bool {
        self.notification
            .as_ref()
            .is_some_and(|visit| visit.request == id)
    }

    pub(super) fn has_work(&self) -> bool {
        self.active.is_some() || !self.queue.is_empty()
    }
}

struct Queued {
    uuid: Uuid,
    attempts: u8,
    ready: Instant,
}

struct Active {
    job: Queued,
    ticket: u64,
    deadline: Instant,
    id: Option<u64>,
}

impl State {
    // A database row alone cannot prove that the old process is still here.
    // This command runs behind List, and again at attach completion if needed.
    fn notification_session(&self, target: NotificationTarget) -> Option<usize> {
        let index = self.index(target.uuid).ok()?;
        let s = &self.sessions[index];
        if !self.inventory.can_locate_notification(target.uuid)
            || self.daemon_restart.is_some()
            || self.closing.finishing(target.uuid)
            || self
                .spawning
                .as_ref()
                .is_some_and(|job| job.uuid == target.uuid)
            || s.displaced
            || s.row.closing
            || s.row.spawn_uncertain
            || s.lifecycle() == Lifecycle::Dormant
            || s.run_us() != target.run_us
        {
            return None;
        }
        let retained = s.finished_run() == Some(target.run_us);
        let live = !s.ended() && s.remote.is_some() && s.row.pid.is_some() && !s.uuid_released;
        (live || retained).then_some(index)
    }

    pub(super) fn visit_notification(
        &mut self,
        request: CommandId,
        target: NotificationTarget,
        at: Instant,
    ) {
        self.check_visit(PendingVisit {
            request,
            target,
            at,
            inventory_deadline: None,
        });
    }

    fn check_visit(&mut self, mut visit: PendingVisit) {
        // Attached can arrive during another session's archive reservation
        // or before the exit watch's List. Keep the click revocable while
        // the VT continues to replay, then verify the exact run again.
        let PendingVisit {
            request,
            target,
            at,
            ..
        } = visit;
        if self.listing() || self.inventory.checking_exit(target.uuid) {
            // A click can spend arbitrarily long behind another healthy
            // replay. Only count time spent waiting for inventory itself.
            let until = visit
                .inventory_deadline
                .get_or_insert_with(|| Instant::now() + ATTACH_TIMEOUT);
            if !self.listing() && Instant::now() >= *until {
                self.complete(request, Err(Error::NotFound));
                return;
            }
            self.cancel_notification_attach();
            self.attachments.notification = Some(visit);
            return;
        }
        let Some(index) = self.notification_session(target) else {
            self.complete(request, Err(Error::NotFound));
            return;
        };
        if let Some(id) = target.subcall {
            if self.has_notified_call(target.uuid, target.run_us, id) {
                // Discovery can precede the next coalesced snapshot.
                self.push_snapshot();
                self.complete(request, Ok(Outcome::Done));
            } else {
                self.complete(request, Err(Error::NotFound));
            }
            return;
        }
        if self.recovery.is_some() || self.launch_review.is_some() {
            self.complete(request, Err(Error::Invalid));
            return;
        }
        // Do not move focus while waiting for a connection that can still fail.
        self.cancel_notification_attach();
        let s = &self.sessions[index];
        if s.core_id.is_none() && s.remote.is_some() {
            visit.inventory_deadline = None;
            self.attachments.notification = Some(visit);
            self.attachments.exhausted.remove(&target.uuid);
            self.queue_attach(index);
            return;
        }
        let previous = self.focused.and_then(|uuid| {
            let old = &self.sessions[self.index(uuid).ok()?];
            Some((uuid, old.run_us()))
        });
        self.publish_focus(Some(index), at);
        self.attachments.notification_focus = Some(NotificationFocus { request, previous });
        self.complete(request, Ok(Outcome::Done));
    }

    fn cancel_notification_attach(&mut self) {
        if let Some(visit) = self.attachments.notification.take() {
            self.complete(visit.request, Err(Error::Invalid));
        }
    }

    pub(super) fn withdraw_notification(&mut self, visit: CommandId) {
        if self.attachments.pending_visit(visit) {
            self.cancel_notification_attach();
        }
        // Input or another UI action can win after publication but before Swift
        // consumes the result. Only undo this particular focus, never a later one.
        if let Some(change) = self
            .attachments
            .notification_focus
            .take_if(|f| f.request == visit)
        {
            let previous = change.previous.and_then(|(uuid, run)| {
                let index = self.index(uuid).ok()?;
                let s = &self.sessions[index];
                (s.run_us() == run && !s.displaced && !s.row.closing).then_some(index)
            });
            self.publish_focus(previous, Instant::now());
        }
    }

    pub(super) fn supersede_attach_focus(&mut self) {
        self.cancel_notification_attach();
        self.attachments.notification_focus = None;
        if let Some((_, request)) = self.attachments.focus.take() {
            self.complete(request, Ok(Outcome::Done));
        }
    }

    pub(super) fn attach_focus(&mut self, index: usize, request: CommandId) -> Result<(), Error> {
        let s = &self.sessions[index];
        if s.displaced {
            return Err(Error::Detached);
        }
        if s.core_id.is_none() && !s.row.closing {
            if s.remote.is_some() {
                let uuid = s.uuid;
                self.attachments.focus = Some((uuid, request));
                self.attachments.exhausted.remove(&uuid);
                self.queue_attach(index);
                return Ok(());
            }
            if !s.ended()
                && s.lifecycle() != Lifecycle::Dormant
                && (s.row.pid.is_some() || s.row.state == "Live")
            {
                return Err(Error::Runtime(if self.inventory.incompatible {
                    RuntimeError::DaemonIncompatible
                } else {
                    RuntimeError::System
                }));
            }
        }
        self.complete(request, Ok(Outcome::Done));
        Ok(())
    }

    pub(super) fn queue_attach(&mut self, index: usize) {
        let s = &self.sessions[index];
        if s.remote.is_some()
            && s.core_id.is_none()
            && !s.displaced
            && !self.attachments.exhausted.contains(&s.uuid)
            && !self.attachments.queue.iter().any(|job| job.uuid == s.uuid)
            && !self
                .attachments
                .active
                .as_ref()
                .is_some_and(|active| active.job.uuid == s.uuid)
        {
            self.attachments.queue.push_back(Queued {
                uuid: s.uuid,
                attempts: 0,
                ready: Instant::now(),
            });
        }
    }

    pub(super) fn attach_deadline(&self, allow_start: bool) -> Option<Instant> {
        if let Some(active) = &self.attachments.active {
            Some(active.deadline)
        } else if allow_start && !self.inventory.listing {
            self.attachments
                .queue
                .iter()
                .filter(|job| self.candidate(job.uuid).is_some())
                .map(|job| job.ready)
                .min()
        } else {
            None
        }
    }

    pub(super) fn tick_attach(&mut self, allow_start: bool) {
        let now = Instant::now();
        if self.attachments.notification.as_ref().is_some_and(|v| {
            v.inventory_deadline.is_some_and(|until| {
                !self.listing() && (now >= until || !self.inventory.checking_exit(v.target.uuid))
            })
        }) {
            let visit = self.attachments.notification.take().unwrap();
            self.check_visit(visit);
        }
        if self
            .attachments
            .active
            .as_ref()
            .is_some_and(|active| active.deadline <= now)
        {
            self.finish_attach(Err(RuntimeError::System.into()), true);
        }
        if !allow_start || self.inventory.listing || self.attachments.active.is_some() {
            return;
        }
        while let Some((position, index, _)) = self
            .attachments
            .queue
            .iter()
            .enumerate()
            .filter(|(_, job)| job.ready <= now)
            .filter_map(|(position, job)| {
                let index = self.candidate(job.uuid)?;
                let priority = if self.focused == Some(job.uuid)
                    || self.attachments.awaiting_notification(job.uuid)
                {
                    0
                } else if self.sessions[index].row.closing {
                    1
                } else {
                    2
                };
                Some((position, index, priority))
            })
            .min_by_key(|&(_, _, priority)| priority)
        {
            let mut job = self.attachments.queue.remove(position).unwrap();
            let s = &self.sessions[index];
            let size = s.remote.expect("validated attachment candidate");
            self.attachments.ticket += 1;
            let ticket = self.attachments.ticket;
            let result = self.runtime.attach_workspace(
                s.uuid,
                size,
                s.row.launch.option_as_alt.as_str().into(),
                ticket,
            );
            job.attempts += 1;
            self.attachments.active = Some(Active {
                job,
                ticket,
                deadline: now + ATTACH_TIMEOUT,
                id: None,
            });
            match result {
                Ok(()) => break,
                Err(error) => self.finish_attach(Err(error.into()), false),
            }
        }
    }

    fn candidate(&self, uuid: Uuid) -> Option<usize> {
        let index = self.index(uuid).ok()?;
        let s = &self.sessions[index];
        (s.remote.is_some()
            && s.core_id.is_none()
            && !s.displaced
            && (!s.ended()
                || s.visible
                || self.focused == Some(uuid)
                || s.row.closing
                || self.attachments.awaiting_notification(uuid)))
        .then_some(index)
    }

    pub(super) fn attach_result(&mut self, ticket: u64, result: Result<u64, AttachFailure>) {
        let Some(active) = self
            .attachments
            .active
            .as_mut()
            .filter(|active| active.ticket == ticket)
        else {
            return;
        };
        let id = match result {
            Ok(id) => id,
            Err(error) => {
                self.finish_attach(Err(error), false);
                return;
            }
        };
        let uuid = active.job.uuid;
        active.id = Some(id);
        active.deadline = Instant::now() + REPLAY_TIMEOUT;
        let Ok(index) = self.index(uuid) else {
            self.finish_attach(Err(RuntimeError::Unknown.into()), true);
            return;
        };
        let s = &mut self.sessions[index];
        if s.remote.is_none() {
            self.finish_attach(Err(RuntimeError::Unknown.into()), true);
            return;
        }
        s.core_id = Some(id);
        s.uuid_released = false;
        s.replaying = true;
        s.replay_truncated = None;
        self.push.pending = true;
        if s.visible {
            let _ = self.runtime.visible(id, true);
        }
        self.complete_attach_focus(uuid, Ok(Outcome::Done));
        if let Err(error) = self.try_archive_closed(index) {
            self.warn(error);
        }
    }

    pub(super) fn replay_progress(&mut self, id: u64, at: Instant) {
        if let Some(active) = &mut self.attachments.active
            && active.id == Some(id)
        {
            active.deadline = active.deadline.max(at + REPLAY_TIMEOUT);
        }
    }

    pub(super) fn attach_replay_finished(&mut self, id: u64) {
        if let Some(active) = &self.attachments.active
            && active.id == Some(id)
        {
            let uuid = active.job.uuid;
            self.finish_attach(Ok(()), false);
            if let Ok(index) = self.index(uuid) {
                if !self.sessions[index].visible && self.focused != Some(uuid) {
                    self.subcalls.request_scan();
                }
                self.sessions[index].schedule_vendor_lookup(Instant::now());
                self.schedule_title(index, Instant::now());
                if self.sessions[index].row.closing {
                    let result = self.close_or_attach(index);
                    let archive = self.try_archive_closed(index);
                    if let Err(error) = result.and(archive) {
                        self.warn(error);
                    }
                }
            }
        }
    }

    pub(super) fn attach_interrupted(&mut self, id: u64) {
        if self
            .attachments
            .active
            .as_ref()
            .is_some_and(|active| active.id == Some(id))
        {
            self.finish_attach(Err(RuntimeError::System.into()), true);
        }
    }

    pub(super) fn remove_attach(&mut self, uuid: Uuid) {
        self.attachments.queue.retain(|job| job.uuid != uuid);
        self.attachments.exhausted.remove(&uuid);
        if self
            .attachments
            .active
            .as_ref()
            .is_some_and(|active| active.job.uuid == uuid)
        {
            let active = self.attachments.active.take().unwrap();
            let _ = self.runtime.cancel_attach(active.ticket);
        }
        self.complete_attach_focus(uuid, Err(Error::Runtime(RuntimeError::Unknown)));
    }

    fn finish_attach(&mut self, result: Result<(), AttachFailure>, cancel: bool) {
        let Some(mut active) = self.attachments.active.take() else {
            return;
        };
        let Err(failure) = result else { return };
        let uuid = active.job.uuid;
        if cancel {
            let _ = self.runtime.cancel_attach(active.ticket);
        }
        let unknown = matches!(failure, AttachFailure::UnknownSession);
        let connection = matches!(failure, AttachFailure::Connection(_));
        let error = match failure {
            AttachFailure::Connection(RuntimeError::Unknown) => RuntimeError::System,
            failure => failure.into(),
        };
        let stale = connection || matches!(error, RuntimeError::Unknown | RuntimeError::NotRunning);
        let mut retry = false;
        let mut closing = false;
        if let Ok(index) = self.index(uuid) {
            let s = &mut self.sessions[index];
            closing = s.row.closing;
            if active.id.is_some() && s.core_id == active.id {
                s.core_id = None;
                s.replaying = false;
                s.pending_auth = None;
                self.push.pending = true;
            }
            if stale {
                s.remote = None;
            }
            if closing && stale {
                self.attachments.exhausted.insert(uuid);
            } else if (s.remote.is_some() || stale) && !s.displaced {
                if active.job.attempts < MAX_ATTEMPTS {
                    active.job.ready = Instant::now()
                        + Duration::from_millis(250 * u64::from(active.job.attempts));
                    self.attachments.queue.push_back(active.job);
                    retry = true;
                } else {
                    self.attachments.exhausted.insert(uuid);
                }
            }
        }
        if stale && !closing {
            // Wait for List to revalidate the remote without resetting its
            // attempt count if the same UUID is still reported.
            self.schedule_list();
        }
        if stale || !retry {
            self.complete_attach_focus(uuid, Err(Error::Runtime(error.clone())));
        }
        self.warn(Error::Runtime(error));
        if let Ok(index) = self.index(uuid) {
            if unknown {
                self.confirm_uuid_released(index);
            }
            if let Err(error) = self.try_archive_closed(index) {
                self.warn(error);
            }
        }
    }

    fn complete_attach_focus(&mut self, uuid: Uuid, result: Result<Outcome, Error>) {
        if let Some(visit) = self
            .attachments
            .notification
            .take_if(|visit| visit.target.uuid == uuid)
        {
            if result.is_ok() {
                self.check_visit(visit);
            } else {
                self.complete(visit.request, Err(Error::NotFound));
            }
        }
        if self
            .attachments
            .focus
            .is_some_and(|(waiting, _)| waiting == uuid)
        {
            let (_, request) = self.attachments.focus.take().unwrap();
            self.complete(request, result);
        }
    }

    pub(super) fn close_or_attach(&mut self, index: usize) -> Result<(), Error> {
        let s = &self.sessions[index];
        if s.remote.is_some() {
            if s.ended()
                || (s.core_id.is_some() && !s.replaying && !s.displaced)
                || self.attachments.exhausted.contains(&s.uuid)
            {
                self.send_close(index)?;
            } else {
                self.queue_attach(index);
            }
        }
        Ok(())
    }
}

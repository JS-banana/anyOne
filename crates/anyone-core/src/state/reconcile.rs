//! Only an absent daemon, not a temporarily missing listener, means an empty inventory.
use super::{
    commands::insert_session,
    daemon_update::DaemonReplacement,
    model::{Session, now, uuid_text},
    *,
};
use crate::{agents::AgentKind, observe};
use anyoned::protocol::Session as RemoteSession;
use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};

#[cfg(test)]
mod tests;

const LIST_DELAY: Duration = Duration::from_millis(250);
const MAX_LIST_DELAY: Duration = Duration::from_secs(5);
const ORPHAN_RECHECKS: u8 = 3;

#[derive(Default)]
pub(super) struct Inventory {
    pub listing: bool,
    pub release_exited: bool,
    pub known: bool,
    pub incompatible: bool,
    pub daemon_generation: Option<u64>,
    pub daemon_alive_sessions: Option<usize>,
    pub replacement: Option<DaemonReplacement>,
    pub due: Option<Instant>,
    retry_delay: Duration,
    ending: HashSet<Uuid>,
    orphan_rechecks: HashMap<Uuid, u8>,
    adopting: HashSet<Uuid>,
}

impl Inventory {
    pub(super) fn checking_exit(&self, uuid: Uuid) -> bool {
        self.known && self.list_deadline().is_some() && self.ending.contains(&uuid)
    }

    pub(super) fn can_locate_notification(&self, uuid: Uuid) -> bool {
        self.known
            && !self.listing
            && !self.incompatible
            && self.replacement.is_none()
            && !self.ending.contains(&uuid)
    }

    pub(super) fn daemon_outdated(&self) -> bool {
        self.daemon_generation.is_some()
    }

    pub(super) fn list_deadline(&self) -> Option<Instant> {
        self.due
            .filter(|_| !self.listing && self.replacement.is_none())
    }
}

pub(super) fn live_sessions(sessions: &[RemoteSession]) -> impl Iterator<Item = &RemoteSession> {
    sessions
        .iter()
        .filter(|s| s.group_alive || s.exit.is_none())
}

pub(super) enum GitJob {
    Directory(CommandId, Box<commands::DirectoryCheck>),
    Discarded,
    Adopt {
        remote: RemoteSession,
        started_at: i64,
        cwd: PathBuf,
        kind: AgentKind,
    },
}

impl State {
    pub(super) fn list_sessions(&mut self) {
        self.inventory.due = None;
        if self.inventory.listing {
            return;
        }
        match self.runtime.list_sessions() {
            Ok(()) => self.inventory.listing = true,
            Err(error) => self.listed(Err(error)),
        }
    }

    pub(super) fn schedule_list(&mut self) {
        if !self.inventory.incompatible {
            self.inventory
                .due
                .get_or_insert(Instant::now() + LIST_DELAY);
        }
    }

    pub(super) fn connected_for_spawn(&mut self) {
        self.inventory.incompatible = false;
        if !self.inventory.known || self.inventory.due.is_some() || self.inventory.daemon_outdated()
        {
            let sooner = Instant::now() + LIST_DELAY;
            self.inventory.due = Some(self.inventory.due.map_or(sooner, |due| due.min(sooner)));
        }
    }

    pub(super) fn listed(&mut self, result: Result<Vec<RemoteSession>, RuntimeError>) {
        self.inventory.listing = false;
        if self.finish_reservation(&result) {
            // This is a projected inventory. It must never invalidate the
            // original attachment before the storage transaction succeeds.
            return;
        }
        if let Err(error) = self.apply_list(result) {
            self.warn(error);
        }
        self.close_list_finished(Instant::now());
        self.confirm_finish();
    }

    pub(super) fn apply_list(
        &mut self,
        result: Result<Vec<RemoteSession>, RuntimeError>,
    ) -> Result<(), Error> {
        if self.push.last.is_none() {
            self.push.pending = true;
        }
        match result {
            Ok(sessions) => {
                self.update_daemon_session_count(&sessions);
                self.inventory.known = true;
                self.inventory.incompatible = false;
                self.inventory.retry_delay = Duration::ZERO;
                let result = self.reconcile(sessions);
                self.check_exited_workers();
                self.subcalls.reconciled();
                result
            }
            Err(error) => {
                self.list_failed(&error);
                Err(Error::Runtime(error))
            }
        }
    }

    fn list_failed(&mut self, error: &RuntimeError) {
        self.inventory.known = false;
        if self.inventory.replacement.is_none()
            && self.daemon_restart.is_none()
            && self.inventory.daemon_alive_sessions.take().is_some()
        {
            self.push.pending |= self.inventory.daemon_outdated();
        }
        self.inventory.incompatible = *error == RuntimeError::DaemonIncompatible;
        self.inventory.due = if self.inventory.incompatible || *error == RuntimeError::Stopped {
            None
        } else {
            let delay = self.inventory.retry_delay.max(LIST_DELAY);
            self.inventory.retry_delay = (delay * 2).min(MAX_LIST_DELAY);
            Some(Instant::now() + delay)
        };
    }

    pub(super) fn ensure_live_sessions_adopted(
        &self,
        sessions: &[RemoteSession],
    ) -> Result<(), Error> {
        for session in live_sessions(sessions) {
            if self.inventory.adopting.contains(&session.uuid)
                || self
                    .store
                    .session_presence(uuid_text(&session.uuid))?
                    .is_none()
            {
                return Err(Error::DaemonAdoptionPending);
            }
        }
        Ok(())
    }

    pub(super) fn update_daemon_session_count(&mut self, sessions: &[RemoteSession]) -> usize {
        let alive = live_sessions(sessions).count();
        if self.inventory.daemon_alive_sessions.replace(alive) != Some(alive) {
            self.push.pending |= self.inventory.daemon_outdated();
        }
        alive
    }

    pub(super) fn remote_event(&mut self, event: io::RemoteEvent) {
        match event {
            io::RemoteEvent::DaemonConnected(generation, _)
            | io::RemoteEvent::DaemonUpdateAvailable(generation) => {
                if let io::RemoteEvent::DaemonConnected(_, release_exited) = event {
                    self.inventory.release_exited = release_exited;
                    self.inventory.known = false;
                    self.inventory.incompatible = false;
                    self.invalidate_uuid_releases();
                    if !self.listing() {
                        self.schedule_list();
                    }
                }
                self.inventory.replacement = None;
                if self.inventory.daemon_generation != generation {
                    self.inventory.daemon_generation = generation;
                    self.inventory.daemon_alive_sessions = None;
                    self.push.pending = true;
                }
            }
            io::RemoteEvent::DaemonReplacementPending(generation) => {
                self.inventory.daemon_generation = Some(generation);
                self.mark_replacement_ready();
            }
            io::RemoteEvent::DaemonRestartList(stage, result) => {
                self.daemon_restart_listed(stage, result)
            }
            io::RemoteEvent::DaemonRestartReady(result) => self.daemon_restart_ready(result),
            io::RemoteEvent::Disconnected => {
                if self.daemon_restart.is_none()
                    && self.inventory.replacement.is_none()
                    && self.inventory.daemon_outdated()
                {
                    self.inventory.daemon_generation = None;
                    self.inventory.daemon_alive_sessions = None;
                    self.push.pending = true;
                }
                self.inventory.known = false;
                self.invalidate_uuid_releases();
                self.schedule_list();
                (self.events)(Event::DaemonDisconnected);
            }
            io::RemoteEvent::ProcessEnded(uuid) => {
                if let Ok(index) = self.index(uuid) {
                    let s = &self.sessions[index];
                    if !s.ended() && s.remote.is_some() && (s.core_id.is_none() || s.displaced) {
                        self.inventory.ending.insert(uuid);
                        self.schedule_list();
                    }
                }
            }
            io::RemoteEvent::WatchFailed(uuid) => self.warn(Error::ProcessWatchUnavailable(uuid)),
            io::RemoteEvent::AttachResult(ticket, result) => self.attach_result(ticket, result),
            io::RemoteEvent::CloseUnknown(uuid, ticket) => self.close_unknown(uuid, ticket),
            io::RemoteEvent::ReplayReset(id) => {
                // Lagged replaces the VT but deliberately keeps its core ID.
                if let Some(s) = self.sessions.iter_mut().find(|s| s.core_id == Some(id)) {
                    self.push.pending |= s.replay_truncated.take().is_some();
                }
            }
            io::RemoteEvent::ReplayProgress(id, at) => self.replay_progress(id, at),
            io::RemoteEvent::InputSubmitted(id) => self.shell_submitted(id),
            io::RemoteEvent::ActivityDelivered(at) => self.trim_foreground(at),
        }
    }

    fn reconcile(&mut self, remotes: Vec<RemoteSession>) -> Result<(), Error> {
        let mut failure = None;
        let mut remotes: HashMap<_, _> = remotes.into_iter().map(|r| (r.uuid, r)).collect();
        // Iterate backwards: archive removes the row from the in-memory list.
        for index in (0..self.sessions.len()).rev() {
            let uuid = self.sessions[index].uuid;
            let result = match remotes.remove(&uuid) {
                Some(remote) => self.reconcile_known(index, remote),
                None => self.reconcile_missing(index),
            };
            if let Err(error) = result {
                if failure.is_none() {
                    failure = Some(error);
                } else {
                    self.warn(error);
                }
            }
        }
        self.inventory
            .ending
            .retain(|uuid| self.sessions.iter().any(|s| s.uuid == *uuid));
        self.inventory
            .orphan_rechecks
            .retain(|uuid, _| remotes.contains_key(uuid));
        for (_, remote) in remotes {
            let uuid = remote.uuid;
            if remote.exit.is_some() {
                self.inventory.adopting.remove(&uuid);
                if remote.group_alive {
                    // An exited root is not permission to terminate its group.
                    self.recheck_orphan(uuid);
                    continue;
                }
                self.inventory.orphan_rechecks.remove(&uuid);
                // A SQLite commit can outlive its connection's reservation.
                // Recheck on the owner thread, without ever starting Closing.
                if let Err(error) = self.runtime.retire_exited(uuid) {
                    self.warn(Error::Runtime(error));
                }
            } else if !self.inventory.adopting.contains(&uuid) {
                let action = match self.store.session_presence(uuid_text(&uuid)) {
                    Ok(Some((true, true))) => self
                        .runtime
                        .close_remote(uuid, None)
                        .map_err(Error::Runtime),
                    // A historical row still owns its UUID. Don't adopt it again.
                    Ok(Some(_)) => Ok(()),
                    Ok(None) => self.prepare_adoption(remote, observe::cwd),
                    Err(error) => Err(error.into()),
                };
                if let Err(error) = action {
                    self.warn(error);
                }
            }
        }
        if self
            .sessions
            .iter()
            .any(|s| !s.row.closing && self.inventory.ending.contains(&s.uuid))
        {
            self.schedule_list();
        }
        self.start_git();
        failure.map_or(Ok(()), Err)
    }

    fn reconcile_known(&mut self, index: usize, remote: RemoteSession) -> Result<(), Error> {
        let uuid = remote.uuid;
        self.sessions[index].remote = Some(remote.size);
        self.sessions[index].uuid_released = false;
        if let Some(exit) = remote.exit {
            if self.sessions[index].row.reset_vendor_on_spawn {
                // List proved this replacement started, even if it already quit.
                self.mark_spawned(index, remote.pid)?;
            }
            let s = &mut self.sessions[index];
            // Each PTY leader calls setsid before exec. Retain this in memory
            // even after record_exit clears the old process fingerprint.
            s.terminal_sid = (remote.pid > 1).then_some(remote.pid);
            let remaining = remote.group_alive && !s.row.closing;
            if s.remaining_processes != remaining {
                s.remaining_processes = remaining;
                self.push.pending = true;
            }
            self.finish_exit_screen(index);
            self.exited(index, exit)?;
            if self.sessions[index].row.closing {
                self.send_close(index)?;
            }
            self.inventory.ending.remove(&uuid);
        } else {
            let s = &self.sessions[index];
            if !s.row.closing
                || (s.row.last_exit_code.is_none() && s.row.last_exit_signal.is_none())
            {
                self.mark_spawned(index, remote.pid)?;
            }
            let s = &self.sessions[index];
            if (s.core_id.is_none() || s.displaced)
                && !s.row.closing
                && !self.inventory.ending.contains(&uuid)
            {
                self.runtime
                    .watch_exit(uuid, remote.pid)
                    .map_err(Error::Runtime)?;
            }
            if self.sessions[index].row.closing {
                self.try_archive_closed(index)?;
                self.close_or_attach(index)?;
            } else {
                self.queue_attach(index);
            }
        }
        Ok(())
    }

    fn reconcile_missing(&mut self, index: usize) -> Result<(), Error> {
        self.confirm_uuid_released(index);
        if std::mem::take(&mut self.sessions[index].remaining_processes) {
            self.push.pending = true;
        }
        self.finish_exit_screen(index);
        let s = &mut self.sessions[index];
        let uuid = s.uuid;
        if s.row.closing {
            self.try_archive_closed(index)?;
        } else if s.row.spawn_uncertain {
            self.fail_launch(index, "连接中断后，守护进程未找到本次启动的会话".into())?;
        } else if s.queued_launch.is_none() && !s.ended() && s.lifecycle() != Lifecycle::Dormant {
            let lifecycle = Lifecycle::Dormant.as_str();
            let time = now()?;
            self.store.record_program_status(
                &s.row.id,
                store::SessionStatus {
                    state: lifecycle,
                    unread: s.row.unread,
                    last_active_at: time,
                },
                None,
            )?;
            s.row.state = lifecycle.into();
            s.row.last_active_at = time;
            s.row.last_error = None;
            self.push.pending = true;
            if let Some(id) = s.core_id.take() {
                let _ = self.runtime.release(id);
            }
            s.replaying = false;
            s.pending_auth = None;
            s.displaced = false;
            self.stop_vendor_lookup(index);
            self.stop_transcript(index, Instant::now());
        }
        self.inventory.ending.remove(&uuid);
        self.remove_attach(uuid);
        Ok(())
    }

    fn prepare_adoption(
        &mut self,
        remote: RemoteSession,
        read_cwd: impl FnOnce(i32) -> std::io::Result<Option<PathBuf>>,
    ) -> Result<(), Error> {
        let unavailable = || Error::AdoptionUnavailable(remote.uuid);
        let started_at = match observe::start_time(remote.pid) {
            Ok(Some(time)) => time,
            Ok(None) => {
                self.recheck_orphan(remote.uuid);
                return Err(unavailable());
            }
            Err(_) => return Err(unavailable()),
        };
        let cwd = match read_cwd(remote.pid) {
            Ok(Some(cwd)) => cwd,
            Ok(None) => {
                self.recheck_orphan(remote.uuid);
                return Err(unavailable());
            }
            Err(_) => return Err(unavailable()),
        };
        let executable = observe::executable(remote.pid).ok().flatten();
        let arguments = observe::arguments(remote.pid).ok().flatten();
        let kind = AgentKind::from_process(
            arguments.as_deref().unwrap_or_default(),
            executable.as_deref(),
        );
        self.inventory.adopting.insert(remote.uuid);
        self.git_pending.push_back((
            GitJob::Adopt {
                remote,
                started_at,
                cwd: cwd.clone(),
                kind,
            },
            cwd,
        ));
        Ok(())
    }

    fn recheck_orphan(&mut self, uuid: Uuid) {
        // List can still report no exit while anyoned is draining the last
        // output. Give that window a few observations, not a permanent timer.
        let attempts = self.inventory.orphan_rechecks.entry(uuid).or_default();
        if *attempts < ORPHAN_RECHECKS {
            *attempts += 1;
            self.schedule_list();
        }
    }

    pub(super) fn adopt_resolved(
        &mut self,
        remote: RemoteSession,
        started_at: i64,
        cwd: PathBuf,
        kind: AgentKind,
        result: Result<git::ProjectIdentity, Error>,
    ) {
        if !self.inventory.adopting.remove(&remote.uuid) {
            return;
        }
        if !matches!(observe::start_time(remote.pid), Ok(Some(time)) if time == started_at) {
            self.recheck_orphan(remote.uuid);
            return;
        }
        self.inventory.orphan_rechecks.remove(&remote.uuid);
        let adoption = (|| {
            let pid = u32::try_from(remote.pid)
                .ok()
                .filter(|&pid| pid > 1)
                .ok_or(Error::Invalid)?;
            let project = self.insert_project(result?)?;
            let empty = store::LaunchOptions::unverified();
            // The executable and cwd identify a live terminal, not the
            // original command's model, permissions or environment.
            let launch = store::SessionLaunch::WithoutProfile {
                agent_kind: kind.as_str(),
                launch: &empty,
            };
            let row = insert_session(
                &mut self.store,
                remote.uuid,
                project,
                &cwd,
                launch,
                Lifecycle::initial(kind.as_str()),
                Some((pid, started_at)),
            )?;
            let mut session = Session::new(remote.uuid, row);
            session.remote = Some(remote.size);
            let index = self.insert_ordered_session(session);
            if kind == AgentKind::Shell {
                self.subcalls.request_scan();
            }
            self.push.pending = true;
            self.runtime
                .watch_exit(remote.uuid, remote.pid)
                .map_err(Error::Runtime)?;
            self.queue_attach(index);
            Ok(())
        })();
        if let Err(error) = adoption {
            self.warn(error);
        }
    }
}

//! List is observational: only a successful compatible reply can prove absence.
use super::{
    commands::insert_session,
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
    pub known: bool,
    pub incompatible: bool,
    pub daemon_version: io::DaemonVersion,
    pub daemon_alive_sessions: usize,
    pub due: Option<Instant>,
    retry_delay: Duration,
    ending: HashSet<Uuid>,
    orphan_rechecks: HashMap<Uuid, u8>,
    adopting: HashSet<Uuid>,
}

impl Inventory {
    pub(super) fn daemon_outdated(&self) -> bool {
        matches!(self.daemon_version, io::DaemonVersion::Outdated(_))
    }
}

pub(super) enum GitJob {
    Add(CommandId),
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
        let listed = result.as_ref().map(|_| ()).map_err(|&error| error);
        if self.push.last.is_none() {
            self.push.pending = true;
        }
        match result {
            Ok(sessions) => {
                let alive = sessions
                    .iter()
                    .filter(|s| s.group_alive || s.exit.is_none())
                    .count();
                if self.inventory.daemon_alive_sessions != alive {
                    self.inventory.daemon_alive_sessions = alive;
                    self.push.pending |= self.inventory.daemon_outdated();
                }
                self.inventory.known = true;
                self.inventory.incompatible = false;
                self.inventory.retry_delay = Duration::ZERO;
                self.reconcile(sessions);
                self.subcalls.reconciled();
            }
            Err(error) => {
                // Downgrade neither Live nor Closing on failed observation.
                self.inventory.known = false;
                self.inventory.incompatible = error == RuntimeError::DaemonIncompatible;
                self.inventory.due =
                    if self.inventory.incompatible || error == RuntimeError::Stopped {
                        None
                    } else {
                        let delay = self.inventory.retry_delay.max(LIST_DELAY);
                        self.inventory.retry_delay = (delay * 2).min(MAX_LIST_DELAY);
                        Some(Instant::now() + delay)
                    };
                self.warn(Error::Runtime(error));
            }
        }
        self.restarted_daemon_listed(listed);
    }

    pub(super) fn remote_event(&mut self, event: io::RemoteEvent) {
        match event {
            io::RemoteEvent::DaemonVersion(version) => {
                if self.inventory.daemon_version != version {
                    self.inventory.daemon_version = version;
                    self.push.pending = true;
                }
            }
            io::RemoteEvent::DaemonSuspended(result) => self.daemon_suspended(result),
            io::RemoteEvent::Disconnected => {
                if self.daemon_restart.is_none() && self.inventory.daemon_outdated() {
                    self.inventory.daemon_version = io::DaemonVersion::Current;
                    self.inventory.daemon_alive_sessions = 0;
                    self.push.pending = true;
                }
                self.inventory.known = false;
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
            io::RemoteEvent::ReplayProgress(id, at) => self.replay_progress(id, at),
            io::RemoteEvent::ActivityDelivered(at) => self.trim_foreground(at),
        }
    }

    fn reconcile(&mut self, remotes: Vec<RemoteSession>) {
        let mut remotes: HashMap<_, _> = remotes.into_iter().map(|r| (r.uuid, r)).collect();
        // Iterate backwards: archive removes the row from the in-memory list.
        for index in (0..self.sessions.len()).rev() {
            let uuid = self.sessions[index].uuid;
            let result = match remotes.remove(&uuid) {
                Some(remote) => self.reconcile_known(index, remote),
                None => self.reconcile_missing(index),
            };
            if let Err(error) = result {
                self.warn(error);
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
                self.inventory.orphan_rechecks.remove(&uuid);
                if let Err(error) = self.runtime.close_remote(uuid) {
                    self.warn(Error::Runtime(error));
                }
            } else if !self.inventory.adopting.contains(&uuid) {
                let action = match self.store.session_presence(uuid_text(&uuid)) {
                    Ok(Some((true, true))) => {
                        self.runtime.close_remote(uuid).map_err(Error::Runtime)
                    }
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
            .any(|s| s.row.closing || self.inventory.ending.contains(&s.uuid))
        {
            self.schedule_list();
        }
        self.start_git();
    }

    fn reconcile_known(&mut self, index: usize, remote: RemoteSession) -> Result<(), Error> {
        let uuid = remote.uuid;
        self.sessions[index].remote = Some(remote.size);
        if let Some(exit) = remote.exit {
            self.inventory.ending.remove(&uuid);
            if self.sessions[index].row.closing {
                self.runtime.close_remote(uuid).map_err(Error::Runtime)?;
            }
            if self.sessions[index].row.reset_vendor_on_spawn {
                // List proved this replacement started, even if it already quit.
                self.mark_spawned(index, remote.pid)?;
            }
            self.exited(index, exit)?;
        } else {
            self.mark_spawned(index, remote.pid)?;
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
                self.close_or_attach(index)?;
            } else {
                self.queue_attach(index);
            }
        }
        Ok(())
    }

    fn reconcile_missing(&mut self, index: usize) -> Result<(), Error> {
        if self.daemon_restart.is_some() {
            self.remove_attach(self.sessions[index].uuid);
        }
        let s = &mut self.sessions[index];
        self.inventory.ending.remove(&s.uuid);
        let uuid = s.uuid;
        let had_remote = s.remote.take().is_some();
        if s.row.spawn_uncertain {
            self.fail_launch(index, "连接中断后，守护进程未找到本次启动的会话".into())?;
            if self.sessions[index].row.closing {
                self.archive(index)?;
            }
        } else if s.row.closing {
            // A List can overtake an already queued final summary, and its
            // reconciliation runs before the deferred summary. Let the local
            // attachment report the exit code before archiving on the next List.
            if had_remote && s.core_id.is_some() && !s.displaced && !s.ended() {
                return Ok(());
            }
            self.archive(index)?;
        } else if !s.queued_launch && !s.ended() && s.lifecycle() != Lifecycle::Dormant {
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
            let empty = store::LaunchOptions {
                model: None,
                effort: None,
                extra_args_json: "[]".into(),
                extra_env_json: "{}".into(),
                option_as_alt: "true".into(),
            };
            let launch = self
                .profiles
                .iter()
                .find(|p| p.fields.agent_kind == kind.as_str() && p.fields.is_default)
                .map_or(
                    store::SessionLaunch::WithoutProfile {
                        agent_kind: kind.as_str(),
                        launch: &empty,
                    },
                    store::SessionLaunch::Snapshot,
                );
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
            self.sessions.push(session);
            if kind == AgentKind::Shell {
                self.subcalls.request_scan();
            }
            self.push.pending = true;
            self.runtime
                .watch_exit(remote.uuid, remote.pid)
                .map_err(Error::Runtime)?;
            self.queue_attach(self.sessions.len() - 1);
            Ok(())
        })();
        if let Err(error) = adoption {
            self.warn(error);
        }
    }
}

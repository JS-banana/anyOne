use super::*;
use crate::{
    io::{DaemonProcess, RestartList},
    observe::{self, OldProcess},
};
use anyoned::protocol::Session as RemoteSession;
use std::time::Duration;

const EXIT_WAIT: Duration = Duration::from_secs(15);
const EXIT_POLL: Duration = Duration::from_millis(50);

pub(super) struct DaemonRestart {
    request: CommandId,
    phase: Phase,
}

#[derive(Clone, Copy)]
pub(super) enum DaemonReplacement {
    AwaitingExit(DaemonProcess),
    ReadyToLaunch,
}

enum Phase {
    Checking {
        generation: u64,
        alive_sessions: usize,
    },
    Disconnecting,
    Waiting {
        process: DaemonProcess,
        deadline: Instant,
        due: Instant,
    },
    Listing,
}

impl State {
    pub(super) fn start_daemon_restart(
        &mut self,
        request: CommandId,
        generation: u64,
        alive_sessions: usize,
    ) -> Result<(), Error> {
        if self.daemon_restart.is_some() {
            return Err(Error::DaemonUpdating);
        }
        if self.inventory.daemon_generation != Some(generation)
            || self.inventory.daemon_alive_sessions.is_none()
        {
            return Err(Error::Runtime(RuntimeError::DaemonChanged));
        }
        let phase = if let Some(replacement) = self.inventory.replacement {
            if let DaemonReplacement::AwaitingExit(process) = replacement
                && old_daemon(process)? == OldProcess::StillRunning
            {
                return Err(Error::DaemonRestartTimedOut);
            }
            self.mark_replacement_ready();
            self.runtime
                .list_restarted_daemon()
                .map_err(Error::Runtime)?;
            Phase::Listing
        } else {
            for index in 0..self.sessions.len() {
                let session = &self.sessions[index];
                if session.remote.is_some()
                    && !session.ended()
                    && session.needs_vendor_lookup()
                    && let Err(error) = self.lookup_vendor(index, false)
                {
                    self.warn(error);
                }
            }
            self.runtime
                .list_before_daemon_restart(generation)
                .map_err(Error::Runtime)?;
            Phase::Checking {
                generation,
                alive_sessions,
            }
        };
        self.daemon_restart = Some(DaemonRestart { request, phase });
        self.mailbox.set_daemon_updating(true);
        self.inventory.due = None;
        self.cancel_recovery();
        self.supersede_attach_focus();
        self.reject_pending_launches_for_update();
        self.push_snapshot();
        Ok(())
    }

    pub(super) fn listing(&self) -> bool {
        self.inventory.listing
            || self.daemon_restart.as_ref().is_some_and(|restart| {
                matches!(restart.phase, Phase::Checking { .. } | Phase::Listing)
            })
    }

    pub(super) fn daemon_restart_listed(
        &mut self,
        stage: RestartList,
        result: Result<Vec<RemoteSession>, RuntimeError>,
    ) {
        let phase = self.daemon_restart.as_ref().map(|restart| &restart.phase);
        match (stage, phase) {
            (RestartList::Before, Some(Phase::Checking { .. })) => {
                self.daemon_restart_checked(result)
            }
            (RestartList::After, Some(Phase::Listing)) => self.restarted_daemon_listed(result),
            _ => (),
        }
    }

    fn daemon_restart_checked(&mut self, result: Result<Vec<RemoteSession>, RuntimeError>) {
        let Some(DaemonRestart {
            phase:
                Phase::Checking {
                    generation,
                    alive_sessions,
                },
            ..
        }) = self.daemon_restart.as_ref()
        else {
            return;
        };
        let (generation, confirmed_count) = (*generation, *alive_sessions);
        let result = result.map_err(Error::Runtime).and_then(|sessions| {
            if self.inventory.daemon_generation != Some(generation)
                || self.update_daemon_session_count(&sessions) > confirmed_count
            {
                return Err(Error::Runtime(RuntimeError::DaemonChanged));
            }
            if let Err(error) = self.ensure_live_sessions_adopted(&sessions) {
                self.schedule_list();
                return Err(error);
            }
            self.runtime
                .suspend_daemon(generation)
                .map_err(Error::Runtime)
        });
        match result {
            Ok(()) => {
                if let Some(restart) = &mut self.daemon_restart {
                    restart.phase = Phase::Disconnecting;
                }
            }
            Err(error) => self.finish_daemon_restart(Err(error)),
        }
    }

    pub(super) fn daemon_restart_ready(
        &mut self,
        result: Result<Option<DaemonProcess>, RuntimeError>,
    ) {
        let Some(restart) = &mut self.daemon_restart else {
            return;
        };
        if matches!(result, Ok(None))
            && matches!(restart.phase, Phase::Checking { .. } | Phase::Disconnecting)
        {
            return self.finish_daemon_restart(Ok(()));
        }
        if !matches!(restart.phase, Phase::Disconnecting) {
            return;
        }
        match result
            .map_err(Error::Runtime)
            .and_then(|process| process.ok_or(Error::Invalid))
            .and_then(|process| terminate(process).map(|signaled| (process, signaled)))
        {
            Ok((process, true)) => {
                let now = Instant::now();
                restart.phase = Phase::Waiting {
                    process,
                    deadline: now + EXIT_WAIT,
                    due: now + EXIT_POLL,
                };
            }
            Ok((_, false)) => self.connect_restarted_daemon(),
            Err(error) => self.finish_daemon_restart(Err(error)),
        }
    }

    pub(super) fn daemon_restart_deadline(&self) -> Option<Instant> {
        match self.daemon_restart.as_ref()?.phase {
            Phase::Waiting { due, .. } => Some(due),
            _ => None,
        }
    }

    pub(super) fn tick_daemon_restart(&mut self, now: Instant) {
        let Some(restart) = &mut self.daemon_restart else {
            return;
        };
        let Phase::Waiting {
            process,
            deadline,
            ref mut due,
        } = restart.phase
        else {
            return;
        };
        if now >= *due {
            match old_daemon(process) {
                Ok(OldProcess::Gone) => self.connect_restarted_daemon(),
                Ok(OldProcess::StillRunning) if now < deadline => {
                    *due = (now + EXIT_POLL).min(deadline);
                }
                Ok(OldProcess::StillRunning) => {
                    self.inventory.replacement = Some(DaemonReplacement::AwaitingExit(process));
                    self.finish_daemon_restart(Err(Error::DaemonRestartTimedOut));
                }
                Err(error) => self.finish_daemon_restart(Err(error)),
            }
        }
    }

    pub(super) fn mark_replacement_ready(&mut self) {
        self.inventory.due = None;
        self.inventory.known = false;
        self.inventory.replacement = Some(DaemonReplacement::ReadyToLaunch);
        // A confirmed exit proves that there are no remaining sessions to end,
        // even when the replacement could not start and return a list.
        self.inventory.daemon_alive_sessions = Some(0);
        self.push.pending = true;
    }

    fn connect_restarted_daemon(&mut self) {
        self.mark_replacement_ready();
        match self.runtime.list_restarted_daemon() {
            Ok(()) => {
                if let Some(restart) = &mut self.daemon_restart {
                    restart.phase = Phase::Listing;
                }
            }
            Err(error) => self.finish_daemon_restart(Err(Error::Runtime(error))),
        }
    }

    fn restarted_daemon_listed(&mut self, result: Result<Vec<RemoteSession>, RuntimeError>) {
        let received = result.is_ok();
        let result = match self.apply_list(result) {
            Err(error) if received => {
                self.schedule_list();
                Err(Error::DaemonReconcile(match error {
                    Error::Store(error) => error.to_string(),
                    _ => format!("{error:?}"),
                }))
            }
            Ok(()) if self.inventory.daemon_outdated() => {
                Err(Error::Runtime(RuntimeError::DaemonChanged))
            }
            result => result,
        };
        self.finish_daemon_restart(result);
    }

    pub(super) fn finish_daemon_restart(&mut self, result: Result<(), Error>) {
        if let Some(restart) = self.daemon_restart.take() {
            let resumed = self.runtime.unsuspend_daemon().map_err(Error::Runtime);
            let result = result.and(resumed).map(|()| Outcome::Done);
            self.mailbox.set_daemon_updating(false);
            if !self.inventory.known
                && self.inventory.replacement.is_none()
                && !self.awaiting_uuid_release()
            {
                self.schedule_list();
            }
            for index in (0..self.sessions.len()).rev() {
                if let Err(error) = self.try_archive_closed(index) {
                    self.warn(error);
                }
            }
            self.push_snapshot();
            self.complete(restart.request, result);
        }
    }
}

fn old_daemon(process: DaemonProcess) -> Result<OldProcess, Error> {
    observe::confirm_old_process(process.pid, process.started_at)
        .map_err(|_| Error::Runtime(RuntimeError::DaemonProcessUnavailable))
}

fn terminate(process: DaemonProcess) -> Result<bool, Error> {
    if old_daemon(process)? == OldProcess::Gone {
        return Ok(false);
    }
    match process.signal(libc::SIGTERM) {
        Ok(()) => Ok(true),
        Err(error) if error.raw_os_error() == Some(libc::ESRCH) => Ok(false),
        Err(error) => Err(error.into()),
    }
}

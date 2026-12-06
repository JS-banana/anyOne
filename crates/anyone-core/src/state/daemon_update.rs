use super::*;
use crate::{
    io::{DaemonProcess, DaemonVersion},
    observe::{self, OldProcess},
};
use std::time::Duration;

const EXIT_WAIT: Duration = Duration::from_secs(15);
const EXIT_POLL: Duration = Duration::from_millis(50);

pub(super) struct DaemonRestart {
    request: CommandId,
    process: DaemonProcess,
    phase: Phase,
}

enum Phase {
    Disconnecting,
    Waiting { deadline: Instant, due: Instant },
    Listing,
}

impl State {
    pub(super) fn start_daemon_restart(&mut self, request: CommandId) -> Result<(), Error> {
        if self.daemon_restart.is_some() {
            return Err(Error::DaemonUpdating);
        }
        let process = match self.inventory.daemon_version {
            DaemonVersion::Outdated(Some(process)) => process,
            DaemonVersion::Outdated(None) => return Err(Error::DaemonProcessUnavailable),
            DaemonVersion::Current => return Err(Error::Invalid),
        };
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
            .suspend_daemon(process)
            .map_err(Error::Runtime)?;
        self.daemon_restart = Some(DaemonRestart {
            request,
            process,
            phase: Phase::Disconnecting,
        });
        self.mailbox.set_daemon_updating(true);
        self.inventory.due = None;
        self.cancel_recovery();
        self.supersede_attach_focus();
        self.reject_pending_launches_for_update();
        self.push_snapshot();
        Ok(())
    }

    pub(super) fn daemon_suspended(&mut self, result: Result<(), RuntimeError>) {
        let Some(restart) = &mut self.daemon_restart else {
            return;
        };
        match result
            .map_err(Error::Runtime)
            .and_then(|()| terminate(restart.process))
        {
            Ok(true) => {
                let now = Instant::now();
                restart.phase = Phase::Waiting {
                    deadline: now + EXIT_WAIT,
                    due: now + EXIT_POLL,
                };
            }
            Ok(false) => self.connect_restarted_daemon(),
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
            deadline,
            ref mut due,
        } = restart.phase
        else {
            return;
        };
        if now >= *due {
            match old_daemon(restart.process) {
                Ok(OldProcess::Gone) => self.connect_restarted_daemon(),
                Ok(OldProcess::StillRunning) if now < deadline => {
                    *due = (now + EXIT_POLL).min(deadline);
                }
                Ok(OldProcess::StillRunning) => {
                    self.finish_daemon_restart(Err(Error::DaemonRestartTimedOut));
                }
                Err(error) => self.finish_daemon_restart(Err(error)),
            }
        }
    }

    fn connect_restarted_daemon(&mut self) {
        self.inventory.due = None;
        self.inventory.daemon_version = DaemonVersion::Current;
        self.inventory.daemon_alive_sessions = 0;
        match self.runtime.list_restarted_daemon() {
            Ok(()) => {
                self.inventory.listing = true;
                if let Some(restart) = &mut self.daemon_restart {
                    restart.phase = Phase::Listing;
                }
            }
            Err(error) => self.finish_daemon_restart(Err(Error::Runtime(error))),
        }
    }

    pub(super) fn restarted_daemon_listed(&mut self, result: Result<(), RuntimeError>) {
        if self
            .daemon_restart
            .as_ref()
            .is_some_and(|restart| matches!(restart.phase, Phase::Listing))
        {
            let result = result.map_err(Error::Runtime).and_then(|()| {
                if self.inventory.daemon_version == DaemonVersion::Current {
                    Ok(())
                } else {
                    Err(Error::Runtime(RuntimeError::NotRunning))
                }
            });
            self.finish_daemon_restart(result);
        }
    }

    pub(super) fn finish_daemon_restart(&mut self, result: Result<(), Error>) {
        if let Some(restart) = self.daemon_restart.take() {
            let resumed = self.runtime.unsuspend_daemon().map_err(Error::Runtime);
            let result = result.and(resumed).map(|()| Outcome::Done);
            self.mailbox.set_daemon_updating(false);
            if !self.inventory.known {
                self.schedule_list();
            }
            self.push_snapshot();
            self.complete(restart.request, result);
        }
    }
}

fn old_daemon(process: DaemonProcess) -> Result<OldProcess, Error> {
    observe::confirm_old_process(process.pid, process.started_at)
        .map_err(|_| Error::DaemonProcessUnavailable)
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

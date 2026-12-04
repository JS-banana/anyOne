use super::{model::now, *};
use crate::{
    agents::{self, AgentKind, LaunchError, RecoveryMode},
    observe::{self, OldProcess},
};
use std::time::Duration;

const PROCESS_POLL: Duration = Duration::from_millis(200);
const PROCESS_WAIT: Duration = Duration::from_secs(3);

pub(super) struct Recovery {
    pub uuid: Uuid,
    request: CommandId,
    deadline: Instant,
    due: Option<Instant>,
}

enum RecoveryStep {
    Wait(Option<Instant>),
    Finished,
}

impl State {
    pub(super) fn request_focus(&mut self, request: CommandId, uuid: Uuid) {
        if let Err(error) = self.focus(request, uuid) {
            self.complete(request, Err(error));
        }
    }

    fn focus(&mut self, request: CommandId, uuid: Uuid) -> Result<(), Error> {
        let index = self.index(uuid)?;
        if let Some(job) = &mut self.recovery {
            if job.uuid == uuid {
                let previous = std::mem::replace(&mut job.request, request);
                self.complete(previous, Ok(Outcome::Done));
                return Ok(());
            }
            self.cancel_recovery();
        }
        let dormant = self.sessions[index].lifecycle() == Lifecycle::Dormant;
        if !dormant {
            self.attach(index)?;
        }
        self.clear_unread(index)?;
        self.focused = Some(uuid);
        self.push_snapshot();
        if dormant {
            let now = Instant::now();
            self.recovery = Some(Recovery {
                uuid,
                request,
                deadline: now + PROCESS_WAIT,
                due: Some(now),
            });
        } else {
            self.complete(request, Ok(Outcome::Done));
        }
        Ok(())
    }

    pub(super) fn cancel_recovery(&mut self) {
        if let Some(job) = self.recovery.take() {
            // The earlier focus was accepted, then superseded by another action.
            self.complete(job.request, Ok(Outcome::Done));
        }
    }

    pub(super) fn recovery_deadline(&self) -> Option<Instant> {
        self.recovery.as_ref()?.due
    }

    pub(super) fn wake_recovery_after_hydration(&mut self) {
        if let Some(job) = &mut self.recovery {
            job.due.get_or_insert_with(Instant::now);
        }
    }

    pub(super) fn tick_recovery(&mut self) {
        let Some(mut job) = self.recovery.take() else {
            return;
        };
        let result = self.index(job.uuid).and_then(|index| {
            let result = self.recover_session(index, job.deadline);
            if self.sessions[index].lifecycle() == Lifecycle::Dormant
                && let Err(error) = &result
                && let Some(reason) = match error {
                    Error::OldProcessRunning => Some("原进程正在收尾，稍后再试".to_owned()),
                    Error::OldProcessUnavailable => {
                        Some("无法确认原进程已退出，稍后再试".to_owned())
                    }
                    Error::Launch(error) => Some(error.to_string()),
                    _ => None,
                }
            {
                self.recovery_failed(index, &reason)?;
                self.push_snapshot();
            }
            result
        });
        match result {
            Ok(RecoveryStep::Wait(due)) => {
                job.due = due;
                self.recovery = Some(job);
            }
            Ok(RecoveryStep::Finished) => self.complete(job.request, Ok(Outcome::Done)),
            Err(error) => self.complete(job.request, Err(error)),
        }
    }

    fn recover_session(&mut self, index: usize, deadline: Instant) -> Result<RecoveryStep, Error> {
        let s = &self.sessions[index];
        if s.lifecycle() != Lifecycle::Dormant {
            // A compatible List may rediscover the original daemon while waiting.
            self.attach(index)?;
            self.push_snapshot();
            return Ok(RecoveryStep::Finished);
        }
        let process = if let (Some(pid), Some(started)) = (s.row.pid, s.row.pid_started_at) {
            let pid = i32::try_from(pid).map_err(|_| Error::OldProcessUnavailable)?;
            observe::confirm_old_process(pid, started)
        } else {
            observe::session_process(s.uuid.as_bytes()).and_then(|found| {
                if found == OldProcess::Gone
                    && let Some(pid) = s.row.pid
                {
                    // With only a PID, a live process may still be the original,
                    // even if Darwin hid its environment.
                    let pid = i32::try_from(pid).map_err(|_| std::io::ErrorKind::InvalidData)?;
                    if observe::start_time(pid)?.is_some() {
                        return Ok(OldProcess::StillRunning);
                    }
                }
                Ok(found)
            })
        };
        if process.map_err(|_| Error::OldProcessUnavailable)? == OldProcess::StillRunning {
            let now = Instant::now();
            if now >= deadline {
                return Err(Error::OldProcessRunning);
            }
            return Ok(RecoveryStep::Wait(Some((now + PROCESS_POLL).min(deadline))));
        }
        if !Path::new(&s.row.cwd).is_dir() {
            return Err(Error::Launch(LaunchError::CwdUnavailable));
        }
        let kind =
            AgentKind::parse(&s.row.agent_kind).ok_or(Error::Launch(LaunchError::UnknownAgent))?;
        if self.hydrated.is_none() && self.hydrating() {
            return Ok(RecoveryStep::Wait(None));
        }
        let dirs = self.vendor_directories(index);
        if matches!(kind, AgentKind::Claude | AgentKind::Pi)
            && s.row.transcript_path.is_none()
            && let Some(dirs) = &dirs
            && let Some(binding) = agents::scan_vendor_session(&s.row, dirs)
        {
            self.bind_vendor(index, binding)?;
        }
        let hydrated = self
            .hydrated
            .as_ref()
            .ok_or(Error::Launch(LaunchError::MissingCli(kind)))?;
        let s = &self.sessions[index];
        let spec = agents::recover_in_environment(
            &s.row,
            &hydrated.detection,
            hydrated.for_session(&s.row.id),
            dirs.as_ref(),
        )
        .map_err(Error::Launch)?;

        let s = &mut self.sessions[index];
        let keep_vendor = spec.mode == RecoveryMode::Resume;
        let time = now()?;
        self.store.begin_recovery(&s.row.id, time, keep_vendor)?;
        s.row.state = Lifecycle::Starting.as_str().into();
        s.row.last_active_at = time;
        s.row.last_error = None;
        s.row.last_exit_code = None;
        s.row.last_exit_signal = None;
        s.row.pid = None;
        s.row.pid_started_at = None;
        s.terminal_title = None;
        s.agy_auth_grace = None;
        if !keep_vendor {
            s.row.vendor_session_id = None;
            s.row.transcript_path = None;
            s.title_scan = agents::TitleScan::default();
        }
        self.stop_vendor_lookup(index);
        self.push_snapshot();
        // Spawn automatically attaches the new PTY under the same UUID.
        self.dispatch_spawn(index, Ok(spec.launch), true)?;
        Ok(RecoveryStep::Finished)
    }

    pub(super) fn recovery_failed(&mut self, index: usize, reason: &str) -> Result<(), Error> {
        let s = &mut self.sessions[index];
        let state = Lifecycle::Dormant.as_str();
        let time = if s.row.state == state {
            s.row.last_active_at
        } else {
            now()?
        };
        self.store.record_program_status(
            &s.row.id,
            store::SessionStatus {
                state,
                unread: s.row.unread,
                last_active_at: time,
            },
            Some(reason),
        )?;
        s.row.state = state.into();
        s.row.last_active_at = time;
        s.row.last_error = Some(reason.into());
        self.push.pending = true;
        Ok(())
    }
}

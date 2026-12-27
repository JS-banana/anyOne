use super::{
    model::{Session, now},
    *,
};
use crate::{
    agents::{self, AgentKind, LaunchError, RecoveryMode},
    observe::{self, SessionProcess},
};
use std::time::Duration;

const PROCESS_POLL: Duration = Duration::from_millis(200);
const PROCESS_WAIT: Duration = Duration::from_secs(3);
const CONFIRMATION_REASON: &str = "无法确认上次启动的进程已经退出";

impl Session {
    // A tool can outlive the leader, even in a different process group.
    // A reused PID no longer identifies our terminal, but the UUID still does.
    fn has_recovery_workers(&self, terminal: Option<i32>) -> Result<bool, Error> {
        let targets = std::collections::HashSet::from([self.uuid]);
        let terminals = terminal.into_iter().map(|pid| (pid, self.uuid)).collect();
        Ok(!observe::session_workers(&targets, &terminals)
            .map_err(|_| Error::OldProcessUnavailable)?
            .is_empty())
    }

    pub(super) fn needs_recovery_confirmation(&self) -> bool {
        self.lifecycle() == Lifecycle::Dormant
            && self.row.last_error.as_deref() == Some(CONFIRMATION_REASON)
    }
}

pub(super) struct Recovery {
    pub uuid: Uuid,
    request: CommandId,
    deadline: Instant,
    due: Option<Instant>,
    confirmed: bool,
    approved: bool,
}

enum RecoveryStep {
    Wait(Option<Instant>),
    Handled,
    Finished,
}

impl State {
    pub(super) fn request_focus(
        &mut self,
        request: CommandId,
        uuid: Uuid,
        at: Instant,
        recover: bool,
    ) {
        if let Err(error) = self.focus(request, uuid, at, recover) {
            self.complete(request, Err(error));
        }
    }

    fn focus(
        &mut self,
        request: CommandId,
        uuid: Uuid,
        at: Instant,
        recover: bool,
    ) -> Result<(), Error> {
        let index = self.index(uuid)?;
        if matches!(
            self.launch_review,
            Some((_, commands::ReviewedLaunch::Recover { .. }))
        ) {
            self.launch_review = None;
        }
        if let Some(job) = &mut self.recovery {
            if job.uuid == uuid {
                let previous = std::mem::replace(&mut job.request, request);
                self.complete(previous, Ok(Outcome::Done));
                return Ok(());
            }
            self.cancel_recovery();
        }
        let dormant = self.sessions[index].lifecycle() == Lifecycle::Dormant;
        if self.sessions[index].displaced {
            return Err(Error::Detached);
        }
        self.publish_focus(Some(index), at);
        if !dormant {
            self.attach_focus(index, request)?;
        } else if recover {
            self.queue_recovery(request, uuid, false, false);
        } else {
            // The daemon can disappear after the UI took its snapshot.
            // Keep focus and the recovery prompt, but never start a process here.
            self.complete(request, Ok(Outcome::Done));
        }
        Ok(())
    }

    // Notifications share the focus publication, never the recovery queue or
    // permission review above. The window binds only after this snapshot.
    pub(super) fn publish_focus(&mut self, index: Option<usize>, at: Instant) {
        self.supersede_attach_focus();
        self.focused = index.map(|i| self.sessions[i].uuid);
        if let Some(index) = index {
            let project = self.sessions[index].row.project_id;
            let cwd = self.sessions[index].row.cwd.clone();
            self.select_git_directory(project, &cwd);
        }
        self.record_foreground(at);
        self.push_snapshot();
    }

    pub(super) fn confirm_recovery(&mut self, request: CommandId, uuid: Uuid) {
        if self.focused == Some(uuid)
            && self
                .index(uuid)
                .is_ok_and(|index| self.sessions[index].needs_recovery_confirmation())
        {
            self.cancel_recovery();
            self.queue_recovery(request, uuid, true, false);
        } else {
            self.complete(request, Err(Error::Invalid));
        }
    }

    pub(super) fn queue_recovery(
        &mut self,
        request: CommandId,
        uuid: Uuid,
        confirmed: bool,
        approved: bool,
    ) {
        let now = Instant::now();
        self.recovery = Some(Recovery {
            uuid,
            request,
            deadline: now + PROCESS_WAIT,
            due: Some(now),
            confirmed,
            approved,
        });
    }

    pub(super) fn cancel_recovery(&mut self) {
        if let Some(job) = self.recovery.take() {
            // The earlier focus was accepted, then superseded by another action.
            self.complete(job.request, Ok(Outcome::Done));
        }
    }

    pub(super) fn recovery_deadline(&self) -> Option<Instant> {
        if self.spawning.is_some() {
            return None;
        }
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
            let result = self.recover_session(index, &job);
            if self.sessions[index].lifecycle() == Lifecycle::Dormant
                && let Err(error) = &result
                && let Some(reason) = match error {
                    Error::OldProcessRunning => Some("原进程正在收尾，稍后再试".to_owned()),
                    Error::RecoveryConfirmationRequired => Some(CONFIRMATION_REASON.to_owned()),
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
            Ok(RecoveryStep::Handled) => (),
            Err(error) => self.complete(job.request, Err(error)),
        }
    }

    fn recover_session(&mut self, index: usize, job: &Recovery) -> Result<RecoveryStep, Error> {
        let deadline = job.deadline;
        let s = &self.sessions[index];
        if s.lifecycle() != Lifecycle::Dormant {
            // A compatible List may rediscover the original daemon while waiting.
            self.queue_attach(index);
            self.push_snapshot();
            return Ok(RecoveryStep::Finished);
        }
        let running = if let (Some(pid), Some(started)) = (s.row.pid, s.row.pid_started_at) {
            let pid = i32::try_from(pid).map_err(|_| Error::OldProcessUnavailable)?;
            match observe::start_time(pid).map_err(|_| Error::OldProcessUnavailable)? {
                Some(current) => current == started || s.has_recovery_workers(None)?,
                None => s.has_recovery_workers(Some(pid))?,
            }
        } else if s.row.dispatched_at.is_some() || s.row.pid.is_some() {
            #[cfg(not(test))]
            let scan = observe::session_process(s.uuid.as_bytes());
            #[cfg(test)]
            let scan = (self.scan_session)(s.uuid.as_bytes());
            let scan = scan.unwrap_or(SessionProcess::Incomplete);
            let live_pid = s
                .row
                .pid
                .and_then(|pid| i32::try_from(pid).ok())
                .is_some_and(|pid| matches!(observe::start_time(pid), Ok(Some(_))));
            match scan {
                SessionProcess::Running => true,
                _ if live_pid => true,
                SessionProcess::Incomplete if !job.confirmed => {
                    return Err(Error::RecoveryConfirmationRequired);
                }
                _ => false,
            }
        } else if s.row.last_exit_code.is_some() || s.row.last_exit_signal.is_some() {
            s.has_recovery_workers(None)?
        } else {
            false
        };
        if running {
            let now = Instant::now();
            if now >= deadline {
                return Err(Error::OldProcessRunning);
            }
            return Ok(RecoveryStep::Wait(Some((now + PROCESS_POLL).min(deadline))));
        }
        if !Path::new(&s.row.cwd).is_dir() {
            return Err(Error::Launch(LaunchError::CwdUnavailable));
        }
        if s.transcript_replaced() {
            return Err(Error::Launch(LaunchError::TranscriptUnverified));
        }
        let kind =
            AgentKind::parse(&s.row.agent_kind).ok_or(Error::Launch(LaunchError::UnknownAgent))?;
        if self.hydrated.is_none() && self.hydrating() {
            return Ok(RecoveryStep::Wait(None));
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
            None,
            Some(agents::TapInvocation::new(
                &self.home,
                self.tap_executable.as_deref(),
            )),
        )
        .map_err(Error::Launch)?;

        let risks = agents::launch_risks(kind, &s.row.launch).map_err(Error::Launch)?;
        if risks != 0 && !job.approved {
            self.launch_review = Some((
                job.request,
                commands::ReviewedLaunch::Recover {
                    uuid: job.uuid,
                    dispatched: s.row.dispatched_at,
                    confirmed: job.confirmed,
                },
            ));
            self.complete(
                job.request,
                Ok(Outcome::LaunchReview {
                    agent: kind,
                    risks,
                    recovery: Some(job.uuid),
                }),
            );
            return Ok(RecoveryStep::Handled);
        }
        let s = &mut self.sessions[index];
        let reset_vendor = spec.mode != RecoveryMode::Resume;
        let time = now()?;
        self.store.begin_recovery(&s.row.id, time, reset_vendor)?;
        s.row.state = Lifecycle::Starting.as_str().into();
        s.row.last_active_at = time;
        s.row.last_error = None;
        s.row.last_exit_code = None;
        s.row.last_exit_signal = None;
        s.row.pid = None;
        s.row.pid_started_at = None;
        s.terminal_title = None;
        s.agy_auth_grace = None;
        s.pending_auth = None;
        s.row.reset_vendor_on_spawn = reset_vendor;
        self.stop_vendor_lookup(index);
        self.push_snapshot();
        // Spawn automatically attaches the new PTY under the same UUID.
        self.dispatch_spawn(job.request, index, Ok(spec.launch), true)?;
        Ok(RecoveryStep::Handled)
    }

    pub(super) fn recovery_failed(&mut self, index: usize, reason: &str) -> Result<(), Error> {
        let s = &mut self.sessions[index];
        let state = Lifecycle::Dormant.as_str();
        let time = if s.row.state == state {
            s.row.last_active_at
        } else {
            now()?
        };
        self.store
            .record_recovery_failure(&s.row.id, time, reason)?;
        s.row.state = state.into();
        s.row.last_active_at = time;
        s.row.last_error = Some(reason.into());
        s.row.reset_vendor_on_spawn = false;
        self.push.pending = true;
        Ok(())
    }
}

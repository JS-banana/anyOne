use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WaitingKind {
    Permission,
    Question,
    Auth,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Lifecycle {
    Starting,
    Running,
    WaitingInput(WaitingKind),
    Ready,
    Exited,
    Error,
    Dormant,
    Closing,
}

impl Lifecycle {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Starting => "Starting",
            Self::Running => "Running",
            Self::WaitingInput(WaitingKind::Permission) => "WaitingPermission",
            Self::WaitingInput(WaitingKind::Question) => "WaitingQuestion",
            Self::WaitingInput(WaitingKind::Auth) => "WaitingAuth",
            Self::Ready => "Ready",
            Self::Exited => "Exited",
            Self::Error => "Error",
            Self::Dormant => "Dormant",
            Self::Closing => "Closing",
        }
    }

    pub(super) fn from_row(row: &store::Session) -> Self {
        match row.state.as_str() {
            "Live" => Self::initial(&row.agent_kind),
            "Starting" => Self::Starting,
            "Running" => Self::Running,
            "WaitingPermission" => Self::WaitingInput(WaitingKind::Permission),
            "WaitingQuestion" => Self::WaitingInput(WaitingKind::Question),
            "WaitingAuth" => Self::WaitingInput(WaitingKind::Auth),
            "Ready" => Self::Ready,
            "Exited" => Self::Exited,
            "Error" => Self::Error,
            "Closing" => Self::Closing,
            _ => Self::Dormant,
        }
    }

    pub(super) fn initial(agent: &str) -> Self {
        if agent == "shell" {
            Self::Ready
        } else {
            Self::Starting
        }
    }

    fn from_program(status: &ProgramStatus) -> Option<Self> {
        Some(match (status.state, status.kind) {
            (0 | 2, _) => Self::Ready,
            (1, _) => Self::Running,
            (3, 1) => Self::WaitingInput(WaitingKind::Permission),
            (3, 2) => Self::WaitingInput(WaitingKind::Question),
            (3, 3) => Self::WaitingInput(WaitingKind::Auth),
            (4, _) => Self::Error,
            _ => return None,
        })
    }
}

impl State {
    pub(super) fn apply_statuses(&mut self, index: usize, summary: &Summary) -> Result<(), Error> {
        let s = &mut self.sessions[index];
        if s.row.closing || s.ended() || s.row.agent_kind == "shell" {
            return Ok(());
        }
        let mut lifecycle = s.lifecycle();
        let mut reason = s.row.last_error.as_deref();
        let mut changed = false;
        for change in &summary.status_changes {
            let status = &change.status;
            let Some(next) = Lifecycle::from_program(status) else {
                continue;
            };
            if status.state == 0 {
                s.agy_auth_grace = None;
            }
            if next == Lifecycle::WaitingInput(WaitingKind::Auth)
                && s.agy_auth_grace.is_some_and(|until| change.at < until)
            {
                continue;
            }
            reason = (next == Lifecycle::Error).then(|| {
                if status.message.is_empty() {
                    "Agent 报告错误"
                } else {
                    &status.message
                }
            });
            changed |= lifecycle != next;
            lifecycle = next;
        }
        if changed || reason != s.row.last_error.as_deref() {
            let time = if changed {
                model::now()?
            } else {
                s.row.last_active_at
            };
            self.store.record_program_status(
                &s.row.id,
                store::SessionStatus {
                    state: lifecycle.as_str(),
                    unread: s.row.unread,
                    last_active_at: time,
                },
                reason,
            )?;
            s.row.state = lifecycle.as_str().into();
            s.row.last_error = reason.map(str::to_owned);
            s.row.last_active_at = time;
            self.push.pending = true;
        }
        Ok(())
    }
}

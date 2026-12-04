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
            "Exited"
                if row.last_exit_code.is_some_and(|code| code != 0)
                    || row.last_exit_signal.is_some() =>
            {
                Self::Error
            }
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
        if summary.replay_baseline && summary.replay_saw_idle {
            s.agy_auth_grace = None;
        }
        let mut reason = s.row.last_error.as_deref();
        let mut unread = s.row.unread;
        let mut notifications = Vec::new();
        let background = !self.app_active || self.focused != Some(s.uuid);
        let mut changed = false;
        let mut running_since = Vec::new();
        let mut read_title = false;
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
            // done and idle are distinct reports but both display as Ready.
            read_title |= lifecycle != next || next == Lifecycle::Ready;
            if lifecycle != next {
                changed = true;
                if next == Lifecycle::Running && !summary.replay_baseline && summary.exit.is_none()
                {
                    running_since.push(change.at);
                }
                if !summary.replay_baseline && change.has_user_input && background {
                    match next {
                        Lifecycle::WaitingInput(kind) => {
                            unread = true;
                            notifications.push(match kind {
                                WaitingKind::Permission => "等你确认权限",
                                WaitingKind::Question => "等你回答提问",
                                WaitingKind::Auth => "等你登录",
                            });
                        }
                        Lifecycle::Ready => {
                            unread = true;
                            if lifecycle == Lifecycle::Running {
                                notifications.push("已完成");
                            }
                        }
                        _ => (),
                    }
                }
            }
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
                    unread,
                    last_active_at: time,
                },
                reason,
            )?;
            s.row.state = lifecycle.as_str().into();
            s.row.unread = unread;
            s.row.last_error = reason.map(str::to_owned);
            s.row.last_active_at = time;
            self.push.pending = true;
        }
        for since in running_since {
            s.schedule_vendor_lookup(since);
        }
        if read_title {
            self.read_title(index);
        }
        let s = &self.sessions[index];
        for body in notifications {
            let title = s
                .display_title()
                .filter(|title| !title.trim().is_empty())
                .unwrap_or("新会话");
            (self.events)(Event::Notification(
                s.uuid,
                &Notification {
                    title: title.to_owned(),
                    body: format!("{} · {body}", s.row.agent_kind),
                },
            ));
        }
        Ok(())
    }

    pub(super) fn clear_unread(&mut self, index: usize) -> Result<(), Error> {
        let s = &mut self.sessions[index];
        if s.row.unread {
            self.store.update_session_status(
                &s.row.id,
                store::SessionStatus {
                    state: &s.row.state,
                    unread: false,
                    last_active_at: s.row.last_active_at,
                },
            )?;
            s.row.unread = false;
        }
        Ok(())
    }
}

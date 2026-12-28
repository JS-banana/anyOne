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
                if !row.closing
                    && (row.last_exit_code.is_some_and(|code| code != 0)
                        || row.last_exit_signal.is_some()) =>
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

    pub(super) fn from_program(status: &ProgramStatus) -> Option<Self> {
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

// Both the title and OSC 9/777 payload can contain prompts or paths. Keep
// terminal protocol data inside the terminal, including for the fallback.
fn session_notification(agent: &str, status: &str) -> Notification {
    use crate::agents::AgentKind;
    let label = match AgentKind::parse(agent) {
        None | Some(AgentKind::Shell) => "终端",
        Some(kind) => kind.as_str(),
    };
    Notification {
        title: "会话提醒".into(),
        body: format!("{label} · {status}"),
    }
}

impl model::Session {
    pub(super) fn notification<'a>(
        &self,
        note: &'a Notification,
        subcall: Option<u64>,
    ) -> Event<'a> {
        Event::Notification {
            uuid: self.uuid,
            run_us: self.run_us(),
            note,
            subcall,
        }
    }
}

impl State {
    pub(super) fn set_reading_window(&mut self, visible: bool, at: Instant) {
        self.reading_window_visible = visible;
        if !visible {
            self.record_foreground(at);
        }
    }

    fn reading_index(&self, target: Reading) -> Option<usize> {
        if !self.app_active || !self.reading_window_visible || self.focused != Some(target.uuid) {
            return None;
        }
        let index = self.index(target.uuid).ok()?;
        let s = &self.sessions[index];
        (s.readable() && s.core_id == target.core_id && s.run_us() == target.run_us)
            .then_some(index)
    }

    pub(super) fn set_reader(&mut self, reader: Option<Reading>, at: Instant) -> Result<(), Error> {
        if let Some(target) = reader {
            let index = self.reading_index(target).ok_or(Error::Invalid)?;
            let s = &mut self.sessions[index];
            if s.read_version != target.version {
                return Err(Error::Invalid);
            }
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
                self.push.pending = true;
            }
        }
        self.reader = reader;
        self.record_foreground(at);
        Ok(())
    }

    pub(super) fn record_foreground(&mut self, at: Instant) {
        // This history suppresses redundant notifications while a terminal
        // remains on screen. Only a receipt for the exact new event clears it.
        if self
            .reader
            .is_some_and(|target| self.reading_index(target).is_none())
        {
            self.reader = None;
        }
        let focused = self.reader.map(|target| target.uuid);
        if self.foreground.last().and_then(|&(_, uuid)| uuid) != focused {
            let at = self
                .foreground
                .last()
                .map_or(at, |(previous, _)| at.max(*previous));
            self.foreground.push((at, focused));
            self.runtime.request_activity_watermark();
        }
    }

    pub(super) fn trim_foreground(&mut self, delivered: Instant) {
        let delivered = self
            .activity_delivered
            .map_or(delivered, |previous| previous.max(delivered));
        self.activity_delivered = Some(delivered);
        let oldest = self
            .sessions
            .iter()
            .filter_map(|s| s.pending_auth.as_ref().map(|(change, _)| change.at))
            .fold(delivered, Instant::min);
        let before = self.foreground.partition_point(|(at, _)| *at <= oldest);
        self.foreground.drain(..before.saturating_sub(1));
    }

    pub(super) fn auth_deadline(&self) -> Option<Instant> {
        self.sessions
            .iter()
            .filter_map(|s| {
                s.pending_auth.as_ref()?;
                s.agy_auth_grace
            })
            .min()
    }

    pub(super) fn tick_auth(&mut self) {
        let now = Instant::now();
        for index in 0..self.sessions.len() {
            let s = &mut self.sessions[index];
            if !s.agy_auth_grace.is_some_and(|due| due <= now) {
                continue;
            }
            let Some((auth, replay)) = s.pending_auth.take() else {
                continue;
            };
            if s.core_id
                .and_then(|id| self.runtime.last_program_report(id))
                .is_some_and(|last| last > auth.at)
            {
                // A later report is already in IO's next summary.
                continue;
            }
            s.agy_auth_grace = None;
            let summary = Summary {
                status_changes: vec![auth],
                replay_baseline: replay,
                ..Summary::default()
            };
            if let Err(error) = self.apply_statuses(index, &summary) {
                self.warn(error);
            }
        }
        if let Some(delivered) = self.activity_delivered {
            self.trim_foreground(delivered);
        }
    }

    pub(super) fn apply_terminal_notification(
        &mut self,
        index: usize,
        summary: &Summary,
    ) -> Result<(), Error> {
        let s = &mut self.sessions[index];
        // An embedded Agent is display-only. Its reports must neither
        // mute the next shell command permanently nor produce notifications.
        let shell = s.row.agent_kind == "shell";
        if shell && s.foreground_agent().is_some() {
            return Ok(());
        }
        if !shell && summary.seen_program_status && !s.row.seen_program_status {
            s.row.seen_program_status = true;
            self.store.mark_program_status_seen(&s.row.id)?;
        }
        if (shell || !s.row.seen_program_status)
            && !summary.replay_baseline
            && !s.row.closing
            && !s.ended()
        {
            for notification in &summary.notifications {
                if notification.has_user_input
                    && foreground_at(&self.foreground, notification.at) != Some(s.uuid)
                {
                    (self.events)(
                        s.notification(&session_notification(&s.row.agent_kind, "有新通知"), None),
                    );
                }
            }
        }
        Ok(())
    }

    pub(super) fn apply_statuses(&mut self, index: usize, summary: &Summary) -> Result<(), Error> {
        let s = &mut self.sessions[index];
        if s.row.closing || s.ended() || s.row.agent_kind == "shell" {
            return Ok(());
        }
        let mut lifecycle = s.lifecycle();
        if summary.replay_baseline && summary.replay_saw_idle {
            s.agy_auth_grace = None;
            s.pending_auth = None;
        }
        let mut reason = s.row.last_error.as_deref();
        let mut unread = s.row.unread;
        let mut version = s.read_version;
        let mut notifications = Vec::new();
        let mut changed = false;
        let mut running_since = Vec::new();
        let mut reactions = Vec::new();
        let mut read_title = false;
        let mut scan_subcalls = false;
        let mut transcript_boundary = false;
        let mut refresh_git = false;
        for change in &summary.status_changes {
            let status = &change.status;
            s.pending_auth = None;
            let Some(next) = Lifecycle::from_program(status) else {
                continue;
            };
            if status.state == 0 {
                s.agy_auth_grace = None;
            }
            if next == Lifecycle::WaitingInput(WaitingKind::Auth)
                && s.agy_auth_grace.is_some_and(|until| change.at < until)
            {
                s.pending_auth = Some((change.clone(), summary.replay_baseline));
                continue;
            }
            let previous_reason = reason;
            reason = (next == Lifecycle::Error).then(|| {
                if status.message.is_empty() {
                    "Agent 报告错误"
                } else {
                    &status.message
                }
            });
            if !summary.replay_baseline
                && ((next == Lifecycle::Error && (lifecycle != next || previous_reason != reason))
                    || (change.has_user_input
                        && lifecycle != next
                        && matches!(next, Lifecycle::Ready | Lifecycle::WaitingInput(_))))
            {
                version += 1;
                unread = true;
            }
            // done and idle are distinct reports but both display as Ready.
            read_title |= lifecycle != next || next == Lifecycle::Ready;
            if lifecycle != next {
                changed = true;
                if matches!(next, Lifecycle::Ready | Lifecycle::WaitingInput(_)) {
                    transcript_boundary = true;
                }
                scan_subcalls |= matches!(
                    next,
                    Lifecycle::Ready | Lifecycle::WaitingInput(_) | Lifecycle::Error
                );
                refresh_git |=
                    !summary.replay_baseline && super::git_changes::round_ended(lifecycle, next);
                if next == Lifecycle::Running && !summary.replay_baseline && summary.exit.is_none()
                {
                    running_since.push(change.at);
                }
                if self.companion.is_some()
                    && !s.displaced
                    && !summary.replay_baseline
                    && change.has_user_input
                {
                    reactions.push((lifecycle, next, change.at));
                }
                if !summary.replay_baseline
                    && change.has_user_input
                    && foreground_at(&self.foreground, change.at) != Some(s.uuid)
                {
                    match next {
                        Lifecycle::WaitingInput(kind) => {
                            notifications.push(match kind {
                                WaitingKind::Permission => "等你确认权限",
                                WaitingKind::Question => "等你回答提问",
                                WaitingKind::Auth => "等你登录",
                            });
                        }
                        Lifecycle::Ready if lifecycle == Lifecycle::Running => {
                            notifications.push("已完成")
                        }
                        _ => (),
                    }
                }
            }
            lifecycle = next;
        }
        if changed || reason != s.row.last_error.as_deref() || version != s.read_version {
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
            s.read_version = version;
            s.row.last_error = reason.map(str::to_owned);
            s.row.last_active_at = time;
            self.push.pending = true;
        }
        if !reactions.is_empty()
            && let (Some(observer), Some(core)) = (&mut self.companion, s.core_id)
        {
            let wall = model::now()?;
            let completions = observer.record(core, &reactions, wall);
            if !completions.is_empty() {
                match self.store.companion_totals(wall, &completions) {
                    Ok(totals) => observer.totals = totals,
                    Err(error) => (self.events)(Event::Warning(error.into())),
                }
            }
        }
        for since in running_since {
            s.schedule_vendor_lookup(since);
        }
        if scan_subcalls {
            self.subcalls.request_scan();
        }
        if refresh_git {
            self.git_changes
                .request(self.sessions[index].row.project_id, None, Instant::now());
        }
        if changed {
            self.transcript_activity_changed(index, transcript_boundary, Instant::now());
        }
        if read_title {
            self.schedule_title(index, Instant::now());
        }
        let s = &self.sessions[index];
        for body in notifications {
            (self.events)(s.notification(&session_notification(&s.row.agent_kind, body), None));
        }
        Ok(())
    }
}

fn foreground_at(history: &[(Instant, Option<Uuid>)], at: Instant) -> Option<Uuid> {
    let end = history.partition_point(|&(since, _)| since <= at);
    end.checked_sub(1).and_then(|index| history[index].1)
}

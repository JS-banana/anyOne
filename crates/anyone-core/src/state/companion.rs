//! Read-only reactions to work the state thread already observes. No polling,
//! terminal text, credentials, or access to transcript content.
use super::*;
use std::{collections::HashMap, time::Duration};

const LONG_TURN: Duration = Duration::from_secs(120);
const BREAK_AFTER: Duration = Duration::from_secs(3 * 3600);
const NOTICE_GAP: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CompanionSettings {
    /// A remaining percentage. Zero disables quota alerts.
    pub threshold: u8,
    pub breaks: bool,
    pub recap: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompanionEvent {
    Waiting(Uuid),
    Finished(Uuid, u64),
    Stalled(Uuid, u64),
    /// Index into the quotas of this snapshot only.
    LowQuota(usize),
    Break,
    Recap(u32),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CompanionSnapshot {
    pub today: u32,
    pub yesterday: u32,
    pub event: Option<CompanionEvent>,
}

#[derive(Default)]
struct Turn {
    started: Option<Instant>,
    finished: Option<u64>,
    waiting: bool,
}

#[derive(Default)]
pub(super) struct Companion {
    settings: CompanionSettings,
    pub(super) totals: store::companion::Totals,
    // A fresh attachment receives a fresh core ID. A replay cannot complete
    // an old turn or inherit a pending hint from the previous attachment.
    turns: HashMap<u64, Turn>,
    shells: HashMap<u64, bool>,
    pub(super) stalled: Option<(Uuid, u64)>,
    low: HashMap<(u32, &'static str), i64>,
    active_since: Option<Instant>,
    last_notice: Option<Instant>,
}

impl Companion {
    /// Preserve turns shorter than a single publication interval. Called
    /// only after a successful state update, for live reports after user input.
    pub fn record(
        &mut self,
        core: u64,
        changes: &[(Lifecycle, Lifecycle, Instant)],
        wall: i64,
    ) -> Vec<i64> {
        let turn = self.turns.entry(core).or_default();
        let now = Instant::now();
        let mut completions = Vec::new();
        for &(old, next, at) in changes {
            // Delayed IO can arrive after App activation. Preserve the day
            // count without replaying a background notification in the UI.
            let current = self.active_since.is_some_and(|start| at >= start);
            turn.waiting = current && matches!(next, Lifecycle::WaitingInput(_));
            turn.finished = None;
            if (old, next) == (Lifecycle::Running, Lifecycle::Ready) {
                let age = now.saturating_duration_since(at).as_millis();
                completions.push(wall.saturating_sub(age.try_into().unwrap_or(i64::MAX)));
                turn.finished = turn
                    .started
                    .map(|start| at.saturating_duration_since(start))
                    .filter(|&elapsed| current && elapsed > LONG_TURN)
                    .map(|elapsed| elapsed.as_secs());
            }
            turn.started = (next == Lifecycle::Running).then_some(at);
        }
        completions
    }

    fn observe(
        &mut self,
        snapshot: &WorkspaceSnapshot,
        visible: bool,
        now: Instant,
        wall: i64,
    ) -> Option<CompanionEvent> {
        let active = snapshot.app_active && visible;
        // Never bring back an event consumed in the background or on enable.
        let continuous = active && self.active_since.is_some();
        if active {
            self.active_since.get_or_insert(now);
        } else {
            self.active_since = None;
        }
        let mut permission = None;
        let mut waiting = None;
        let mut finished = None;
        let mut pending = false;
        let mut shells = HashMap::new();
        let mut turns = HashMap::new();
        for session in &snapshot.sessions {
            let Some(id) = session.core_id.filter(|_| !session.displaced) else {
                continue;
            };
            let phase = session.shell_status.unwrap_or(session.lifecycle);
            let blocked = matches!(phase, Lifecycle::WaitingInput(_));
            pending |= blocked;
            let fresh = if session.agent_kind == "shell" {
                // The foreground agent in a shell is display-only.
                shells.insert(id, blocked);
                blocked && self.shells.get(&id) == Some(&false)
            } else if let Some(turn) = self.turns.remove(&id) {
                if session.lifecycle == Lifecycle::Ready
                    && session.unread
                    && snapshot.focused != Some(session.uuid)
                    && let Some(seconds) = turn.finished
                {
                    finished.get_or_insert(CompanionEvent::Finished(session.uuid, seconds));
                }
                let fresh = blocked && turn.waiting;
                if session.lifecycle == Lifecycle::Running {
                    turns.insert(id, turn);
                }
                fresh
            } else {
                false
            };
            if fresh {
                let slot = if phase == Lifecycle::WaitingInput(WaitingKind::Permission) {
                    &mut permission
                } else {
                    &mut waiting
                };
                slot.get_or_insert(CompanionEvent::Waiting(session.uuid));
            }
        }
        let waiting = permission.or(waiting);
        self.shells = shells;
        self.turns = turns;
        // The existing subcall observer consumes a warning only once per
        // invocation, including when alerts were disabled or in the background.
        let stalled = self.stalled.take().and_then(|(id, call)| {
            (snapshot.sessions.iter().any(|s| {
                s.uuid == id
                    && s.core_id.is_some()
                    && !s.displaced
                    && !matches!(
                        s.lifecycle,
                        Lifecycle::Dormant | Lifecycle::Closing | Lifecycle::Exited
                    )
            }) && snapshot.subcalls.iter().any(|s| {
                s.id == call
                    && s.session == id
                    && s.ended_at_ms == 0
                    && s.warning == SubcallWarning::WaitingStdin
                    && s.pending_warning != 0
            }))
            .then_some(CompanionEvent::Stalled(id, call))
        });
        let quota = self.observe_quotas(&snapshot.quotas, wall);
        if !active {
            return None;
        }
        if continuous && waiting.is_some() {
            self.last_notice = Some(now);
            return waiting;
        }
        if pending
            || self
                .last_notice
                .is_some_and(|last| now.saturating_duration_since(last) < NOTICE_GAP)
        {
            return None;
        }
        let mut event = if continuous {
            stalled.or(finished).or(quota)
        } else {
            None
        };
        if event.is_none()
            && self.settings.recap
            && self.totals.yesterday != 0
            && !self.totals.reviewed
        {
            // A non-key window or an IME can defer delivery. Keep this
            // offer stable until the UI confirms it actually became visible.
            return Some(CompanionEvent::Recap(self.totals.day));
        }
        if event.is_none()
            && self.settings.breaks
            && self
                .active_since
                .is_some_and(|start| now.saturating_duration_since(start) >= BREAK_AFTER)
        {
            self.active_since = Some(now);
            event = Some(CompanionEvent::Break);
        }
        if event.is_some() {
            self.last_notice = Some(now);
        }
        event
    }

    fn observe_quotas(&mut self, quotas: &[QuotaSnapshot], wall: i64) -> Option<CompanionEvent> {
        let mut low = HashMap::new();
        let mut tightest: Option<usize> = None;
        for (i, q) in quotas.iter().enumerate() {
            if self.settings.threshold == 0
                || q.account_id == 0
                || !(0.0..=100.0).contains(&q.used_percent)
                || 100.0 - q.used_percent > f64::from(self.settings.threshold)
            {
                continue;
            }
            let hours = match q.window {
                "5h" | "3p-5h" => 5,
                "7d" | "3p-7d" => 7 * 24,
                _ => continue,
            };
            let expires = q
                .resets_at_ms
                .unwrap_or_else(|| q.observed_at_ms.saturating_add(hours * 3_600_000));
            if expires <= wall {
                continue;
            }
            let key = (q.account_id, q.window);
            low.insert(key, expires);
            if self
                .low
                .get(&key)
                .is_none_or(|previous| *previous <= q.observed_at_ms)
                && tightest.is_none_or(|j| q.used_percent > quotas[j].used_percent)
            {
                tightest = Some(i);
            }
        }
        self.low = low;
        tightest.map(CompanionEvent::LowQuota)
    }
}

impl State {
    pub(super) fn set_companion(
        &mut self,
        settings: Option<CompanionSettings>,
    ) -> Result<(), Error> {
        let Some(value) = settings else {
            self.companion = None;
            return Ok(());
        };
        if value.threshold > 100 {
            return Err(Error::Invalid);
        }
        let totals = self.store.companion_totals(model::now()?, &[])?;
        let observer = self.companion.get_or_insert_with(Companion::default);
        if observer.settings.threshold != value.threshold {
            // Recoloring cached quotas is not a new observation.
            observer.active_since = None;
        }
        observer.settings = value;
        observer.totals = totals;
        Ok(())
    }

    pub(super) fn recap_shown(&mut self, day: u32) -> Result<(), Error> {
        if let Some(observer) = &mut self.companion
            && observer.totals.day == day
            && !observer.totals.reviewed
            && observer.settings.recap
            && observer.totals.yesterday > 0
        {
            self.store.mark_companion_recap(day)?;
            observer.totals.reviewed = true;
            observer.last_notice = Some(Instant::now());
        }
        Ok(())
    }

    pub(super) fn companion_snapshot(&mut self, snapshot: &WorkspaceSnapshot) -> CompanionSnapshot {
        let Some(observer) = &mut self.companion else {
            return CompanionSnapshot::default();
        };
        let Ok(wall) = model::now() else {
            return CompanionSnapshot::default();
        };
        let event = observer.observe(snapshot, self.system.window_visible, Instant::now(), wall);
        let totals = observer.totals;
        CompanionSnapshot {
            today: totals.today,
            yesterday: totals.yesterday,
            event,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quota(
        account_id: u32,
        window: &'static str,
        used_percent: f64,
        reset: Option<i64>,
    ) -> QuotaSnapshot {
        QuotaSnapshot {
            agent_kind: "agy".into(),
            account_id,
            window,
            used_percent,
            resets_at_ms: reset,
            observed_at_ms: 1000,
        }
    }

    #[test]
    fn expired_and_unmapped_limits_do_not_hide_the_single_new_low_edge() {
        let mut observer = Companion {
            settings: CompanionSettings {
                threshold: 10,
                ..Default::default()
            },
            ..Default::default()
        };
        let week = 7 * 24 * 3_600_000;
        let now = 1000 + week;
        let mut limits = [
            quota(0, "5h", 100., None),
            quota(1, "7d", 100., Some(now)),
            quota(1, "3p-7d", 100., None),
            quota(2, "5h", 95., Some(now + 500)),
        ];
        limits[0].observed_at_ms = now;
        limits[3].observed_at_ms = now;
        assert_eq!(
            observer.observe_quotas(&limits, now),
            Some(CompanionEvent::LowQuota(3))
        );
        limits[3].used_percent = 100.;
        limits[3].observed_at_ms += 1;
        assert_eq!(observer.observe_quotas(&limits, now + 1), None);
        assert_eq!(observer.observe_quotas(&limits, now + 500), None);
        limits[2].observed_at_ms = now + 501;
        assert_eq!(
            observer.observe_quotas(&limits, now + 501),
            Some(CompanionEvent::LowQuota(2))
        );
    }

    #[test]
    fn quota_edges_are_one_per_pool_account_and_window_without_catch_up() {
        let mut observer = Companion {
            settings: CompanionSettings {
                threshold: 30,
                ..Default::default()
            },
            ..Default::default()
        };
        let t = Instant::now();
        let mut source = WorkspaceSnapshot {
            app_active: true,
            quotas: vec![
                quota(1, "5h", 88., Some(9000)),
                quota(1, "3p-5h", 64., None),
                quota(2, "5h", 0., None),
                quota(2, "7d", 96., Some(999)),
            ],
            ..Default::default()
        };
        let mut next = |s: &WorkspaceSnapshot, at, visible| {
            observer.observe(s, visible, t + Duration::from_secs(at), 1000 + at as i64)
        };
        assert_eq!(next(&source, 0, true), None);
        assert_eq!(next(&source, 7, true), None);
        source.quotas[1].used_percent = 70.;
        assert_eq!(next(&source, 9, true), Some(CompanionEvent::LowQuota(1)));
        source.quotas[1].used_percent = 95.;
        assert_eq!(next(&source, 16, true), None);
        source.quotas[2].used_percent = 90.;
        assert_eq!(next(&source, 23, true), Some(CompanionEvent::LowQuota(2)));
        source.quotas[3] = quota(2, "7d", 93., Some(4800));
        assert_eq!(next(&source, 30, false), None);
        assert_eq!(next(&source, 36, true), None);
        assert_eq!(next(&source, 42, true), None);
        source.quotas[2].used_percent = 60.;
        assert_eq!(next(&source, 49, true), None);
        source.quotas[2].used_percent = 85.;
        assert_eq!(next(&source, 56, true), Some(CompanionEvent::LowQuota(2)));
        source.quotas[2].observed_at_ms = 1000 + 5 * 3_600_000;
        assert_eq!(
            observer.observe_quotas(&source.quotas, 1000 + 5 * 3_600_000),
            Some(CompanionEvent::LowQuota(2))
        );
        assert!(
            observer
                .observe_quotas(&source.quotas, 1000 + 10 * 3_600_000)
                .is_none()
        );
    }

    #[test]
    fn optional_reminders_only_run_on_foreground_work_and_never_start_a_timer() {
        let mut c = Companion::default();
        c.totals.yesterday = 12;
        let source = WorkspaceSnapshot {
            app_active: true,
            ..Default::default()
        };
        let t = Instant::now();
        assert!(c.observe(&source, true, t, 0).is_none());
        assert!(c.observe(&source, true, t + BREAK_AFTER, 0).is_none());
        c.settings.breaks = true;
        c.settings.recap = true;
        let start = t + BREAK_AFTER;
        assert!(c.observe(&source, false, start, 0).is_none());
        assert_eq!(
            c.observe(&source, true, start, 0),
            Some(CompanionEvent::Recap(c.totals.day))
        );
        c.totals.reviewed = true;
        assert!(
            c.observe(&source, true, start + Duration::from_secs(90), 0)
                .is_none()
        );
        assert_eq!(
            c.observe(&source, true, start + BREAK_AFTER, 0),
            Some(CompanionEvent::Break)
        );
        assert!(
            c.observe(
                &source,
                true,
                start + BREAK_AFTER + Duration::from_secs(60),
                0
            )
            .is_none()
        );
    }
}

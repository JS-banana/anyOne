//! Temporary, display-only identity of an interactive Agent inside a shell.
//! No vendor binding, launch profile, history, unread or sleep state changes.
use super::{Lifecycle, ProgramStatus, State, Summary, WaitingKind, model::Session};
use crate::{
    agents::AgentKind,
    observe::{
        foreground::{self, Actor},
        processes::{Fingerprint, Image},
    },
};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const CHECK: Duration = Duration::from_millis(500);
const LAUNCH: [u64; 3] = [180, 750, 2200];

#[derive(Default)]
pub(super) struct Shell {
    binding: Option<u64>,
    active: Option<Foreground>,
    retired: Option<(Fingerprint, Instant)>,
    // A CLI may set OSC 2 before it sends its first status report.
    provisional_title: Option<(Image, Option<String>)>,
    launch: Option<(Instant, usize)>,
}

pub(super) struct Foreground {
    pub actor: Actor,
    pub status: Lifecycle,
    next: Instant,
    auth: Option<Instant>,
}

fn reported_agent(report: &ProgramStatus) -> Option<AgentKind> {
    match report.app.as_str() {
        "codex" => Some(AgentKind::Codex),
        "claude-code" => Some(AgentKind::Claude),
        "antigravity" => Some(AgentKind::Agy),
        "pi" => Some(AgentKind::Pi),
        _ => None,
    }
}

fn report_time(at: Instant) -> Option<i64> {
    let wall = SystemTime::now().duration_since(UNIX_EPOCH).ok()?;
    wall.checked_sub(at.elapsed())?.as_micros().try_into().ok()
}

impl Foreground {
    fn from_report(
        actor: Actor,
        report: &ProgramStatus,
        at: Instant,
        received: i64,
    ) -> Option<Self> {
        let age = received.checked_sub(actor.image.process.started_at)?;
        if age < 0 || reported_agent(report)? != actor.agent {
            return None;
        }
        let mut status = Lifecycle::from_program(report)?;
        let auth = if actor.agent == AgentKind::Agy
            && status == Lifecycle::WaitingInput(WaitingKind::Auth)
            && age < 1_000_000
        {
            status = Lifecycle::Starting;
            Some(at + Duration::from_micros((1_000_000 - age) as u64))
        } else {
            None
        };
        Some(Self {
            actor,
            status,
            auth,
            next: Instant::now() + CHECK,
        })
    }

    fn deadline(&self) -> Instant {
        self.auth.map_or(self.next, |auth| self.next.min(auth))
    }
}

impl Session {
    fn shell_root(&self) -> Option<Fingerprint> {
        if self.row.agent_kind != "shell"
            || self.core_id.is_none()
            || self.replaying
            || self.displaced
            || self.row.closing
            || self.ended()
        {
            return None;
        }
        Some(Fingerprint {
            pid: self.row.pid?.try_into().ok()?,
            started_at: self.row.pid_started_at?,
        })
    }
    pub(super) fn foreground_agent(&self) -> Option<&Foreground> {
        self.shell_root()?;
        (self.shell.binding == self.core_id)
            .then_some(self.shell.active.as_ref())
            .flatten()
    }
}

impl Shell {
    fn deadline(&self) -> Option<Instant> {
        self.active
            .as_ref()
            .map(Foreground::deadline)
            .into_iter()
            .chain(
                self.launch
                    .map(|(at, step)| at + Duration::from_millis(LAUNCH[step])),
            )
            .min()
    }

    fn scan_due(&mut self, now: Instant) -> bool {
        let Some((at, mut i)) = self.launch else {
            return false;
        };
        if at + Duration::from_millis(LAUNCH[i]) > now {
            return false;
        }
        while i < LAUNCH.len() && at + Duration::from_millis(LAUNCH[i]) <= now {
            i += 1;
        }
        self.launch = (i < LAUNCH.len()).then_some((at, i));
        true
    }

    fn recheck(&mut self, root: Fingerprint, now: Instant) -> bool {
        let Some(active) = &mut self.active else {
            return false;
        };
        if !active.actor.current(root) {
            // A fork can change group membership before exec makes the
            // child discoverable. Drop the unverified label immediately,
            // but give the same live image the usual bounded launch scans.
            if active.actor.image.is_current() {
                self.launch = Some((now, 0));
            }
            self.retired = Some((active.actor.image.process, now));
            self.active = None;
            return true;
        }
        active.next = now + CHECK;
        if active.auth.is_some_and(|at| at <= now) {
            active.status = Lifecycle::WaitingInput(WaitingKind::Auth);
            active.auth = None;
            return true;
        }
        false
    }
}

impl State {
    // A one-shot doesn't report status. Open a short observation window
    // even when the previous TUI disappeared without a clear report.
    pub(super) fn shell_submitted(&mut self, core: u64) {
        let Some(s) = self.sessions.iter_mut().find(|s| s.core_id == Some(core)) else {
            return;
        };
        let Some(root) = s.shell_root() else {
            return;
        };
        if s.shell.binding != Some(core) {
            s.shell = Shell {
                binding: Some(core),
                ..Shell::default()
            };
        }
        let now = Instant::now();
        if s.shell.recheck(root, now) {
            self.push.pending = true;
            self.subcalls.request_scan();
        }
        if s.shell.active.is_none() {
            s.shell.launch = Some((now, 0));
        }
    }

    pub(super) fn observe_shell(&mut self, index: usize, summary: &Summary) {
        let s = &mut self.sessions[index];
        if s.row.agent_kind != "shell" {
            return;
        }
        if summary.io_error
            || summary.exit.is_some()
            || summary.replay_baseline
            || s.shell.binding != s.core_id
        {
            self.push.pending |= s.shell.active.is_some();
            s.shell = Shell::default();
        }
        if summary.io_error || summary.exit.is_some() || summary.replay_baseline {
            return;
        }
        let Some(root) = s.shell_root() else {
            return;
        };
        s.shell.binding = s.core_id;
        let now = Instant::now();
        if summary.live_reports.is_empty()
            && summary.status_changes.is_empty()
            && summary.notifications.is_empty()
            && !summary.title_updated
        {
            return;
        }
        let reporting = summary
            .live_reports
            .iter()
            .any(|(report, _)| reported_agent(report).is_some());
        let new_title = summary.title_updated && s.shell.active.is_none() && s.row.title.is_none();
        let candidate = if reporting || new_title {
            foreground::identify(root)
        } else {
            None
        };
        let image = candidate.as_ref().map(|actor| actor.image);
        let observed = candidate.and_then(|actor| {
            let (status, at) = summary
                .live_reports
                .iter()
                .find(|(status, _)| reported_agent(status) == Some(actor.agent))?;
            // exec preserves PID and birth time. A report already in the
            // mailbox cannot be attributed to the replacement image.
            if s.shell.active.as_ref().is_some_and(|old| {
                old.actor.image.process == actor.image.process && old.actor.image != actor.image
            }) || s
                .shell
                .retired
                .is_some_and(|(old, end)| old == actor.image.process && *at <= end)
            {
                return None;
            }
            Foreground::from_report(actor, status, *at, report_time(*at)?)
        });
        let changed = if let Some(observed) = observed {
            if let Some((image, prior)) = s.shell.provisional_title.take()
                && image == observed.actor.image
            {
                s.terminal_title = prior;
            }
            let changed = s
                .shell
                .active
                .as_ref()
                .is_none_or(|old| old.actor != observed.actor || old.status != observed.status);
            s.shell.retired = None;
            s.shell.active = Some(observed);
            s.shell.launch = None;
            changed
        } else {
            // A title alone cannot activate an Agent. Keep the previous
            // prompt once per image in case its first report arrives later.
            if new_title && s.shell.provisional_title.as_ref().map(|p| p.0) != image {
                s.shell.provisional_title = image.map(|image| (image, s.terminal_title.clone()));
            }
            // A mismatched app or senderless clear is not permission to
            // overwrite the current foreground job.
            s.shell.recheck(root, now)
        };
        if changed {
            self.push.pending = true;
            self.subcalls.request_scan();
        }
    }

    pub(super) fn shell_deadline(&self) -> Option<Instant> {
        self.sessions
            .iter()
            .filter_map(|s| s.shell.deadline())
            .min()
    }

    pub(super) fn tick_shells(&mut self, now: Instant) {
        let mut scan = false;
        for s in &mut self.sessions {
            if !s.shell.deadline().is_some_and(|due| due <= now) {
                continue;
            }
            let Some(root) = s.shell_root().filter(|_| s.shell.binding == s.core_id) else {
                self.push.pending |= s.shell.active.is_some();
                s.shell = Shell::default();
                continue;
            };
            scan |= s.shell.scan_due(now);
            if s.shell.active.as_ref().is_some_and(|a| a.deadline() <= now)
                && s.shell.recheck(root, now)
            {
                self.push.pending = true;
                scan = true;
            }
        }
        if scan {
            self.subcalls.request_scan();
        }
    }
}

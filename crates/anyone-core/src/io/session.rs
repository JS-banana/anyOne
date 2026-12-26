//! Terminal state, effects, and the deadlines for publishing changes.
use super::{
    IO_BUDGET, RESTORE_REQUEST,
    runtime::{
        Callback, Command, Error, Event, Input, Screen, Shared, StatusChange, Summary,
        TerminalNotification, WRITE_LIMIT,
    },
};
use crate::vt::{
    Effects, HOLD_LIMIT, NOTIFICATION_BATCH_LIMIT, ProgramStatus, RestoreError, pointer::MouseMode,
};
use anyoned::protocol::{Exit, Request, Size, Uuid};
use std::{
    cell::Cell,
    sync::TryLockError,
    time::{Duration, Instant},
};

pub(super) const DIRTY_INTERVAL: Duration = Duration::from_millis(4);
const SUMMARY_INTERVAL: Duration = Duration::from_millis(250);
const RESTORE_INTERVAL: Duration = Duration::from_millis(250);
const COMPRESSION_IDLE: Duration = Duration::from_secs(2);
const COMPRESSION_STEP_INTERVAL: Duration = Duration::from_millis(2);

thread_local! {
    // All sessions on this IO worker share the same step budget.
    static NEXT_COMPRESSION_STEP: Cell<Option<Instant>> = const { Cell::new(None) };
}

enum RestoreCheck {
    Pending,
    Retry,
}

pub(super) struct Replay {
    pub(super) bytes: Vec<u8>,
    pub(super) offset: usize,
}

pub(super) struct Catchup {
    pub end: u64,
    pub truncated: bool,
    pub size: Size,
    pub inputs: Vec<DeferredInput>,
}

pub(super) enum DeferredInput {
    Write(Vec<u8>, bool),
    Encode(Input),
}

impl DeferredInput {
    pub fn reject(self) {
        if let Self::Encode(Input::Paste(_, _, reply)) = self {
            let _ = reply.send(Err(Error::NotRunning));
        }
    }
}

pub(super) enum Redraw {
    WhenVisible(Size),
    Waiting(u32),
    RestoreAt(Instant),
}

impl Redraw {
    fn active(&self) -> bool {
        !matches!(self, Self::WhenVisible(_))
    }
}

pub(super) struct Session {
    pub(super) remote: Option<Uuid>,
    pub(super) replay: Option<Replay>,
    pub(super) catchup: Option<Catchup>,
    pub(super) attach_ticket: Option<u64>,
    pub(super) recovering: bool,
    pub(super) stream_offset: u64,
    pub(super) user_input_offset: Option<u64>,
    pub(super) first_user_write_ack: Option<Instant>,
    pub(super) input_fence: Option<(u32, Instant)>,
    pub(super) input_fence_fallback: bool,
    pub(super) target: Size,
    pub(super) redraw: Option<Redraw>,
    pub(super) screen: Screen,
    pub(super) write_closed: bool,
    pub(super) visible: bool,
    pub(super) option_as_alt: super::AnyoneOptionAsAlt,
    mouse_mode: MouseMode,
    published_mouse_mode: MouseMode,
    pub(super) dirty_due: Option<Instant>,
    pub(super) last_dirty: Option<Instant>,
    engine_hold: Option<Instant>,
    hold_due: Option<Instant>,
    pub(super) summary: Summary,
    last_status_change: Option<ProgramStatus>,
    pub(super) last_summary: Option<Instant>,
    last_submit_hint: Option<Instant>,
    summary_pending: bool,
    final_sent: bool,
    restore_pending: Option<RestoreCheck>,
    last_restore_check: Option<Instant>,
    last_restore: Vec<u8>,
    restore_oversized: u64,
    compression_due: Option<Instant>,
    compression_was_visible: bool,
}

impl Session {
    pub(super) fn new(remote: Option<Uuid>, screen: Screen, target: Size) -> Self {
        Self {
            remote,
            replay: None,
            catchup: None,
            attach_ticket: None,
            recovering: false,
            stream_offset: 0,
            user_input_offset: None,
            first_user_write_ack: None,
            input_fence: None,
            input_fence_fallback: false,
            target,
            redraw: None,
            screen,
            write_closed: remote.is_none(),
            visible: false,
            option_as_alt: super::AnyoneOptionAsAlt::default(),
            mouse_mode: MouseMode::default(),
            published_mouse_mode: MouseMode::default(),
            dirty_due: None,
            last_dirty: None,
            engine_hold: None,
            hold_due: None,
            summary: Summary::default(),
            last_status_change: None,
            last_summary: None,
            last_submit_hint: None,
            summary_pending: false,
            final_sent: false,
            restore_pending: None,
            last_restore_check: None,
            last_restore: Vec::new(),
            restore_oversized: 0,
            compression_due: None,
            compression_was_visible: false,
        }
    }

    pub(super) fn dirty(&mut self, due: Instant, immediate: bool) {
        if !self.visible {
            return;
        }
        // Showing a session calls dirty synchronously, even if it becomes
        // hidden again in the same command batch or cannot draw yet.
        if !self.compression_was_visible {
            self.compression_was_visible = true;
            self.compression_due = None;
        }
        if !self.replaying()
            && !self.redraw.as_ref().is_some_and(Redraw::active)
            && self.hold_due.is_none()
            && (immediate || self.dirty_due.is_none_or(|pending| due < pending))
        {
            self.dirty_due = Some(due);
        }
    }

    pub(super) fn replaying(&self) -> bool {
        self.recovering || self.catchup.is_some()
    }

    pub(super) fn visual_change(&mut self, now: Instant) {
        // Wake on the leading edge after idle; coalesce the rest of a
        // burst against the last callback, not the arrival of each input/read.
        let due = self
            .last_dirty
            .map_or(now, |last| now.max(last + DIRTY_INTERVAL));
        self.dirty(due, false);
    }

    pub(super) fn feed(&mut self, bytes: &[u8]) -> Effects {
        self.write_terminal(bytes, false)
    }

    fn write_terminal(&mut self, bytes: &[u8], replay: bool) -> Effects {
        let mut terminal = self.screen.lock().unwrap();
        if replay {
            terminal.write_replay(bytes);
        } else {
            terminal.write(bytes);
        }
        if !bytes.is_empty() && !self.visible {
            // The write can finish on the alternate screen while leaving
            // newly populated scrollback on the primary screen.
            self.compression_due = Some(Instant::now() + COMPRESSION_IDLE);
        }
        self.mouse_mode = terminal.mouse_mode();
        terminal.drain()
    }

    pub(super) fn feed_replay(&mut self, bytes: &[u8]) {
        let effects = self.write_terminal(bytes, true);
        self.effects(effects, Instant::now(), false);
    }

    pub(super) fn publish_replay_end(&mut self, id: u64, truncated: bool, callback: &Callback) {
        {
            let mut terminal = self.screen.lock().unwrap();
            self.summary.title = terminal.title().unwrap_or_default();
            if self.write_closed {
                self.hold_due = None;
                self.engine_hold = None;
                terminal.release_render_hold();
            }
        }
        self.published_mouse_mode = self.effective_mouse_mode();
        callback(id, Event::MouseMode(self.published_mouse_mode));
        self.summary.replay_baseline = true;
        self.summary.replay_truncated = (!self.write_closed).then_some(truncated);
        self.publish_summary(id, callback);
        self.summary.replay_baseline = false;
        self.summary.replay_truncated = None;
    }

    pub(super) fn take_submit_hint(&mut self, now: Instant) -> bool {
        if self
            .last_submit_hint
            .is_some_and(|last| now.duration_since(last) < SUMMARY_INTERVAL)
        {
            return false;
        }
        self.last_submit_hint = Some(now);
        true
    }

    pub(super) fn user_input(&mut self) {
        self.summary.has_user_input = true;
    }

    pub(super) fn reject_input(&mut self) {
        self.summary.input_rejected = true;
        self.summary_pending = true;
    }

    pub(super) fn advance_user_input_boundary(&mut self) {
        if self.first_user_write_ack.is_some()
            && self
                .user_input_offset
                .is_some_and(|offset| self.stream_offset >= offset)
        {
            self.user_input();
        }
    }

    pub(super) fn allow_input_fallback(&mut self) {
        self.input_fence = None;
        self.input_fence_fallback = true;
        if let Some(at) = self.first_user_write_ack {
            for change in &mut self.summary.status_changes {
                change.has_user_input |= change.at >= at;
            }
            for notification in &mut self.summary.notifications {
                notification.has_user_input |= notification.at >= at;
            }
        }
        self.confirm_user_input_boundary();
    }

    pub(super) fn input_fence_deadline(&mut self, now: Instant) -> Option<Instant> {
        let (_, due) = self.input_fence?;
        if now >= due {
            self.allow_input_fallback();
            None
        } else {
            Some(due)
        }
    }

    pub(super) fn confirm_user_input_boundary(&mut self) {
        if self.first_user_write_ack.is_some() && self.input_fence_fallback {
            self.user_input_offset.get_or_insert(self.stream_offset);
        }
        self.advance_user_input_boundary();
    }

    pub(super) fn finish_replay_render(&mut self) {
        // Keep the VT paused continuously if replay hands off to a redraw.
        // A renderer already scheduled by the host must not see a gap.
        if !self.redraw.as_ref().is_some_and(Redraw::active) {
            self.screen.lock().unwrap().render_paused = false;
        }
        self.dirty(Instant::now(), true);
    }

    fn effective_mouse_mode(&self) -> MouseMode {
        if self.write_closed {
            MouseMode::default()
        } else {
            self.mouse_mode
        }
    }

    pub(super) fn effects(&mut self, effects: Effects, now: Instant, output: bool) {
        if effects.held_since != self.engine_hold {
            if let Some(start) = effects.held_since {
                // Match the frame's deadline, even if feeding the rest of
                // this chunk took a while after the RENDER_HOLD callback.
                self.hold_due = Some(start + HOLD_LIMIT);
                self.dirty_due = None;
            } else if effects.hold_ended && self.hold_due.take().is_some() {
                self.dirty(now, true);
            }
            self.engine_hold = effects.held_since;
        }
        if output {
            self.visual_change(now);
        }
        let s = &mut self.summary;
        let changed = effects.status.is_some()
            || effects.title.is_some()
            || effects.bells != 0
            || !effects.notifications.is_empty()
            || effects.clipboard.is_some()
            || effects.ignored_status != 0
            || effects.dropped_clipboard != 0
            || effects.callback_panicked;
        self.summary_pending |= changed;
        if let Some(status) = effects.status {
            s.seen_program_status = true;
            s.status = status;
        }
        for (status, at) in effects.status_changes {
            // Only keep the last non-clear status for each named app, even
            // when a same-state report follows a replay. Bound untrusted
            // identities and never copy the message into this projection.
            if output && status.state != 5 && !status.app.is_empty() && status.app.len() <= 64 {
                let reports = &mut s.live_reports;
                if let Some((previous, time)) =
                    reports.iter_mut().find(|(s, _)| s.app == status.app)
                {
                    previous.state = status.state;
                    previous.kind = status.kind;
                    *time = at;
                } else if reports.len() < 8 {
                    reports.push((
                        ProgramStatus {
                            state: status.state,
                            kind: status.kind,
                            app: status.app.clone(),
                            progress: -1,
                            message: String::new(),
                        },
                        at,
                    ));
                }
            }
            s.replay_saw_idle |= !output && status.state == 0;
            // An agy auth report can outlast startup's one-second grace.
            if (status.state, status.kind) != (3, 3)
                && self
                    .last_status_change
                    .as_ref()
                    .is_some_and(|last| last.same_state(&status))
            {
                continue;
            }
            self.last_status_change = Some(status.clone());
            if !output && status.state != 5 {
                // Only the final effective status is a baseline. clear leaves
                // this unchanged, even when it is the last report in history.
                s.status_changes.clear();
            }
            s.status_changes.push(StatusChange {
                status,
                at,
                has_user_input: s.has_user_input,
            });
        }
        // A tool can resend its last title just after clearing its status.
        // A duplicate must neither relabel the shell nor erase a pending change.
        if let Some(title) = effects.title
            && title != s.title
        {
            s.title = title;
            s.title_updated = true;
        }
        s.bells = s.bells.saturating_add(effects.bells);
        if output {
            let remaining = NOTIFICATION_BATCH_LIMIT - s.notifications.len();
            s.notifications
                .extend(
                    effects
                        .notifications
                        .into_iter()
                        .take(remaining)
                        .map(|(at, note)| TerminalNotification {
                            at,
                            note,
                            has_user_input: s.has_user_input,
                        }),
                );
        }
        if effects.clipboard.is_some() {
            s.clipboard = effects.clipboard;
        }
        s.ignored_status = s.ignored_status.saturating_add(effects.ignored_status);
        s.dropped_clipboard = s
            .dropped_clipboard
            .saturating_add(effects.dropped_clipboard);
        s.callback_panicked |= effects.callback_panicked;
    }

    pub(super) fn end_writes(&mut self, shared: &Shared, id: u64) {
        self.write_closed = true;
        if let Some(access) = shared.inbox.lock().unwrap().sessions.get_mut(&id) {
            access.writable = false;
            access.pending = 0;
        }
    }

    // Replace the command's reservation with the bytes actually queued.
    pub(super) fn encoded_write(
        &mut self,
        shared: &Shared,
        id: u64,
        reserved: usize,
        bytes: Result<Vec<u8>, Error>,
    ) -> Result<Vec<u8>, Error> {
        let bytes = bytes.and_then(|bytes| {
            // The pinned encoder never exceeds the kind's reservation. Do
            // not queue a partial input if that changes in a future upgrade.
            (bytes.len() <= reserved)
                .then_some(bytes)
                .ok_or(Error::System)
        });
        let len = bytes.as_ref().map_or(0, Vec::len);
        if let Some(access) = shared.inbox.lock().unwrap().sessions.get_mut(&id) {
            access.pending = access.pending.saturating_sub(reserved.saturating_sub(len));
        }
        bytes
    }

    pub(super) fn apply_effects(
        &mut self,
        shared: &Shared,
        id: u64,
        mut effects: Effects,
        output: bool,
    ) {
        if self.remote.is_none() {
            // Replay's WRITE_PTY replies are historical: never enqueue them.
            self.summary.dropped_replies = self
                .summary
                .dropped_replies
                .saturating_add(effects.replies.len() as u64);
            self.summary_pending |= !effects.replies.is_empty();
        } else if !effects.replies.is_empty() {
            let mut inbox = shared.inbox.lock().unwrap();
            for reply in effects.replies.drain(..) {
                if let Some(access) = inbox.sessions.get_mut(&id)
                    && access.writable
                    && reply.len() <= WRITE_LIMIT.saturating_sub(access.pending)
                {
                    access.pending = access.pending.saturating_add(reply.len());
                    inbox.commands.push_back(Command::Write(id, reply, false));
                } else {
                    self.summary.dropped_replies = self.summary.dropped_replies.saturating_add(1);
                    self.summary_pending = true;
                }
            }
        }
        let now = Instant::now();
        if let Some((_, at)) = effects.status_changes.last()
            && let Some(access) = shared.inbox.lock().unwrap().sessions.get_mut(&id)
        {
            access.last_program_report = Some(*at);
        }
        self.effects(effects, now, output);
    }

    fn resize_terminal(&mut self, size: Size) -> Result<Effects, Error> {
        let mut terminal = self.screen.lock().unwrap();
        if !terminal.resize(size.cols, size.rows, size.cell_w.into(), size.cell_h.into()) {
            return Err(Error::System);
        }
        if !self.visible {
            self.compression_due = Some(Instant::now() + COMPRESSION_IDLE);
        }
        Ok(terminal.drain())
    }

    pub(super) fn resize(&mut self, shared: &Shared, id: u64, size: Size) -> Result<(), Error> {
        let effects = self.resize_terminal(size)?;
        self.apply_effects(shared, id, effects, false);
        // Keep the existing deferred resize wake. Actual output can still
        // advance it without postponing an already scheduled wake.
        self.dirty(Instant::now() + DIRTY_INTERVAL, false);
        Ok(())
    }

    pub(super) fn replay_round(&mut self, shared: &Shared, id: u64) {
        if let Some(mut replay) = self.replay.take() {
            let end = replay
                .offset
                .saturating_add(IO_BUDGET)
                .min(replay.bytes.len());
            let effects = self.feed(&replay.bytes[replay.offset..end]);
            self.apply_effects(shared, id, effects, end != replay.offset);
            if end == replay.bytes.len() {
                self.exited(shared, id, Exit::Code(0));
            } else {
                replay.offset = end;
                self.replay = Some(replay);
            }
        }
    }

    pub(super) fn cancel_redraw(&mut self) {
        match self.redraw.take() {
            Some(Redraw::WhenVisible(size)) if size != self.target => {
                // Keep the retained screen at the host's grid without masking
                // its exit/loss. effects() drops replies: local-only resize
                // reports (mode 2048) were never intended for this PTY.
                if let Ok(effects) = self.resize_terminal(self.target) {
                    let now = Instant::now();
                    self.effects(effects, now, false);
                    self.dirty(now + DIRTY_INTERVAL, false);
                }
            }
            Some(redraw) if redraw.active() => {
                self.screen.lock().unwrap().render_paused = false;
                self.dirty(Instant::now(), true);
            }
            _ => (),
        }
    }

    pub(super) fn exited(&mut self, shared: &Shared, id: u64, exit: Exit) {
        self.end_writes(shared, id);
        self.cancel_redraw();
        if self.summary.exit.is_none() {
            self.summary.exit = Some(exit);
            self.summary_pending = true;
        }
    }

    pub(super) fn cancel_replay(&mut self) {
        if let Some(catchup) = self.catchup.take() {
            catchup.inputs.into_iter().for_each(DeferredInput::reject);
            self.screen.lock().unwrap().render_paused = false;
            self.dirty(Instant::now(), true);
        }
    }

    pub(super) fn disconnected_screen(&mut self, shared: &Shared, id: u64) {
        self.end_writes(shared, id);
        self.cancel_replay();
        self.cancel_redraw();
        self.recovering = false;
        self.restore_pending = None;
        {
            let mut terminal = self.screen.lock().unwrap();
            terminal.render_paused = false;
            terminal.release_render_hold();
        }
        self.hold_due = None;
        self.engine_hold = None;
        self.dirty(Instant::now(), true);
    }

    pub(super) fn reset_for_attach(&mut self, screen: Screen) {
        if let Some(catchup) = self.catchup.take() {
            catchup.inputs.into_iter().for_each(DeferredInput::reject);
        }
        let mut fresh = Self::new(None, screen, self.target);
        fresh.visible = self.visible;
        fresh.recovering = true;
        fresh.summary.has_user_input = self.summary.has_user_input;
        if self.summary.input_rejected {
            fresh.reject_input();
        }
        fresh.attach_ticket = self.attach_ticket;
        fresh.first_user_write_ack = self.first_user_write_ack;
        fresh.user_input_offset = self.user_input_offset;
        fresh.input_fence = self.input_fence;
        fresh.input_fence_fallback = self.input_fence_fallback;
        fresh.summary.seen_program_status = self.summary.seen_program_status;
        fresh.summary.dropped_replies = self.summary.dropped_replies;
        fresh.summary.ignored_status = self.summary.ignored_status;
        fresh.summary.dropped_clipboard = self.summary.dropped_clipboard;
        fresh.summary.callback_panicked = self.summary.callback_panicked;
        fresh.last_restore_check = self.last_restore_check;
        fresh.option_as_alt = self.option_as_alt;
        fresh.last_restore = std::mem::take(&mut self.last_restore);
        fresh.restore_oversized = self.restore_oversized;
        *self = fresh;
    }

    pub(super) fn disconnect(&mut self, shared: &Shared, id: u64) {
        self.disconnected_screen(shared, id);
        if self.summary.exit.is_none() {
            self.summary.io_error = true;
            self.exited(shared, id, Exit::Unknown);
        }
    }

    pub(super) fn pending_activity(&self) -> Option<Instant> {
        self.summary
            .status_changes
            .first()
            .map(|change| change.at)
            .into_iter()
            .chain(self.summary.notifications.first().map(|note| note.at))
            .min()
    }

    pub(super) fn publish_summary(&mut self, id: u64, callback: &Callback) {
        self.last_summary = Some(Instant::now());
        callback(id, Event::Summary(&self.summary));
        self.summary_pending = false;
        self.summary.bells = 0;
        self.summary.input_rejected = false;
        self.summary.status_changes.clear();
        self.summary.live_reports.clear();
        self.summary.title_updated = false;
        self.summary.replay_saw_idle = false;
        self.summary.clipboard = None;
        self.summary.notifications.clear();
        self.final_sent = self.summary.exit.is_some();
    }

    pub(super) fn mark_restore_pending(&mut self) {
        self.restore_pending = Some(RestoreCheck::Pending);
    }

    fn tick_restore(&mut self, now: Instant) -> (Option<Instant>, Option<Request>) {
        let (Some(uuid), Some(pending)) = (self.remote, self.restore_pending.as_ref()) else {
            return (None, None);
        };
        let due = self
            .last_restore_check
            .map_or(now, |last| last + RESTORE_INTERVAL)
            .max(self.hold_due.unwrap_or(now));
        if now < due {
            return (Some(due), None);
        }
        self.last_restore_check = Some(now);
        let mut terminal = self.screen.lock().unwrap();
        if !terminal.at_ground() {
            // Give a partial sequence a tail check, but don't poll a
            // silent PTY indefinitely: only another write can reach ground.
            if matches!(pending, RestoreCheck::Pending) {
                self.restore_pending = Some(RestoreCheck::Retry);
                return (Some(now + RESTORE_INTERVAL), None);
            }
            self.restore_pending = None;
            return (None, None);
        }
        self.restore_pending = None;
        let bytes = match terminal.restore_bytes(self.summary.status.as_ref()) {
            Ok(bytes) if bytes != self.last_restore => bytes,
            Err(RestoreError::TooLarge) => {
                self.restore_oversized = self.restore_oversized.saturating_add(1);
                return (None, None);
            }
            _ => return (None, None),
        };
        self.last_restore.clone_from(&bytes);
        (
            None,
            Some(Request::Restore {
                request_id: RESTORE_REQUEST,
                uuid,
                at: self.stream_offset,
                bytes,
            }),
        )
    }

    fn tick_compression(&mut self, now: Instant) -> Option<Instant> {
        if std::mem::replace(&mut self.compression_was_visible, self.visible) && !self.visible {
            self.compression_due = Some(now + COMPRESSION_IDLE);
        }
        if self.visible || self.replay.is_some() {
            return None;
        }
        let due = self.compression_due?;
        let due = NEXT_COMPRESSION_STEP
            .get()
            .map_or(due, |next| due.max(next));
        if now < due {
            return Some(due);
        }
        let pending = match self.screen.try_lock() {
            Ok(mut terminal) => terminal.compress_scrollback_step(),
            Err(TryLockError::WouldBlock) => {
                self.compression_due = Some(now + COMPRESSION_STEP_INTERVAL);
                return self.compression_due;
            }
            Err(TryLockError::Poisoned(_)) => {
                self.compression_due = None;
                return None;
            }
        };
        let next = Instant::now().max(now) + COMPRESSION_STEP_INTERVAL;
        NEXT_COMPRESSION_STEP.set(Some(next));
        self.compression_due = pending.then_some(next);
        self.compression_due
    }

    pub(super) fn tick(
        &mut self,
        id: u64,
        callback: &Callback,
        now: Instant,
    ) -> (Option<Instant>, Option<Request>) {
        if self.replaying() {
            return (None, None);
        }
        if self.hold_due.is_some_and(|due| now >= due) {
            self.hold_due = None;
            self.screen.lock().unwrap().render_hold_elapsed();
            self.dirty(now, true);
        }
        let mouse_mode = self.effective_mouse_mode();
        if mouse_mode != self.published_mouse_mode {
            self.published_mouse_mode = mouse_mode;
            callback(id, Event::MouseMode(mouse_mode));
        }
        if self.dirty_due.is_some_and(|due| now >= due) {
            self.dirty_due = None;
            self.last_dirty = Some(Instant::now());
            callback(id, Event::Dirty);
        }
        let mut summary_due = None;
        // If the receipt beat List, hold activity until we can apply the
        // sampled boundary or fall back to the receipt's arrival time.
        if self.summary_pending
            && !self.final_sent
            && !(self.input_fence.is_some() && self.first_user_write_ack.is_some())
        {
            let due = self
                .last_summary
                .map_or(now, |last| last + SUMMARY_INTERVAL);
            if now >= due {
                self.publish_summary(id, callback);
            } else {
                summary_due = Some(due);
            }
        }
        let (restore_due, restore) = self.tick_restore(now);
        let compression_due = self.tick_compression(now);
        let next = [
            self.hold_due,
            self.dirty_due,
            summary_due,
            restore_due,
            compression_due,
        ]
        .into_iter()
        .flatten()
        .min();
        (next, restore)
    }
}

#[cfg(test)]
fn compression_session() -> Session {
    let size = Size {
        cols: 200,
        rows: 50,
        cell_w: 8,
        cell_h: 16,
    };
    let screen = std::sync::Arc::new(std::sync::Mutex::new(
        crate::vt::Terminal::new(size.cols, size.rows).unwrap(),
    ));
    Session::new(None, screen, size)
}

#[cfg(test)]
#[test]
fn new_output_and_visibility_postpone_background_compression() {
    let mut session = compression_session();
    session.feed(&b"line\r\n".repeat(5000));
    assert!(session.compression_due.is_some());
    if !session
        .screen
        .lock()
        .unwrap()
        .memory_usage()
        .compression_supported
    {
        return;
    }

    let now = Instant::now();
    session.compression_due = Some(now);
    let next = session
        .tick_compression(now)
        .expect("filled scrollback needs more steps");
    let compressed = session
        .screen
        .lock()
        .unwrap()
        .memory_usage()
        .primary
        .compressed_pages;
    assert!(compressed > 0);

    let before_output = Instant::now();
    session.feed(b"more\r\n");
    let idle_again = session.compression_due.unwrap();
    assert!(idle_again >= before_output + COMPRESSION_IDLE);
    assert_eq!(session.tick_compression(next), Some(idle_again));
    let after_output = session
        .screen
        .lock()
        .unwrap()
        .memory_usage()
        .primary
        .compressed_pages;
    session.visible = true;
    assert_eq!(session.tick_compression(idle_again), None);
    session.visible = false;
    assert_eq!(
        session.tick_compression(idle_again),
        Some(idle_again + COMPRESSION_IDLE)
    );
    assert_eq!(
        session
            .screen
            .lock()
            .unwrap()
            .memory_usage()
            .primary
            .compressed_pages,
        after_output
    );
}

#[cfg(test)]
#[test]
fn hidden_write_that_ends_on_alternate_screen_compresses_primary_history() {
    let mut session = compression_session();
    let mut frame = b"line\r\n".repeat(5000);
    frame.extend_from_slice(b"\x1b[?1049h");
    session.feed(&frame);
    let (supported, before) = {
        let terminal = session.screen.lock().unwrap();
        assert!(terminal.alternate_screen());
        assert_eq!(terminal.history_rows(), 0);
        let usage = terminal.memory_usage();
        (usage.compression_supported, usage.primary.resident_bytes)
    };
    let due = session
        .compression_due
        .expect("background output schedules compression");
    if !supported {
        return;
    }

    let mut next = Some(due);
    for _ in 0..100 {
        let Some(now) = next else { break };
        next = session.tick_compression(now);
    }
    assert_eq!(next, None);
    let terminal = session.screen.lock().unwrap();
    assert!(terminal.alternate_screen());
    let after = terminal.memory_usage().primary;
    assert!(after.compressed_pages > 0 && after.resident_bytes < before);
}

#[cfg(test)]
#[test]
fn show_then_hide_in_one_command_batch_restarts_compression_idle_period() {
    let shared = Shared {
        queue: super::kqueue::Queue::new().unwrap(),
        inbox: std::sync::Mutex::default(),
        atlas: std::sync::Mutex::default(),
    };
    let mut driver = super::Driver::new(&shared, None, None, None);
    let mut session = compression_session();
    let now = Instant::now();
    session.compression_due = Some(now);
    driver.register(1, session);
    let callback: &Callback = &|_, _| {};
    for command in [Command::Visible(1, true), Command::Visible(1, false)] {
        driver.command(command, callback);
    }

    let session = driver.sessions.get_mut(&1).unwrap();
    assert!(!session.visible);
    assert_eq!(session.tick_compression(now), Some(now + COMPRESSION_IDLE));
}

#[cfg(test)]
#[test]
fn busy_vt_does_not_spend_another_sessions_compression_step() {
    let mut busy = compression_session();
    let mut available = compression_session();
    let screen = std::sync::Arc::clone(&busy.screen);
    let _locked = screen.lock().unwrap();
    let now = Instant::now();
    busy.compression_due = Some(now);
    available.compression_due = Some(now);

    assert_eq!(
        busy.tick_compression(now),
        Some(now + COMPRESSION_STEP_INTERVAL)
    );
    assert_eq!(NEXT_COMPRESSION_STEP.get(), None);
    available.tick_compression(now);
    assert!(NEXT_COMPRESSION_STEP.get().is_some());
}

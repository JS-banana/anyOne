//! Terminal state, effects, and the deadlines for publishing changes.
#[path = "local.rs"]
mod local;

use super::{
    IO_BUDGET,
    runtime::{Callback, Command, Error, Event, Screen, Shared, Summary, WRITE_LIMIT},
};
use crate::{
    pty::{CLOSE_GRACE, Closing, Exit, Pty, Size},
    vt::{Effects, HOLD_LIMIT, pointer::MouseMode},
};
use std::collections::VecDeque;
use std::io;
use std::mem;
use std::time::{Duration, Instant};

pub(super) const DIRTY_INTERVAL: Duration = Duration::from_millis(4);
const SUMMARY_INTERVAL: Duration = Duration::from_millis(250);

pub(super) struct Replay {
    pub(super) bytes: Vec<u8>,
    pub(super) offset: usize,
}

pub(super) struct Session {
    pub(super) pty: Option<Pty>,
    pub(super) replay: Option<Replay>,
    pub(super) screen: Screen,
    writes: VecDeque<Vec<u8>>,
    write_offset: usize,
    write_enabled: bool,
    pub(super) write_closed: bool,
    pub(super) eof: bool,
    pub(super) read_in_batch: bool,
    pub(super) read_drained: bool,
    pub(super) root_exit: RootExit,
    pub(super) closing: Option<Closing>,
    close_due: Option<Instant>,
    pub(super) visible: bool,
    mouse_mode: MouseMode,
    published_mouse_mode: MouseMode,
    pub(super) dirty_due: Option<Instant>,
    pub(super) last_dirty: Option<Instant>,
    engine_hold: Option<Instant>,
    hold_due: Option<Instant>,
    pub(super) summary: Summary,
    last_summary: Option<Instant>,
    summary_pending: bool,
    final_sent: bool,
}

pub(super) enum RootExit {
    Running,
    ReapAfter { due: Instant, delay: Duration },
    Exited(Exit),
}

impl Session {
    pub(super) fn new(pty: Option<Pty>, screen: Screen) -> Self {
        let eof = pty.is_none();
        Self {
            pty,
            replay: None,
            screen,
            writes: VecDeque::new(),
            write_offset: 0,
            write_enabled: false,
            write_closed: eof,
            eof,
            read_in_batch: false,
            read_drained: false,
            root_exit: RootExit::Running,
            closing: None,
            close_due: None,
            visible: false,
            mouse_mode: MouseMode::default(),
            published_mouse_mode: MouseMode::default(),
            dirty_due: None,
            last_dirty: None,
            engine_hold: None,
            hold_due: None,
            summary: Summary::default(),
            last_summary: None,
            summary_pending: false,
            final_sent: false,
        }
    }

    pub(super) fn dirty(&mut self, due: Instant, immediate: bool) {
        if self.visible
            && self.hold_due.is_none()
            && self.closing.is_none()
            && (immediate || self.dirty_due.is_none_or(|pending| due < pending))
        {
            self.dirty_due = Some(due);
        }
    }

    pub(super) fn visual_change(&mut self, now: Instant) {
        // Wake on the leading edge after idle; coalesce the rest of a
        // burst against the last callback, not the arrival of each input/read.
        let due = self
            .last_dirty
            .map_or(now, |last| now.max(last + DIRTY_INTERVAL));
        self.dirty(due, false);
    }

    fn feed(&mut self, bytes: &[u8]) -> Effects {
        let mut terminal = self.screen.lock().unwrap();
        terminal.write(bytes);
        self.mouse_mode = terminal.mouse_mode();
        terminal.drain()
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
            || effects.notification.is_some()
            || effects.clipboard.is_some()
            || effects.ignored_status != 0
            || effects.dropped_clipboard != 0
            || effects.callback_panicked;
        self.summary_pending |= changed;
        if let Some(status) = effects.status {
            s.status = status;
        }
        if let Some(title) = effects.title {
            s.title = title;
        }
        s.bells = s.bells.saturating_add(effects.bells);
        if effects.notification.is_some() {
            s.notification = effects.notification;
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

    fn end_writes(&mut self, shared: &Shared, id: u64) {
        self.write_closed = true;
        self.writes.clear();
        self.write_offset = 0;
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
    ) -> Result<(), Error> {
        let bytes = bytes.and_then(|bytes| {
            // The pinned encoder never exceeds the kind's reservation. Do
            // not queue a partial input if that changes in a future upgrade.
            (bytes.len() <= reserved)
                .then_some(bytes)
                .ok_or(Error::System)
        });
        let len = bytes.as_ref().map_or(0, Vec::len);
        if let Some(access) = shared.inbox.lock().unwrap().sessions.get_mut(&id) {
            access.pending -= reserved - len;
        }
        self.queue_write(shared, id, bytes?)
    }

    fn apply_effects(&mut self, shared: &Shared, id: u64, mut effects: Effects, output: bool) {
        if self.pty.is_none() {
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
                    && reply.len() <= WRITE_LIMIT - access.pending
                {
                    access.pending += reply.len();
                    inbox.commands.push_back(Command::Write(id, reply));
                } else {
                    self.summary.dropped_replies = self.summary.dropped_replies.saturating_add(1);
                    self.summary_pending = true;
                }
            }
        }
        self.effects(effects, Instant::now(), output);
    }

    pub(super) fn resize(&mut self, shared: &Shared, id: u64, size: Size) -> io::Result<()> {
        let effects = {
            let mut t = self.screen.lock().unwrap();
            if !t.resize(size.cols, size.rows, size.cell_w.into(), size.cell_h.into()) {
                return Err(io::Error::other("VT resize failed"));
            }
            t.drain()
        };
        // A slave can hang up between queuing resize and applying it. Keep
        // the new VT size in that case; read will still drain the transport.
        if !self.eof
            && let Some(pty) = self.pty.as_mut()
            && let Err(error) = pty.resize(size)
            && !matches!(error.raw_os_error(), Some(libc::ENOTTY | libc::EIO))
        {
            return Err(error);
        }
        self.apply_effects(shared, id, effects, false);
        // Keep the existing deferred resize wake. Actual output can still
        // advance it without postponing an already scheduled wake.
        self.dirty(Instant::now() + DIRTY_INTERVAL, false);
        Ok(())
    }

    pub(super) fn service(&mut self, shared: &Shared, id: u64, input: &mut [u8], now: Instant) {
        if let Some(mut replay) = self.replay.take() {
            let end = replay
                .offset
                .saturating_add(IO_BUDGET)
                .min(replay.bytes.len());
            let effects = self.feed(&replay.bytes[replay.offset..end]);
            self.apply_effects(shared, id, effects, end != replay.offset);
            if end == replay.bytes.len() {
                self.root_exit = RootExit::Exited(Exit::Code(0));
            } else {
                replay.offset = end;
                self.replay = Some(replay);
            }
        }
        if matches!(self.root_exit, RootExit::ReapAfter { due, .. } if now >= due) {
            self.try_reap(now);
        }
        if self.close_due.is_some_and(|due| now >= due) {
            self.close_due = self.closing.as_mut().unwrap().advance(
                self.pty.as_mut().unwrap(),
                now,
                CLOSE_GRACE,
            );
            if self.close_due.is_none() {
                self.read_drained = false;
            }
        }
        // Each round starts with the previous kevent batch. READ and the
        // forced exit drain share that round's 64 KiB budget. If READ ran
        // before NOTE_EXIT, the following round takes a fresh drain probe.
        let read_already = mem::take(&mut self.read_in_batch);
        if !read_already && self.needs_drain() && self.read(shared, id, input).is_err() {
            self.fail(shared, id);
        }
        if (self.eof || self.read_drained)
            && self.summary.exit.is_none()
            && let RootExit::Exited(exit) = self.root_exit
        {
            // Keep reading any inherited slave, but the root no longer
            // accepts input. A transport failure is reported with its exit.
            if !self.write_closed {
                self.end_writes(shared, id);
                if self.watch_writes(&shared.queue, id).is_err() {
                    self.fail(shared, id);
                }
            }
            self.summary.exit = Some(exit);
            self.summary_pending = true;
        }
    }

    pub(super) fn tick(
        &mut self,
        id: u64,
        callback: &Callback,
        now: Instant,
    ) -> (bool, Option<Instant>) {
        if self.eof
            && self.close_due.is_none()
            && matches!(self.root_exit, RootExit::Exited(_))
            && let Some(pty) = &mut self.pty
        {
            pty.close_master();
        }
        if self.hold_due.is_some_and(|due| now >= due) {
            self.hold_due = None;
            self.screen.lock().unwrap().render_hold_elapsed();
            self.dirty(now, true);
        }
        let mouse_mode = if self.write_closed {
            MouseMode::default()
        } else {
            self.mouse_mode
        };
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
        if self.summary_pending && !self.final_sent {
            let due = self
                .last_summary
                .map_or(now, |last| last + SUMMARY_INTERVAL);
            if now >= due {
                self.last_summary = Some(Instant::now());
                callback(id, Event::Summary(&self.summary));
                self.summary_pending = false;
                self.summary.bells = 0;
                self.summary.clipboard = None;
                self.summary.notification = None;
                self.final_sent = self.summary.exit.is_some();
            } else {
                summary_due = Some(due);
            }
        }
        let remove = self.closing.is_some()
            && self.close_due.is_none()
            && (self.eof || self.read_drained)
            && self.final_sent;
        (
            remove,
            [
                self.close_due,
                self.hold_due,
                self.dirty_due,
                summary_due,
                match self.root_exit {
                    RootExit::ReapAfter { due, .. } => Some(due),
                    _ => None,
                },
            ]
            .into_iter()
            .flatten()
            .min(),
        )
    }
}

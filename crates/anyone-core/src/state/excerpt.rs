//! One explicit read per workspace. No transcript body lives in State.
//! While a panel is open, a private kqueue waits for invalidation or
//! cancellation. It never uses the terminal IO thread or a polling timer.

use super::{model::Session, *};
use crate::{
    agents::{AgentKind, excerpt::Source, lines::Position},
    io::kqueue::{Queue, event},
};
use std::{mem::MaybeUninit, os::fd::AsRawFd};

impl Session {
    pub(super) fn excerpt_identity(&self) -> Option<(AgentKind, Position)> {
        let row = &self.row;
        let kind = AgentKind::parse(&row.agent_kind)?;
        if row.adopted
            || row.spawn_uncertain
            || self.core_id.is_none()
            || !self.readable()
            || row.dispatched_at? <= 0
            || !row.vendor_data_dir.as_ref()?.is_absolute()
        {
            return None;
        }
        let vendor = row.vendor_session_id.as_deref()?;
        Uuid::new(vendor.as_bytes().try_into().ok()?)?;
        match kind {
            AgentKind::Shell => return None,
            AgentKind::Agy if self.vendor_lookup.live_agy_run != row.dispatched_at => return None,
            AgentKind::Claude | AgentKind::Pi if vendor != row.id => return None,
            _ => {}
        }
        Some((kind, self.primary_cursor()?))
    }
}

struct Job {
    request: CommandId,
    uuid: Uuid,
    run_us: i64,
    core: u64,
    source: Source,
}

impl Job {
    fn matches(&self, state: &State) -> bool {
        let Some(session) = state.excerpt_session(self.uuid, self.run_us, self.core) else {
            return false;
        };
        let Some((kind, position)) = session.excerpt_identity() else {
            return false;
        };
        let row = &session.row;
        let source = &self.source;
        kind == source.kind
            && position.dev == source.position.dev
            && position.inode == source.position.inode
            && position.offset >= source.position.offset
            && row.vendor_session_id.as_ref() == Some(&source.vendor)
            && row.vendor_data_dir.as_ref() == Some(&source.directory)
            && row.transcript_path.as_deref().map(Path::new) == Some(source.path.as_path())
            && row.cwd == source.cwd
    }
}

struct Active {
    job: Arc<Job>,
    queue: Arc<Queue>,
    worker: JoinHandle<()>,
    stopping: bool,
}

impl Active {
    fn stop(&mut self) {
        if !self.stopping {
            self.stopping = true;
            let _ = self.queue.wake();
        }
    }
}

#[derive(Default)]
pub(super) struct Reader {
    active: Option<Active>,
    queued: Option<Job>,
}

impl Drop for Reader {
    fn drop(&mut self) {
        if let Some(mut active) = self.active.take() {
            active.stop();
            let _ = active.worker.join();
        }
    }
}

impl State {
    fn excerpt_session(&self, uuid: Uuid, run_us: i64, core: u64) -> Option<&Session> {
        if !self.app_active || !self.reading_window_visible || self.focused != Some(uuid) {
            return None;
        }
        self.sessions.iter().find(|session| {
            session.uuid == uuid && session.run_us() == run_us && session.core_id == Some(core)
        })
    }

    fn current_excerpt(&self, request: CommandId) -> bool {
        self.mailbox.excerpt.load(Ordering::Acquire) == request
    }

    pub(super) fn read_excerpt(&mut self, request: CommandId, uuid: Uuid, run_us: i64, core: u64) {
        if !self.current_excerpt(request) {
            return;
        }
        self.excerpt.queued = None;
        if let Some(active) = self.excerpt.active.as_mut() {
            active.stop();
        }
        let Some(session) = self.excerpt_session(uuid, run_us, core) else {
            return self.revoke_excerpt(request, ExcerptProblem::Changed);
        };
        let Some((kind, position)) = session.excerpt_identity() else {
            return self.revoke_excerpt(request, ExcerptProblem::Unavailable);
        };
        let row = &session.row;
        let source = Source {
            kind,
            position,
            cwd: row.cwd.clone(),
            vendor: row.vendor_session_id.clone().unwrap(),
            directory: row.vendor_data_dir.clone().unwrap(),
            path: row.transcript_path.as_deref().unwrap().into(),
        };
        self.excerpt.queued = Some(Job {
            request,
            uuid,
            run_us,
            core,
            source,
        });
        self.start_excerpt();
    }

    fn start_excerpt(&mut self) {
        if self.excerpt.active.is_some() {
            return;
        }
        let Some(job) = self.excerpt.queued.take() else {
            return;
        };
        let request = job.request;
        if !self.current_excerpt(request) {
            return;
        }
        if !job.matches(self) {
            return self.revoke_excerpt(request, ExcerptProblem::Changed);
        }
        let job = Arc::new(job);
        let Ok(queue) = Queue::new().map(Arc::new) else {
            return self.revoke_excerpt(request, ExcerptProblem::Unavailable);
        };
        let inbox = self.mailbox.clone();
        let reading = job.clone();
        let events = queue.clone();
        let result = thread::Builder::new()
            .name("anyone-excerpt".into())
            .spawn(move || {
                let reason = read_and_watch(&reading, &events, &inbox);
                let _ = inbox.send(Message::ExcerptEnded(request, reason));
            });
        match result {
            Ok(worker) => {
                self.excerpt.active = Some(Active {
                    job,
                    queue,
                    worker,
                    stopping: false,
                })
            }
            Err(_) => self.revoke_excerpt(request, ExcerptProblem::Unavailable),
        }
    }

    pub(super) fn check_excerpt(&mut self) {
        let Some(active) = &self.excerpt.active else {
            return;
        };
        if active.stopping {
            return;
        }
        let request = active.job.request;
        if !self.current_excerpt(request) || !active.job.matches(self) {
            self.stop_excerpt(request);
            self.revoke_excerpt(request, ExcerptProblem::Changed);
        }
    }

    pub(super) fn stop_excerpt(&mut self, request: CommandId) {
        self.excerpt.queued.take_if(|job| job.request == request);
        if let Some(active) = &mut self.excerpt.active
            && active.job.request == request
        {
            active.stop();
        }
    }

    pub(super) fn excerpt_ready(&mut self, request: CommandId, turns: &[ExcerptTurn]) {
        self.check_excerpt();
        if self.current_excerpt(request)
            && self
                .excerpt
                .active
                .as_ref()
                .is_some_and(|a| !a.stopping && a.job.request == request)
        {
            (self.events)(Event::Excerpt {
                request,
                result: Ok(turns),
            });
        }
    }

    pub(super) fn excerpt_ended(&mut self, request: CommandId, reason: ExcerptProblem) {
        let Some(active) = self.excerpt.active.take_if(|a| a.job.request == request) else {
            return;
        };
        let _ = active.worker.join();
        self.revoke_excerpt(request, reason);
        self.start_excerpt();
    }

    fn revoke_excerpt(&self, request: CommandId, reason: ExcerptProblem) {
        if self
            .mailbox
            .excerpt
            .compare_exchange(request, 0, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            (self.events)(Event::Excerpt {
                request,
                result: Err(reason),
            });
        }
    }
}

// File handles and watches exist only on the utility worker and only while
// this particular presentation is live. Normal appends don't reread text.
fn read_and_watch(job: &Job, queue: &Queue, mailbox: &Mailbox) -> ExcerptProblem {
    let cancelled = || mailbox.excerpt.load(Ordering::Acquire) != job.request;
    if io::utility_qos().is_err() {
        return ExcerptProblem::Unavailable;
    }
    let mut files = Vec::new();
    let result = job.source.read(cancelled, |file| {
        let meta = file.metadata()?;
        let flags = libc::NOTE_ATTRIB
            | libc::NOTE_DELETE
            | libc::NOTE_RENAME
            | libc::NOTE_REVOKE
            | libc::NOTE_LINK
            | if meta.is_file() {
                libc::NOTE_WRITE | libc::NOTE_EXTEND
            } else {
                0
            };
        queue.change(event(
            file.as_raw_fd() as usize,
            libc::EVFILT_VNODE,
            libc::EV_ADD | libc::EV_CLEAR,
            flags,
            0,
            files.len() as u64,
        ))?;
        files.push((file, meta.len()));
        Ok(())
    });
    let mut turns = match result {
        Ok(body) => Some(body),
        Err(reason) => return reason,
    };
    let mut buffer = [MaybeUninit::uninit(); 8];
    while !cancelled() {
        let Ok(events) = queue.wait(&mut buffer, turns.is_some()) else {
            return ExcerptProblem::Unavailable;
        };
        for notification in events {
            if notification.filter == libc::EVFILT_USER {
                return ExcerptProblem::Cancelled;
            }
            if notification.flags & libc::EV_ERROR != 0 {
                return ExcerptProblem::Unavailable;
            }
            let index = notification.udata.addr();
            let Some((file, previous)) = files.get_mut(index) else {
                return ExcerptProblem::Changed;
            };
            let flags = notification.fflags;
            if flags & !(libc::NOTE_EXTEND | libc::NOTE_WRITE) != 0
                || flags & libc::NOTE_EXTEND == 0
            {
                return ExcerptProblem::Changed;
            }
            let Ok(current) = file.metadata() else {
                return ExcerptProblem::Changed;
            };
            if current.len() <= *previous {
                return ExcerptProblem::Changed;
            }
            *previous = current.len();
        }
        if let Some(body) = turns.take()
            && (cancelled()
                || mailbox
                    .send(Message::ExcerptReady(job.request, body))
                    .is_err())
        {
            return ExcerptProblem::Cancelled;
        }
    }
    ExcerptProblem::Cancelled
}

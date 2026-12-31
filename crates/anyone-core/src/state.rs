//! Application-wide workspace. The state thread is the only SQLite owner.

mod attach;
mod closing;
mod commands;
mod companion;
mod daemon_update;
mod excerpt;
mod git_changes;
mod history;
mod instance;
mod metadata;
mod model;
mod reconcile;
mod recovery;
mod shell;
mod snapshot;
mod status;
mod subcalls;
mod system;
mod tap;
#[cfg(test)]
mod tests;
mod transcripts;

pub use crate::agents::excerpt::{Problem as ExcerptProblem, Turn as ExcerptTurn};
use crate::{env, git, io, store};
pub use crate::{
    io::{Error as RuntimeError, Event as IoEvent, Runtime, Summary},
    vt::{
        Notification, ProgramStatus,
        input::KeyEvent,
        pointer::{MouseMode, Scroll},
    },
};
pub use anyoned::protocol::{Size, Uuid};
use commands::Action;
pub use companion::{CompanionEvent, CompanionSettings, CompanionSnapshot};
pub use history::{ArchivedSession, RecoveryPlan};
pub(crate) use instance::has_open_app_lock;
use model::State;
pub use snapshot::{
    ProfileSnapshot, ProjectGitSnapshot, ProjectSnapshot, QuotaSnapshot, SessionSnapshot,
    WorkspaceSnapshot,
};
pub use status::{Lifecycle, WaitingKind};
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    sync::{Arc, Condvar, Mutex, mpsc},
    thread::{self, JoinHandle},
    time::Instant,
};
pub use subcalls::{
    StdinKind, SubcallLog, SubcallLogStopReason, SubcallSnapshot, SubcallStream, SubcallWarning,
    TimelineItem, TimelineKind, TimelineSnapshot, TimelineStatus,
};

#[derive(Debug)]
pub enum Error {
    System(std::io::ErrorKind),
    Store(store::Error),
    Runtime(RuntimeError),
    SpawnUncertain,
    Stopped,
    AlreadyRunning,
    HomeConflict,
    NotFound,
    MissingTerminalProfile,
    DirectoryUnverified,
    Invalid,
    InvalidProfile(crate::profile::FieldError),
    ProjectInUse,
    AdoptionUnavailable(Uuid),
    ProcessWatchUnavailable(Uuid),
    OldProcessRunning,
    OldProcessUnavailable,
    DaemonUpdating,
    DaemonRestartTimedOut,
    DaemonAdoptionPending,
    DaemonReconcile(String),
    RecoveryConfirmationRequired,
    Detached,
    SessionDisplaced(Uuid),
    Launch(crate::agents::LaunchError),
}

/// Safe for diagnostics (03 §10): variant names, error kinds and store codes
/// only. Session IDs and strings that can carry paths or another program's
/// text are left out. Every variant is listed so a new one is reviewed here.
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let name = match self {
            Self::System(kind) => return write!(f, "System({kind:?})"),
            Self::Store(error) => return write!(f, "Store: {error}"),
            Self::Runtime(RuntimeError::DaemonStartup(_)) => "Runtime(DaemonStartup)",
            Self::Runtime(error) => return write!(f, "Runtime({error:?})"),
            Self::InvalidProfile(error) => return write!(f, "InvalidProfile({:?})", error.field),
            Self::Launch(error) => return write!(f, "Launch({error:?})"),
            Self::SpawnUncertain => "SpawnUncertain",
            Self::Stopped => "Stopped",
            Self::AlreadyRunning => "AlreadyRunning",
            Self::HomeConflict => "HomeConflict",
            Self::NotFound => "NotFound",
            Self::MissingTerminalProfile => "MissingTerminalProfile",
            Self::DirectoryUnverified => "DirectoryUnverified",
            Self::Invalid => "Invalid",
            Self::ProjectInUse => "ProjectInUse",
            Self::AdoptionUnavailable(_) => "AdoptionUnavailable",
            Self::ProcessWatchUnavailable(_) => "ProcessWatchUnavailable",
            Self::OldProcessRunning => "OldProcessRunning",
            Self::OldProcessUnavailable => "OldProcessUnavailable",
            Self::DaemonUpdating => "DaemonUpdating",
            Self::DaemonRestartTimedOut => "DaemonRestartTimedOut",
            Self::DaemonAdoptionPending => "DaemonAdoptionPending",
            Self::DaemonReconcile(_) => "DaemonReconcile",
            Self::RecoveryConfirmationRequired => "RecoveryConfirmationRequired",
            Self::Detached => "Detached",
            Self::SessionDisplaced(_) => "SessionDisplaced",
        };
        f.write_str(name)
    }
}

impl From<std::io::Error> for Error {
    fn from(error: std::io::Error) -> Self {
        Self::System(error.kind())
    }
}

impl From<store::Error> for Error {
    fn from(error: store::Error) -> Self {
        Self::Store(error)
    }
}

pub enum Event<'a> {
    #[cfg(test)]
    VendorRoundDrained(Uuid),
    Io {
        id: u64,
        event: IoEvent<'a>,
    },
    Warning(Error),
    StoreRebuilt,
    DaemonDisconnected,
    Snapshot(&'a WorkspaceSnapshot),
    SubcallLog(SubcallLog<'a>),
    SubcallTimeline(TimelineSnapshot<'a>),
    Notification {
        uuid: Uuid,
        run_us: i64,
        note: &'a Notification,
        subcall: Option<u64>,
    },
    Command {
        request: CommandId,
        result: Result<Outcome, Error>,
    },
    Changes {
        request: CommandId,
        project: i64,
        revision: u64,
        summary: Option<&'a git::GitSummary>,
    },
    /// Borrowed for this call only. A later revocation has the same request ID.
    Excerpt {
        request: CommandId,
        result: Result<&'a [ExcerptTurn], ExcerptProblem>,
    },
    FilePreview {
        request: CommandId,
        result: Result<&'a git::preview::Document, git::preview::Problem>,
    },
    History {
        request: CommandId,
        sessions: &'a [ArchivedSession],
    },
}

pub type CommandId = u64;

#[derive(Clone, Copy)]
pub(crate) struct NotificationTarget {
    pub uuid: Uuid,
    pub run_us: i64,
    pub subcall: Option<u64>,
}

/// One presentation of an event on a particular attachment or end page.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Reading {
    pub uuid: Uuid,
    pub core_id: Option<u64>,
    pub run_us: i64,
    pub version: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Outcome {
    Done,
    Project(i64),
    Directory {
        worktree: Option<String>,
        branch: Option<String>,
    },
    Profile(i64),
    Session(Uuid),
    Recovery(RecoveryPlan),
    LaunchReview {
        agent: crate::agents::AgentKind,
        risks: u32,
        recovery: Option<Uuid>,
    },
}

type Events = dyn for<'a> Fn(Event<'a>) + Send + Sync;
type Hydrate = dyn FnOnce(&Path, &dyn Fn() -> bool) -> Result<env::Hydrated, env::Error> + Send;

enum Message {
    RuntimeFailed,
    Detached(u64),
    Summary(u64, Box<Summary>),
    ReadingWindow(bool, Instant),
    Command(CommandId, Action),
    Launch(CommandId, Uuid),
    SpawnResult(CommandId, Result<io::Spawned, io::SpawnError>),
    Hydrated(Option<Box<env::Hydrated>>, u64),
    Inspected(CommandId, history::Report),
    ProjectResolved(Result<git::ProjectIdentity, Error>),
    ChangesCollected(i64, std::io::Result<Option<git::GitSummary>>),
    ExcerptReady(CommandId, Vec<ExcerptTurn>),
    ExcerptEnded(CommandId, Option<ExcerptProblem>),
    WithdrawExcerpt(CommandId, bool),
    FileRead(
        CommandId,
        Result<git::preview::Document, git::preview::Problem>,
    ),
    Sessions(Result<Vec<anyoned::protocol::Session>, RuntimeError>),
    Remote(io::RemoteEvent),
}

impl Message {
    fn is_focus(&self) -> bool {
        matches!(
            self,
            Self::Command(
                _,
                Action::Focus(..)
                    | Action::FocusExisting(..)
                    | Action::VisitNotification(NotificationTarget { subcall: None, .. }, _)
            )
        )
    }
}

#[derive(Default)]
struct Inbox {
    excerpt_owner: Option<Uuid>,
    queue: VecDeque<Message>,
    stopped: bool,
    daemon_updating: bool,
}

#[derive(Default)]
struct Mailbox {
    excerpt: AtomicU64,
    inbox: Mutex<Inbox>,
    ready: Condvar,
}

impl Mailbox {
    fn expire_excerpt(&self, request: CommandId) -> bool {
        request != 0
            && self
                .excerpt
                .compare_exchange(request, 0, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
    }

    fn send(&self, message: Message) -> Result<(), Error> {
        let mut inbox = self.inbox.lock().unwrap();
        if inbox.stopped {
            return Err(Error::Stopped);
        }
        if inbox.daemon_updating
            && matches!(&message, Message::Command(_, action) if action.blocked_during_daemon_update())
        {
            return Err(Error::DaemonUpdating);
        }
        if let Message::Command(request, action) = &message {
            if let Action::ReadExcerpt(uuid, ..) = action {
                inbox.excerpt_owner = Some(*uuid);
                self.excerpt.store(*request, Ordering::Release);
            } else if self.excerpt.load(Ordering::Acquire) != 0
                && inbox
                    .excerpt_owner
                    .is_some_and(|owner| action.withdraws_excerpt(owner))
            {
                // A foreground withdrawal must precede delivery even when
                // focus changes themselves wait behind a daemon inventory.
                let old = self.excerpt.swap(0, Ordering::AcqRel);
                if old != 0 {
                    inbox.queue.push_back(Message::WithdrawExcerpt(old, true));
                }
            }
        }
        inbox.queue.push_back(message);
        self.ready.notify_one();
        Ok(())
    }

    fn receive(&self, deadline: Option<Instant>) -> Result<Option<Message>, Error> {
        let mut inbox = self.inbox.lock().unwrap();
        loop {
            if inbox.stopped {
                return Err(Error::Stopped);
            }
            let remaining = deadline.map(|due| due.saturating_duration_since(Instant::now()));
            if remaining.is_some_and(|delay| delay.is_zero()) {
                return Ok(None);
            }
            if let Some(message) = inbox.queue.pop_front() {
                return Ok(Some(message));
            }
            inbox = if let Some(remaining) = remaining {
                self.ready.wait_timeout(inbox, remaining).unwrap().0
            } else {
                self.ready.wait(inbox).unwrap()
            };
        }
    }

    fn has_pending_focus(&self) -> bool {
        self.inbox
            .lock()
            .unwrap()
            .queue
            .iter()
            .any(Message::is_focus)
    }

    fn is_stopped(&self) -> bool {
        self.inbox.lock().unwrap().stopped
    }

    fn set_daemon_updating(&self, updating: bool) {
        self.inbox.lock().unwrap().daemon_updating = updating;
    }

    fn stop(&self) {
        let mut inbox = self.inbox.lock().unwrap();
        inbox.stopped = true;
        self.excerpt.store(0, Ordering::Release);
        inbox.queue.clear();
        self.ready.notify_one();
    }
}

pub struct Workspace {
    runtime: Arc<Runtime>,
    mailbox: Arc<Mailbox>,
    thread: Option<JoinHandle<()>>,
    next: AtomicU64,
}

impl Workspace {
    /// Blocking setup: call off the UI thread. The callback runs on either
    /// `anyone-io` (original IO events) or `anyone-state` and must not block.
    pub fn open(
        home: PathBuf,
        anyoned_path: Option<PathBuf>,
        events: impl for<'a> Fn(Event<'a>) + Send + Sync + 'static,
    ) -> Result<Self, Error> {
        Self::open_configured(home, anyoned_path, events, true, false)
    }

    pub(crate) fn open_configured(
        home: PathBuf,
        anyoned_path: Option<PathBuf>,
        events: impl for<'a> Fn(Event<'a>) + Send + Sync + 'static,
        refresh_environment: bool,
        auto_archive: bool,
    ) -> Result<Self, Error> {
        let hydrate: Option<Box<Hydrate>> = if refresh_environment {
            Some(Box::new(|home, cancelled| {
                env::refresh_at(home, None, cancelled)
            }))
        } else {
            None
        };
        Self::open_inner(home, anyoned_path, events, hydrate, auto_archive)
    }

    pub(crate) fn open_inner(
        home: PathBuf,
        anyoned_path: Option<PathBuf>,
        events: impl for<'a> Fn(Event<'a>) + Send + Sync + 'static,
        hydrate: Option<Box<Hydrate>>,
        auto_archive: bool,
    ) -> Result<Self, Error> {
        let events: Arc<Events> = Arc::new(events);
        let tap_executable = anyoned_path.as_deref().map(crate::agents::tap_executable);
        let mailbox = Arc::<Mailbox>::default();
        let (ready, started) = mpsc::sync_channel(1);
        let worker = Arc::clone(&mailbox);
        let thread = thread::Builder::new()
            .name("anyone-state".into())
            .spawn(move || {
                let result = (|| {
                    io::utility_qos()?;
                    let (lock, home) = instance::acquire(&home)?;
                    let (mut store, status) = store::Store::open_at(&home)?;
                    let model = store.load()?;
                    let inbox = Arc::clone(&worker);
                    let remote = Arc::clone(&worker);
                    let forward = Arc::clone(&events);
                    let runtime = Runtime::start_with_remote(
                        Box::new(move |id, event| {
                            let message = match &event {
                                IoEvent::RuntimeFailed => Some(Message::RuntimeFailed),
                                IoEvent::Detached => Some(Message::Detached(id)),
                                IoEvent::Sessions(result) => {
                                    Some(Message::Sessions(result.clone().map(<[_]>::to_vec)))
                                }
                                IoEvent::Summary(summary) => {
                                    Some(Message::Summary(id, Box::new((*summary).clone())))
                                }
                                _ => None,
                            };
                            if let Some(message) = message {
                                let _ = inbox.send(message);
                            }
                            forward(Event::Io { id, event });
                        }),
                        anyoned_path,
                        Some(home.clone()),
                        Some(Box::new(move |event| {
                            let _ = remote.send(Message::Remote(event));
                        })),
                    )?;
                    Ok((lock, home, store, status, model, Arc::new(runtime)))
                })();
                let (_lock, home, store, status, model, runtime) = match result {
                    Ok(pair) => pair,
                    Err(error) => {
                        let _ = ready.send(Err(error));
                        return;
                    }
                };
                let end = Shutdown(&worker, &runtime);
                if ready.send(Ok(Arc::clone(&runtime))).is_ok() {
                    if status == store::OpenStatus::Rebuilt {
                        events(Event::StoreRebuilt);
                    }
                    let mut state = State::new(
                        store,
                        model,
                        Arc::clone(&runtime),
                        worker.clone(),
                        home,
                        events,
                    );
                    state.tap_executable = tap_executable;
                    // The very first List can report a new exit from while the
                    // App was away. Previously ended rows stay untouched.
                    state.closing.set_auto_archive(auto_archive);
                    state.run(hydrate);
                }
                drop(end);
            })?;
        match started.recv().unwrap_or(Err(Error::Stopped)) {
            Ok(runtime) => Ok(Self {
                runtime,
                mailbox,
                thread: Some(thread),
                next: AtomicU64::new(1),
            }),
            Err(error) => {
                let _ = thread.join();
                Err(error)
            }
        }
    }

    /// Handle for input and rendering; workspace lifecycle belongs to `Workspace`.
    pub fn runtime(&self) -> Arc<Runtime> {
        Arc::clone(&self.runtime)
    }

    /// Disconnect only; any explicit daemon closes already queued can finish.
    /// Call off the UI thread to wait for shutdown. From a callback, requests
    /// shutdown without joining itself.
    pub fn close(&mut self) {
        if let Some(thread) = self.thread.take() {
            self.mailbox.stop();
            self.runtime.request_stop();
            if !self.runtime.on_worker() && thread.thread().id() != thread::current().id() {
                let _ = thread.join();
            }
        }
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        self.close();
    }
}

struct Shutdown<'a>(&'a Mailbox, &'a Runtime);

impl Drop for Shutdown<'_> {
    fn drop(&mut self) {
        self.0.stop();
        let _ = self.1.shutdown();
    }
}

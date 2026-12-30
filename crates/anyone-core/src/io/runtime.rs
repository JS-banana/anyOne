//! Public runtime operations and the worker's command mailbox.
use super::{Driver, kqueue::Queue};
use crate::{
    ffi::{ANYONE_MOUSE_MOTION, AnyoneMouseEvent, AnyoneOptionAsAlt},
    vt::{
        AnyoneFrame, AnyoneRenderCell, AnyoneRenderResult, AnyoneTerminalTheme, Atlas,
        Notification, ProgramStatus, SelectionError, Terminal,
        input::{KEY_RESERVATION, KeyEvent, PASTE_FRAMING},
        pointer::{MOUSE_RESERVATION, MouseMode, Scroll},
    },
};
use anyoned::protocol::{self, Exit, Size, Uuid};
use std::collections::{HashMap, VecDeque};
use std::ffi::{OsString, c_int};
use std::io;
use std::mem::{self, MaybeUninit};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::thread::{self, JoinHandle, ThreadId};
use std::time::Instant;

// Preallocate both mailbox batches; high-frequency motion alone cannot grow them.
pub(super) const MOTION_QUEUE_LIMIT: usize = 256;
pub(crate) const WRITE_LIMIT: usize = 8 * 1024 * 1024;
pub(crate) const PASTE_TEXT_LIMIT: usize = WRITE_LIMIT - PASTE_FRAMING;

// Darwin pthread/qos.h. libc does not declare this entry point.
const QOS_CLASS_UTILITY: u32 = 0x11;
unsafe extern "C" {
    fn pthread_set_qos_class_self_np(class: u32, relative_priority: c_int) -> c_int;
}

pub(crate) fn utility_qos() -> io::Result<()> {
    // SAFETY: set QoS for this thread only, with a valid priority.
    match unsafe { pthread_set_qos_class_self_np(QOS_CLASS_UTILITY, 0) } {
        0 => Ok(()),
        code => Err(io::Error::from_raw_os_error(code)),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Unknown,
    QueueFull,
    NotRunning,
    Stopped,
    WouldBlock,
    System,
    Unsafe,
    SelectionTooLarge,
    DaemonIncompatible,
    DaemonChanged,
    DaemonExecutableUnavailable,
    DaemonProcessUnavailable,
    DaemonStartup(String),
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct FindMatch {
    pub index: usize,
    pub total: usize,
    pub extent: Option<(u32, u16)>,
}

pub(crate) enum AttachFailure {
    UnknownSession,
    Connection(Error),
    Other(Error),
}

impl From<Error> for AttachFailure {
    fn from(error: Error) -> Self {
        Self::Other(error)
    }
}

impl From<AttachFailure> for Error {
    fn from(failure: AttachFailure) -> Self {
        match failure {
            AttachFailure::UnknownSession => Self::Unknown,
            AttachFailure::Connection(error) | AttachFailure::Other(error) => error,
        }
    }
}

#[derive(Debug)]
pub(crate) enum SpawnError {
    Runtime(Error),
    /// A compatible daemon replied that it did not start this session.
    Rejected(Error),
    /// A submitted spawn lost its reply; only List can confirm its effect.
    Uncertain,
}

impl From<Error> for SpawnError {
    fn from(error: Error) -> Self {
        Self::Runtime(error)
    }
}

pub(crate) struct Spawn {
    pub argv: Vec<OsString>,
    pub cwd: PathBuf,
    pub size: Size,
}

pub(crate) struct Spawned {
    pub id: u64,
    pub uuid: [u8; 36],
    pub pid: i32,
    pub at: Instant,
}

pub(super) struct ResolvedSpawn {
    pub uuid: Uuid,
    pub env: Vec<(OsString, OsString)>,
    pub option_as_alt: AnyoneOptionAsAlt,
}

#[derive(Clone, Default)]
#[cfg_attr(test, derive(Debug))]
pub struct Summary {
    pub status: Option<ProgramStatus>,
    pub has_user_input: bool,
    /// Some user input was rejected after initial acceptance. Never echoed or retried.
    pub input_rejected: bool,
    pub replay_baseline: bool,
    /// None for ordinary summaries and for replay of an already exited PTY.
    pub(crate) replay_truncated: Option<bool>,
    pub(crate) replay_saw_idle: bool,
    pub(crate) status_changes: Vec<StatusChange>,
    pub(crate) seen_program_status: bool,
    // Last live report per sender in this batch, independent of the
    // managed session's deduplicated lifecycle transitions.
    pub(crate) live_reports: Vec<(ProgramStatus, Instant)>,
    pub(crate) notifications: Vec<TerminalNotification>,
    pub title: String,
    // The title changed in this batch, not just a repeat of the cached OSC value.
    pub(crate) title_updated: bool,
    pub bells: u32,
    pub clipboard: Option<String>,
    pub exit: Option<Exit>,
    pub dropped_replies: u64,
    pub ignored_status: u64,
    pub dropped_clipboard: u64,
    pub callback_panicked: bool,
    pub io_error: bool,
}

#[derive(Clone)]
#[cfg_attr(test, derive(Debug))]
pub(crate) struct StatusChange {
    pub status: ProgramStatus,
    pub at: Instant,
    pub has_user_input: bool,
}

#[derive(Clone)]
#[cfg_attr(test, derive(Debug))]
pub(crate) struct TerminalNotification {
    pub at: Instant,
    pub has_user_input: bool,
    pub note: Notification,
}

pub enum Event<'a> {
    Dirty,
    MouseMode(MouseMode),
    Summary(&'a Summary),
    RuntimeFailed,
    DaemonIncompatible,
    Detached,
    Sessions(Result<&'a [protocol::Session], Error>),
}

pub(super) type Callback = dyn Fn(u64, Event<'_>) + Send;

pub(crate) enum RemoteEvent {
    DaemonConnected(Option<u64>, bool),
    DaemonUpdateAvailable(Option<u64>),
    DaemonReplacementPending(u64),
    DaemonRestartList(RestartList, Result<Vec<protocol::Session>, Error>),
    DaemonRestartReady(Result<Option<super::DaemonProcess>, Error>),
    Disconnected,
    ProcessEnded(Uuid),
    WatchFailed(Uuid),
    AttachResult(u64, Result<u64, AttachFailure>),
    CloseUnknown(Uuid, u64),
    ReplayReset(u64),
    ReplayProgress(u64, Instant),
    InputSubmitted(u64),
    ActivityDelivered(Instant),
}

pub(super) type RemoteCallback = dyn Fn(RemoteEvent) + Send;
pub(super) type Screen = Arc<Mutex<Terminal>>;

pub(super) struct Access {
    pub(super) screen: Screen,
    pub(super) writable: bool,
    pub(super) pending: usize,
    pub(super) last_program_report: Option<Instant>,
}

pub(super) struct Shared {
    pub(super) queue: Queue,
    pub(super) inbox: Mutex<Inbox>,
    pub(super) atlas: Mutex<Atlas>,
}

#[derive(Default)]
pub(super) struct Inbox {
    pub(super) commands: VecDeque<Command>,
    pub(super) sessions: HashMap<u64, Access>,
    pub(super) stopping: bool,
    #[cfg(test)]
    pub(super) restore_observer: Option<mpsc::Sender<RestoreQueued>>,
}

#[cfg(test)]
pub(super) struct RestoreQueued {
    pub(super) id: u64,
    pub(super) at: u64,
    pub(super) timer_woke: bool,
}

#[derive(Clone, Copy)]
pub(crate) enum RestartList {
    Before,
    After,
}

#[derive(Clone, Copy)]
pub(super) enum ListMode {
    Observe,
    BeforeRestart(u64),
    AfterRestart,
}

impl ListMode {
    pub(super) fn restart_stage(self) -> Option<RestartList> {
        match self {
            Self::Observe => None,
            Self::BeforeRestart(_) => Some(RestartList::Before),
            Self::AfterRestart => Some(RestartList::After),
        }
    }
}

pub(super) enum Command {
    Spawn(Spawn, Option<ResolvedSpawn>, SpawnReply),
    ListSessions(ListMode, Vec<Uuid>),
    ResolveExited(bool),
    RetireExited(Uuid),
    SuspendDaemon(u64),
    UnsuspendDaemon,
    Attach(Uuid, Size, AnyoneOptionAsAlt, AttachReply),
    CancelAttach(u64),
    ActivityWatermark,
    Replay(Vec<u8>, Size, mpsc::SyncSender<Result<u64, Error>>),
    Write(u64, Vec<u8>, bool),
    Input(u64, Input),
    Pointer(u64, Pointer, usize),
    SelectionBarrier(mpsc::SyncSender<()>),
    Theme(AnyoneTerminalTheme),
    Resize(u64, Size),
    Visible(u64, bool),
    Close(u64),
    CloseRemote(Uuid, Option<u64>),
    Release(u64),
    WatchExit(Uuid, libc::pid_t),
    #[cfg(test)]
    PanicForTest(mpsc::SyncSender<()>, mpsc::Receiver<()>),
}

impl Command {
    pub(super) fn discard_lagged_input(&self, id: u64) -> bool {
        match self {
            Self::Input(session, input) if *session == id => {
                if let Input::Paste(_, _, reply) = input {
                    let _ = reply.send(Err(Error::NotRunning));
                }
                true
            }
            Self::Write(session, ..) => *session == id,
            Self::Pointer(session, _, reserved) => *session == id && *reserved != 0,
            _ => false,
        }
    }
}

pub(super) enum AttachReply {
    Blocking(mpsc::SyncSender<Result<u64, Error>>),
    Workspace(u64),
}
pub(super) type SpawnReply = Box<dyn FnOnce(Result<Spawned, SpawnError>) + Send>;

pub(super) enum Pointer {
    Mouse(AnyoneMouseEvent),
    Scroll(Scroll),
    SelectAll,
}

pub(super) enum Input {
    Key(KeyEvent),
    Text(String),
    Focus(bool),
    Paste(String, bool, mpsc::SyncSender<Result<(), Error>>),
}

impl Input {
    pub(super) fn reserved(&self) -> usize {
        match self {
            Self::Key(_) => KEY_RESERVATION,
            Self::Text(text) => text.len(),
            Self::Focus(_) => 3,
            Self::Paste(text, ..) => text.len() + PASTE_FRAMING,
        }
    }
}

pub struct Runtime {
    pub(super) shared: Arc<Shared>,
    pub(super) id: ThreadId,
    pub(super) thread: Mutex<Option<JoinHandle<io::Result<()>>>>,
}

impl Runtime {
    #[cfg(test)]
    pub(crate) fn new(callback: Box<Callback>, executable: Option<PathBuf>) -> io::Result<Self> {
        Self::start(callback, executable, None)
    }

    pub(crate) fn start(
        callback: Box<Callback>,
        executable: Option<PathBuf>,
        home: Option<PathBuf>,
    ) -> io::Result<Self> {
        Self::start_with_remote(callback, executable, home, None)
    }

    pub(crate) fn start_with_remote(
        callback: Box<Callback>,
        executable: Option<PathBuf>,
        home: Option<PathBuf>,
        remote: Option<Box<RemoteCallback>>,
    ) -> io::Result<Self> {
        let shared = Arc::new(Shared {
            queue: Queue::new()?,
            inbox: Mutex::new(Inbox {
                commands: VecDeque::with_capacity(MOTION_QUEUE_LIMIT),
                ..Inbox::default()
            }),
            atlas: Mutex::default(),
        });
        let worker = Arc::clone(&shared);
        let (ready, started) = mpsc::sync_channel(1);
        let thread = thread::Builder::new()
            .name("anyone-io".into())
            .spawn(move || {
                if let Err(error) = utility_qos() {
                    let _ = ready.send(Err(error));
                    return Ok(());
                }
                let _ = ready.send(Ok(()));
                let result = match catch_unwind(AssertUnwindSafe(|| {
                    Driver::new(&worker, executable, home, remote).run(&*callback)
                })) {
                    Ok(result) => result,
                    Err(payload) => {
                        // Dropping a custom panic payload could panic again.
                        mem::forget(payload);
                        Err(io::Error::other("IO worker panicked"))
                    }
                };
                {
                    // Stop accepting work and disconnect synchronous callers,
                    // even if the worker panicked while holding the inbox lock.
                    let mut inbox = worker.inbox.lock().unwrap_or_else(PoisonError::into_inner);
                    inbox.stopping = true;
                    inbox.commands.clear();
                    inbox.sessions.clear();
                    worker.inbox.clear_poison();
                }
                // On startup failure no runtime was created. Otherwise report
                // the failure once, without retrying if the callback panics.
                if result.is_err()
                    && let Err(payload) =
                        catch_unwind(AssertUnwindSafe(|| callback(0, Event::RuntimeFailed)))
                {
                    mem::forget(payload);
                }
                result
            })?;
        match started.recv() {
            Ok(Ok(())) => Ok(Self {
                shared,
                id: thread.thread().id(),
                thread: Mutex::new(Some(thread)),
            }),
            Ok(Err(error)) => {
                let _ = thread.join();
                Err(error)
            }
            Err(_) => {
                let _ = thread.join();
                Err(io::Error::other("IO worker stopped"))
            }
        }
    }

    pub(crate) fn on_worker(&self) -> bool {
        thread::current().id() == self.id
    }

    pub(crate) fn spawn(&self, spec: Spawn) -> Result<Spawned, Error> {
        let (send, recv) = mpsc::sync_channel(1);
        self.queue_spawn(
            spec,
            None,
            Box::new(move |result| {
                let _ = send.send(result);
            }),
        )?;
        recv.recv()
            .map_err(|_| Error::Stopped)?
            .map_err(|error| match error {
                SpawnError::Uncertain => Error::System,
                SpawnError::Runtime(error) | SpawnError::Rejected(error) => error,
            })
    }

    #[cfg(test)]
    pub(crate) fn spawn_resolved(
        &self,
        uuid: Uuid,
        spec: crate::agents::LaunchSpec,
        size: Size,
        option_as_alt: AnyoneOptionAsAlt,
    ) -> Result<Spawned, SpawnError> {
        let (send, recv) = mpsc::sync_channel(1);
        self.spawn_workspace(uuid, spec, size, option_as_alt, move |result| {
            let _ = send.send(result);
        })?;
        recv.recv().map_err(|_| Error::Stopped)?
    }

    pub(crate) fn spawn_workspace(
        &self,
        uuid: Uuid,
        spec: crate::agents::LaunchSpec,
        size: Size,
        option_as_alt: AnyoneOptionAsAlt,
        reply: impl FnOnce(Result<Spawned, SpawnError>) + Send + 'static,
    ) -> Result<(), Error> {
        self.queue_spawn(
            Spawn {
                argv: spec.argv,
                cwd: spec.cwd,
                size,
            },
            Some(ResolvedSpawn {
                uuid,
                env: spec.env,
                option_as_alt,
            }),
            Box::new(reply),
        )
    }

    fn queue_spawn(
        &self,
        spec: Spawn,
        resolved: Option<ResolvedSpawn>,
        reply: SpawnReply,
    ) -> Result<(), Error> {
        if self.on_worker() {
            return Err(Error::WouldBlock);
        }
        if !spec.size.valid()
            || !spec.cwd.is_absolute()
            || !spec
                .argv
                .first()
                .is_some_and(|path| std::path::Path::new(path).is_absolute())
            || spec
                .argv
                .iter()
                .any(|arg| arg.as_encoded_bytes().contains(&0))
            || spec.cwd.as_os_str().as_encoded_bytes().contains(&0)
        {
            return Err(Error::Invalid);
        }
        self.submit(|inbox| {
            inbox
                .commands
                .push_back(Command::Spawn(spec, resolved, reply));
            Ok(())
        })
    }

    pub(crate) fn list_sessions(&self) -> Result<(), Error> {
        self.daemon_command(Command::ListSessions(ListMode::Observe, Vec::new()))
    }

    pub(crate) fn retire_exited(&self, uuid: Uuid) -> Result<(), Error> {
        self.daemon_command(Command::RetireExited(uuid))
    }

    pub(crate) fn resolve_exited(&self, commit: bool) -> Result<(), Error> {
        self.daemon_command(Command::ResolveExited(commit))
    }

    pub(crate) fn reserve_exited(&self, uuids: Vec<Uuid>) -> Result<(), Error> {
        self.daemon_command(Command::ListSessions(ListMode::Observe, uuids))
    }

    pub(crate) fn list_before_daemon_restart(&self, generation: u64) -> Result<(), Error> {
        self.daemon_command(Command::ListSessions(
            ListMode::BeforeRestart(generation),
            Vec::new(),
        ))
    }

    pub(crate) fn list_restarted_daemon(&self) -> Result<(), Error> {
        self.daemon_command(Command::ListSessions(ListMode::AfterRestart, Vec::new()))
    }

    pub(crate) fn suspend_daemon(&self, generation: u64) -> Result<(), Error> {
        self.daemon_command(Command::SuspendDaemon(generation))
    }

    pub(crate) fn unsuspend_daemon(&self) -> Result<(), Error> {
        self.daemon_command(Command::UnsuspendDaemon)
    }

    fn daemon_command(&self, command: Command) -> Result<(), Error> {
        self.submit(|inbox| {
            inbox.commands.push_back(command);
            Ok(())
        })
    }

    pub(crate) fn attach(&self, uuid: Uuid, size: Size) -> Result<u64, Error> {
        self.attach_with_option(uuid, size, AnyoneOptionAsAlt::default())
    }

    pub(crate) fn attach_with_option(
        &self,
        uuid: Uuid,
        size: Size,
        option: AnyoneOptionAsAlt,
    ) -> Result<u64, Error> {
        // SAFETY: pthread_main_np just inspects the calling thread on Darwin.
        if self.on_worker() || unsafe { libc::pthread_main_np() } != 0 {
            return Err(Error::WouldBlock);
        }
        if !size.valid() {
            return Err(Error::Invalid);
        }
        let (send, recv) = mpsc::sync_channel(1);
        self.submit(|inbox| {
            inbox.commands.push_back(Command::Attach(
                uuid,
                size,
                option,
                AttachReply::Blocking(send),
            ));
            Ok(())
        })?;
        recv.recv().map_err(|_| Error::Stopped)?
    }

    #[cfg(test)]
    pub(crate) fn io_barrier(&self) -> Result<(), Error> {
        let (ready, applied) = mpsc::sync_channel(1);
        self.submit(|inbox| {
            inbox.commands.push_back(Command::SelectionBarrier(ready));
            Ok(())
        })?;
        applied
            .recv_timeout(std::time::Duration::from_secs(5))
            .map_err(|_| Error::System)
    }

    pub(crate) fn request_activity_watermark(&self) {
        let _ = self.submit(|inbox| {
            inbox.commands.push_back(Command::ActivityWatermark);
            Ok(())
        });
    }

    pub(crate) fn attach_workspace(
        &self,
        uuid: Uuid,
        size: Size,
        option: AnyoneOptionAsAlt,
        ticket: u64,
    ) -> Result<(), Error> {
        if !size.valid() {
            return Err(Error::Invalid);
        }
        self.submit(|inbox| {
            inbox.commands.push_back(Command::Attach(
                uuid,
                size,
                option,
                AttachReply::Workspace(ticket),
            ));
            Ok(())
        })
    }

    pub(crate) fn cancel_attach(&self, ticket: u64) -> Result<(), Error> {
        self.submit(|inbox| {
            inbox.commands.push_back(Command::CancelAttach(ticket));
            Ok(())
        })
    }

    pub fn replay(&self, bytes: &[u8], size: Size) -> Result<u64, Error> {
        if self.on_worker() {
            return Err(Error::WouldBlock);
        }
        if !size.valid() {
            return Err(Error::Invalid);
        }
        let bytes = bytes.to_vec();
        let (send, recv) = mpsc::sync_channel(1);
        self.submit(|inbox| {
            inbox.commands.push_back(Command::Replay(bytes, size, send));
            Ok(())
        })?;
        recv.recv().map_err(|_| Error::Stopped)?
    }

    pub fn write(&self, id: u64, bytes: &[u8]) -> Result<(), Error> {
        if bytes.len() > WRITE_LIMIT {
            return Err(Error::QueueFull);
        }
        // Do not copy large writes under the mailbox lock shared by key input.
        let bytes = bytes.to_vec();
        self.submit_write(id, bytes.len(), Command::Write(id, bytes, true))
    }

    pub fn key(&self, id: u64, key: KeyEvent) -> Result<(), Error> {
        self.submit_input(id, Input::Key(key))
    }

    pub fn text(&self, id: u64, text: String) -> Result<(), Error> {
        self.submit_input(id, Input::Text(text))
    }

    pub fn focus(&self, id: u64, focused: bool) -> Result<(), Error> {
        self.submit_input(id, Input::Focus(focused))
    }

    pub fn mouse(&self, id: u64, mouse: AnyoneMouseEvent) -> Result<(), Error> {
        self.submit_pointer(id, Pointer::Mouse(mouse), MOUSE_RESERVATION)
    }

    pub fn scroll(&self, id: u64, scroll: Scroll) -> Result<(), Error> {
        let reserve = scroll.reserved();
        self.submit_pointer(id, Pointer::Scroll(scroll), reserve)
    }

    pub fn select_all(&self, id: u64) -> Result<(), Error> {
        self.submit_pointer(id, Pointer::SelectAll, 0)
    }

    fn submit_pointer(&self, id: u64, pointer: Pointer, reserve: usize) -> Result<(), Error> {
        self.submit(|inbox| {
            let access = inbox.sessions.get_mut(&id).ok_or(Error::Unknown)?;
            let reserve = if access.writable { reserve } else { 0 };
            let motion =
                matches!(&pointer, Pointer::Mouse(event) if event.action == ANYONE_MOUSE_MOTION);
            if (motion && inbox.commands.len() >= MOTION_QUEUE_LIMIT)
                || reserve > WRITE_LIMIT.saturating_sub(access.pending)
            {
                return Err(Error::QueueFull);
            }
            access.pending = access.pending.saturating_add(reserve);
            inbox
                .commands
                .push_back(Command::Pointer(id, pointer, reserve));
            Ok(())
        })
    }

    pub fn paste(&self, id: u64, text: String, allow_unsafe: bool) -> Result<(), Error> {
        if self.on_worker() {
            return Err(Error::WouldBlock);
        }
        let (send, recv) = mpsc::sync_channel(1);
        self.submit_input(id, Input::Paste(text, allow_unsafe, send))?;
        recv.recv().map_err(|_| Error::Stopped)?
    }

    fn submit_input(&self, id: u64, input: Input) -> Result<(), Error> {
        self.submit_write(id, input.reserved(), Command::Input(id, input))
    }

    fn submit_write(&self, id: u64, reserve: usize, cmd: Command) -> Result<(), Error> {
        self.submit(|inbox| {
            let access = inbox.sessions.get_mut(&id).ok_or(Error::Unknown)?;
            if !access.writable {
                return Err(Error::NotRunning);
            }
            if reserve > WRITE_LIMIT.saturating_sub(access.pending) {
                return Err(Error::QueueFull);
            }
            if reserve != 0 {
                access.pending = access.pending.saturating_add(reserve);
                inbox.commands.push_back(cmd);
            }
            Ok(())
        })
    }

    pub(crate) fn set_theme(&self, theme: AnyoneTerminalTheme) -> Result<(), Error> {
        if !theme.valid() {
            return Err(Error::Invalid);
        }
        self.submit(|inbox| {
            // Only coalesce adjacent changes. A queued spawn or replay must
            // already see the defaults in effect when it was requested.
            if let Some(Command::Theme(pending)) = inbox.commands.back_mut() {
                *pending = theme;
            } else {
                inbox.commands.push_back(Command::Theme(theme));
            }
            Ok(())
        })
    }

    pub fn resize(&self, id: u64, size: Size) -> Result<(), Error> {
        if !size.valid() {
            return Err(Error::Invalid);
        }
        self.control(id, Command::Resize(id, size))
    }

    pub fn visible(&self, id: u64, visible: bool) -> Result<(), Error> {
        self.control(id, Command::Visible(id, visible))
    }

    fn control(&self, id: u64, cmd: Command) -> Result<(), Error> {
        self.submit(|inbox| {
            if !inbox.sessions.contains_key(&id) {
                return Err(Error::Unknown);
            }
            inbox.commands.push_back(cmd);
            Ok(())
        })
    }

    pub(crate) fn close(&self, id: u64) -> Result<(), Error> {
        self.submit(|inbox| {
            inbox.sessions.remove(&id).ok_or(Error::Unknown)?;
            inbox.commands.push_back(Command::Close(id));
            Ok(())
        })
    }

    /// Close by persisted UUID without attaching or discarding final exit events.
    pub(crate) fn close_remote(&self, uuid: Uuid, ticket: Option<u64>) -> Result<(), Error> {
        self.submit(|inbox| {
            inbox.commands.push_back(Command::CloseRemote(uuid, ticket));
            Ok(())
        })
    }

    pub(crate) fn watch_exit(&self, uuid: Uuid, pid: libc::pid_t) -> Result<(), Error> {
        self.submit(|inbox| {
            inbox.commands.push_back(Command::WatchExit(uuid, pid));
            Ok(())
        })
    }

    /// Release a local handle without closing its process or ring.
    pub(crate) fn release(&self, id: u64) -> Result<(), Error> {
        self.submit(|inbox| {
            inbox.sessions.remove(&id).ok_or(Error::Unknown)?;
            inbox.commands.push_back(Command::Release(id));
            Ok(())
        })
    }

    pub(super) fn screen(&self, id: u64) -> Result<Screen, Error> {
        let inbox = self.shared.inbox.lock().unwrap();
        Ok(Arc::clone(
            &inbox.sessions.get(&id).ok_or(Error::Unknown)?.screen,
        ))
    }

    pub(crate) fn last_program_report(&self, id: u64) -> Option<Instant> {
        self.shared
            .inbox
            .lock()
            .unwrap()
            .sessions
            .get(&id)?
            .last_program_report
    }

    pub(crate) fn exit_screen_empty(&self, id: u64) -> Result<bool, Error> {
        Ok(self.screen(id)?.lock().unwrap().exit_screen_empty())
    }

    pub fn screen_text(&self, id: u64) -> Result<String, Error> {
        self.screen(id)?
            .lock()
            .unwrap()
            .screen_text()
            .ok_or(Error::System)
    }

    fn after_selection_commands(&self, id: u64) -> Result<Screen, Error> {
        if !self.on_worker() {
            // A copy immediately after ⌘A or a drag must see the earlier
            // mailbox commands. Only fence here; format on the caller, not IO.
            let (ready, applied) = mpsc::sync_channel(1);
            self.submit(|inbox| {
                if !inbox.sessions.contains_key(&id) {
                    return Err(Error::Unknown);
                }
                inbox.commands.push_back(Command::SelectionBarrier(ready));
                Ok(())
            })?;
            applied.recv().map_err(|_| Error::Stopped)?;
        }
        self.screen(id)
    }

    pub(crate) fn at_live_edge_without_selection(&self, id: u64) -> Result<bool, Error> {
        Ok(self
            .after_selection_commands(id)?
            .lock()
            .unwrap()
            .at_live_edge_without_selection())
    }

    pub(crate) fn scroll_to_bottom(&self, id: u64) -> Result<(), Error> {
        self.after_selection_commands(id)?
            .lock()
            .unwrap()
            .reset_input_view();
        Ok(())
    }

    pub(crate) fn find(
        &self,
        id: u64,
        needle: &str,
        action: u32,
        cancelled: impl Fn() -> bool,
    ) -> Result<FindMatch, Error> {
        let screen = self.after_selection_commands(id)?;
        {
            let mut terminal = screen.lock().unwrap();
            if cancelled() {
                return Err(Error::Stopped);
            }
            terminal
                .start_find(needle, action == crate::ffi::ANYONE_FIND_FIRST)
                .map_err(|()| Error::System)?;
        }
        if needle.is_empty() {
            return Ok(FindMatch::default());
        }
        loop {
            // No inbox lock and no IO-thread search. Allow input, output and
            // rendering to use the terminal between bounded engine steps.
            let mut terminal = screen.lock().unwrap();
            if cancelled() {
                return Err(Error::Stopped);
            }
            if terminal.find_step().map_err(|()| Error::System)? {
                if cancelled() {
                    return Err(Error::Stopped);
                }
                let (index, total) = terminal.finish_find(action).map_err(|()| Error::System)?;
                // Observe the viewport of that exact match before releasing the lock.
                return Ok(FindMatch {
                    index,
                    total,
                    extent: if index > 0 {
                        terminal.selection_extent()
                    } else {
                        None
                    },
                });
            }
        }
    }

    pub fn selection_text(&self, id: u64) -> Result<String, Error> {
        self.after_selection_commands(id)?
            .lock()
            .unwrap()
            .selection_text()
            .map_err(|error| match error {
                SelectionError::TooLarge => Error::SelectionTooLarge,
                SelectionError::Engine => Error::System,
            })
    }

    pub(crate) fn request_frame_copy(&self, id: u64) -> Result<(), Error> {
        self.screen(id)?.lock().unwrap().request_frame_copy();
        Ok(())
    }

    pub fn render_frame(
        &self,
        id: u64,
        cells: &mut [MaybeUninit<AnyoneRenderCell>],
        out: &mut AnyoneFrame,
    ) -> AnyoneRenderResult {
        let screen = self.screen(id);
        // No IO code takes the atlas lock. Never hold the mailbox lock while
        // flattening the snapshot, nor wait for the atlas holding the VT lock.
        let mut atlas = self.shared.atlas.lock().unwrap();
        let Ok(screen) = screen else {
            atlas.end_frame_borrow();
            return AnyoneRenderResult::AnyoneRenderUnknownSession;
        };
        screen.lock().unwrap().render_frame(&mut atlas, cells, out)
    }

    pub fn reset_glyphs(&self, cols: u16, rows: u16) -> u64 {
        self.shared.atlas.lock().unwrap().reset(cols, rows)
    }

    pub(super) fn submit(
        &self,
        f: impl FnOnce(&mut Inbox) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let mut inbox = self.shared.inbox.lock().map_err(|_| Error::Stopped)?;
        if inbox.stopping {
            return Err(Error::Stopped);
        }
        f(&mut inbox)?;
        // Trigger before unlocking so the IO thread can never miss a command.
        self.shared.queue.wake().map_err(|_| Error::System)
    }

    pub(crate) fn request_stop(&self) {
        let mut inbox = self
            .shared
            .inbox
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        inbox.stopping = true;
        inbox.sessions.clear();
        let _ = self.shared.queue.wake();
    }

    pub(crate) fn shutdown(&self) -> Result<(), Error> {
        if self.on_worker() {
            return Err(Error::WouldBlock);
        }
        let thread = self.thread.lock().unwrap().take();
        if let Some(thread) = thread {
            self.request_stop();
            thread
                .join()
                .map_err(|_| Error::System)?
                .map_err(|_| Error::System)?;
        }
        Ok(())
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}

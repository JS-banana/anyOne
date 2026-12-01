//! One utility-QoS event loop per runtime. The mailbox reserves write bytes
//! before accepting commands, including bytes not yet transferred to the PTY.
mod kqueue;

#[cfg(test)]
mod bench;
#[cfg(test)]
mod tests;

use crate::{
    env,
    ffi::{ANYONE_MOUSE_MOTION, AnyoneMouseEvent},
    pty::{CLOSE_GRACE, Closing, Exit, Pty, Size, SpawnCommand, SpawnError},
    vt::{
        AnyoneFrame, AnyoneRenderCell, AnyoneRenderResult, Atlas, Effects, HOLD_LIMIT,
        Notification, ProgramStatus, SelectionError, Terminal,
        input::{KEY_RESERVATION, KeyEncoder, KeyEvent, PASTE_FRAMING, PasteError},
        pointer::{MOUSE_RESERVATION, MouseMode, Scroll},
    },
};
use kqueue::{Queue, event};
use std::collections::{HashMap, VecDeque};
use std::ffi::{OsString, c_int};
use std::io;
use std::mem::{self, MaybeUninit};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::thread::{self, JoinHandle, ThreadId};
use std::time::{Duration, Instant};

const IO_BUDGET: usize = 64 * 1024;
// Preallocate both mailbox batches; high-frequency motion alone cannot grow them.
const MOTION_QUEUE_LIMIT: usize = 256;
pub(crate) const WRITE_LIMIT: usize = 8 * 1024 * 1024;
pub(crate) const PASTE_TEXT_LIMIT: usize = WRITE_LIMIT - PASTE_FRAMING;
const DIRTY_INTERVAL: Duration = Duration::from_millis(4);
const SUMMARY_INTERVAL: Duration = Duration::from_millis(250);
const REAP_RETRY: Duration = Duration::from_millis(1);

// Darwin pthread/qos.h. libc does not declare this entry point.
const QOS_CLASS_UTILITY: u32 = 0x11;
unsafe extern "C" {
    fn pthread_set_qos_class_self_np(class: u32, relative_priority: c_int) -> c_int;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Error {
    Invalid,
    Unknown,
    QueueFull,
    NotRunning,
    Stopped,
    WouldBlock,
    System,
    Unsafe,
    SelectionTooLarge,
}

pub(crate) struct Spawn {
    pub argv: Vec<OsString>,
    pub cwd: PathBuf,
    pub size: Size,
}

pub(crate) struct Spawned {
    pub id: u64,
    pub uuid: [u8; 36],
}

#[derive(Default)]
pub(crate) struct Summary {
    pub status: Option<ProgramStatus>,
    pub title: String,
    pub bells: u32,
    pub notification: Option<Notification>,
    pub clipboard: Option<String>,
    pub exit: Option<Exit>,
    pub dropped_replies: u64,
    pub ignored_status: u64,
    pub dropped_clipboard: u64,
    pub callback_panicked: bool,
    pub io_error: bool,
}

pub(crate) enum Event<'a> {
    Dirty,
    MouseMode(MouseMode),
    Summary(&'a Summary),
    RuntimeFailed,
}

type Callback = dyn Fn(u64, Event<'_>) + Send;
type Screen = Arc<Mutex<Terminal>>;

struct Access {
    screen: Screen,
    writable: bool,
    pending: usize,
}

struct Shared {
    queue: Queue,
    inbox: Mutex<Inbox>,
    atlas: Mutex<Atlas>,
}

#[derive(Default)]
struct Inbox {
    commands: VecDeque<Command>,
    sessions: HashMap<u64, Access>,
    // Session-scoped glyph borrows pin active screens. The atlas separately
    // guards only the latest glyph payload against asynchronous invalidation.
    render_borrows: HashMap<u64, Screen>,
    stopping: bool,
}

enum Command {
    Spawn(SpawnCommand, Size, mpsc::SyncSender<Result<Spawned, Error>>),
    Replay(Vec<u8>, Size, mpsc::SyncSender<Result<u64, Error>>),
    Write(u64, Vec<u8>),
    Input(u64, Input),
    Pointer(u64, Pointer, usize),
    SelectionBarrier(mpsc::SyncSender<()>),
    Resize(u64, Size),
    Visible(u64, bool),
    Close(u64),
    #[cfg(test)]
    PanicForTest(
        Pty,
        Box<Terminal>,
        mpsc::SyncSender<u64>,
        mpsc::Receiver<()>,
    ),
}

enum Pointer {
    Mouse(AnyoneMouseEvent),
    Scroll(Scroll),
    SelectAll,
}

enum Input {
    Key(KeyEvent),
    Text(String),
    Focus(bool),
    Paste(String, bool, mpsc::SyncSender<Result<(), Error>>),
}

impl Input {
    fn reserved(&self) -> usize {
        match self {
            Self::Key(_) => KEY_RESERVATION,
            Self::Text(text) => text.len(),
            Self::Focus(_) => 3,
            Self::Paste(text, ..) => text.len() + PASTE_FRAMING,
        }
    }
}

pub(crate) struct Runtime {
    shared: Arc<Shared>,
    id: ThreadId,
    thread: Mutex<Option<JoinHandle<io::Result<()>>>>,
}

impl Runtime {
    pub fn new(callback: Box<Callback>) -> io::Result<Self> {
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
                // SAFETY: set QoS for this thread only, with a valid priority.
                let code = unsafe { pthread_set_qos_class_self_np(QOS_CLASS_UTILITY, 0) };
                let _ = ready.send(code);
                let result = if code == 0 {
                    match catch_unwind(AssertUnwindSafe(|| Driver::new(&worker).run(&*callback))) {
                        Ok(result) => result,
                        Err(payload) => {
                            // Dropping a custom panic payload could panic again.
                            mem::forget(payload);
                            Err(io::Error::other("IO worker panicked"))
                        }
                    }
                } else {
                    Err(io::Error::from_raw_os_error(code))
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
                if code == 0
                    && result.is_err()
                    && let Err(payload) =
                        catch_unwind(AssertUnwindSafe(|| callback(0, Event::RuntimeFailed)))
                {
                    mem::forget(payload);
                }
                result
            })?;
        match started.recv() {
            Ok(0) => Ok(Self {
                shared,
                id: thread.thread().id(),
                thread: Mutex::new(Some(thread)),
            }),
            code => {
                let _ = thread.join();
                Err(code.map_or_else(
                    |_| io::Error::other("IO worker stopped"),
                    io::Error::from_raw_os_error,
                ))
            }
        }
    }

    fn on_worker(&self) -> bool {
        thread::current().id() == self.id
    }

    pub fn spawn(&self, spec: Spawn) -> Result<Spawned, Error> {
        if self.on_worker() {
            return Err(Error::WouldBlock);
        }
        if !spec.size.valid() {
            return Err(Error::Invalid);
        }
        let command = SpawnCommand::prepare(&spec.argv, &spec.cwd).ok_or(Error::Invalid)?;
        let (send, recv) = mpsc::sync_channel(1);
        self.submit(|inbox| {
            inbox
                .commands
                .push_back(Command::Spawn(command, spec.size, send));
            Ok(())
        })?;
        recv.recv().map_err(|_| Error::Stopped)?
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
        self.submit_write(id, bytes.len(), Command::Write(id, bytes))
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
                || reserve > WRITE_LIMIT - access.pending
            {
                return Err(Error::QueueFull);
            }
            access.pending += reserve;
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
            if reserve > WRITE_LIMIT - access.pending {
                return Err(Error::QueueFull);
            }
            if reserve != 0 {
                access.pending += reserve;
                inbox.commands.push_back(cmd);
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

    pub fn close(&self, id: u64) -> Result<(), Error> {
        self.submit(|inbox| {
            inbox.render_borrows.remove(&id);
            inbox.sessions.remove(&id).ok_or(Error::Unknown)?;
            inbox.commands.push_back(Command::Close(id));
            Ok(())
        })
    }

    fn screen(&self, id: u64) -> Result<Screen, Error> {
        let inbox = self.shared.inbox.lock().unwrap();
        Ok(Arc::clone(
            &inbox.sessions.get(&id).ok_or(Error::Unknown)?.screen,
        ))
    }

    pub fn screen_text(&self, id: u64) -> Result<String, Error> {
        self.screen(id)?
            .lock()
            .unwrap()
            .screen_text()
            .ok_or(Error::System)
    }

    pub fn selection_text(&self, id: u64) -> Result<String, Error> {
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
        self.screen(id)?
            .lock()
            .unwrap()
            .selection_text()
            .map_err(|error| match error {
                SelectionError::TooLarge => Error::SelectionTooLarge,
                SelectionError::Engine => Error::System,
            })
    }

    pub fn render_frame(
        &self,
        id: u64,
        cells: &mut [MaybeUninit<AnyoneRenderCell>],
        out: &mut AnyoneFrame,
    ) -> AnyoneRenderResult {
        let screen = {
            let mut inbox = self.shared.inbox.lock().unwrap();
            inbox.render_borrows.remove(&id);
            let Some(access) = inbox.sessions.get(&id) else {
                return AnyoneRenderResult::AnyoneRenderUnknownSession;
            };
            Arc::clone(&access.screen)
        };
        // No IO code takes the atlas lock. Never hold the mailbox lock while
        // flattening the snapshot, nor wait for the atlas holding the VT lock.
        let result = {
            let mut atlas = self.shared.atlas.lock().unwrap();
            screen.lock().unwrap().render_frame(&mut atlas, cells, out)
        };
        if out.missing_count != 0 {
            let mut inbox = self.shared.inbox.lock().unwrap();
            if !inbox.stopping && inbox.sessions.contains_key(&id) {
                inbox.render_borrows.insert(id, screen);
            }
        }
        result
    }

    pub fn reset_glyphs(&self, cols: u16, rows: u16) -> u64 {
        self.shared.atlas.lock().unwrap().reset(cols, rows)
    }

    fn submit(&self, f: impl FnOnce(&mut Inbox) -> Result<(), Error>) -> Result<(), Error> {
        let mut inbox = self.shared.inbox.lock().map_err(|_| Error::Stopped)?;
        if inbox.stopping {
            return Err(Error::Stopped);
        }
        f(&mut inbox)?;
        // Trigger before unlocking so the IO thread can never miss a command.
        self.shared.queue.wake().map_err(|_| Error::System)
    }

    pub fn shutdown(&self) -> Result<(), Error> {
        if self.on_worker() {
            return Err(Error::WouldBlock);
        }
        let thread = self.thread.lock().unwrap().take();
        if let Some(thread) = thread {
            {
                let mut inbox = self
                    .shared
                    .inbox
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                inbox.stopping = true;
                inbox.sessions.clear();
                let _ = self.shared.queue.wake();
            }
            let joined = thread.join();
            self.shared.inbox.lock().unwrap().render_borrows.clear();
            joined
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

struct Replay {
    bytes: Vec<u8>,
    offset: usize,
}

struct Session {
    pty: Option<Pty>,
    replay: Option<Replay>,
    screen: Screen,
    writes: VecDeque<Vec<u8>>,
    write_offset: usize,
    write_enabled: bool,
    write_closed: bool,
    eof: bool,
    read_in_batch: bool,
    read_drained: bool,
    root_exit: RootExit,
    closing: Option<Closing>,
    close_due: Option<Instant>,
    visible: bool,
    mouse_mode: MouseMode,
    published_mouse_mode: MouseMode,
    dirty_due: Option<Instant>,
    last_dirty: Option<Instant>,
    engine_hold: Option<Instant>,
    hold_due: Option<Instant>,
    summary: Summary,
    last_summary: Option<Instant>,
    summary_pending: bool,
    final_sent: bool,
}

enum RootExit {
    Running,
    ReapAfter { due: Instant, delay: Duration },
    Exited(Exit),
}

impl Session {
    fn new(pty: Option<Pty>, screen: Screen) -> Self {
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

    fn dirty(&mut self, due: Instant, immediate: bool) {
        if self.visible
            && self.hold_due.is_none()
            && self.closing.is_none()
            && (immediate || self.dirty_due.is_none_or(|pending| due < pending))
        {
            self.dirty_due = Some(due);
        }
    }

    fn visual_change(&mut self, now: Instant) {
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

    fn effects(&mut self, effects: Effects, now: Instant, output: bool) {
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
    fn encoded_write(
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

    fn queue_write(&mut self, shared: &Shared, id: u64, bytes: Vec<u8>) -> Result<(), Error> {
        if !bytes.is_empty() {
            self.writes.push_back(bytes);
            if self.watch_writes(&shared.queue, id).is_err() {
                self.fail(shared, id);
                return Err(Error::System);
            }
        }
        Ok(())
    }

    fn watch_writes(&mut self, queue: &Queue, id: u64) -> io::Result<()> {
        let enable = !self.writes.is_empty();
        if self.write_enabled != enable {
            if let Some(fd) = self.pty.as_ref().and_then(Pty::master) {
                queue.change(event(
                    fd as usize,
                    libc::EVFILT_WRITE,
                    if enable {
                        libc::EV_ADD
                    } else {
                        libc::EV_DELETE
                    },
                    0,
                    0,
                    id,
                ))?;
            }
            self.write_enabled = enable;
        }
        Ok(())
    }

    fn read(&mut self, shared: &Shared, id: u64, buf: &mut [u8]) -> io::Result<()> {
        let Some(pty) = self.pty.as_ref().filter(|_| !self.eof) else {
            return Ok(());
        };
        let Some(fd) = pty.master() else {
            return Ok(());
        };
        self.read_drained = false;
        let mut total = 0;
        let outcome = loop {
            if total == buf.len() {
                break Ok(());
            }
            let remaining = &mut buf[total..];
            // SAFETY: live nonblocking master; only the initialized prefix is fed to VT.
            let n = unsafe { libc::read(fd, remaining.as_mut_ptr().cast(), remaining.len()) };
            if n > 0 {
                total += n as usize;
                continue;
            }
            if n < 0 {
                let error = io::Error::last_os_error();
                match error.kind() {
                    io::ErrorKind::Interrupted => continue,
                    io::ErrorKind::WouldBlock => {
                        self.read_drained = true;
                        break Ok(());
                    }
                    _ if error.raw_os_error() == Some(libc::EIO) => (), // PTY hangup
                    _ => break Err(error),
                }
            }
            self.eof = true;
            break Ok(());
        };
        if total != 0 {
            let effects = self.feed(&buf[..total]);
            self.apply_effects(shared, id, effects, true);
        }
        outcome?;
        if self.eof {
            shared.queue.change(event(
                fd as usize,
                libc::EVFILT_READ,
                libc::EV_DELETE,
                0,
                0,
                id,
            ))?;
            self.end_writes(shared, id);
            self.watch_writes(&shared.queue, id)?;
            self.pty.as_mut().unwrap().signal_group(0);
            if self.closing.is_some() {
                self.close_due = Some(Instant::now());
            }
        }
        Ok(())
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

    fn flush(&mut self, shared: &Shared, id: u64) -> io::Result<()> {
        let Some(fd) = self.pty.as_ref().and_then(Pty::master) else {
            return Ok(());
        };
        let mut budget = IO_BUDGET;
        while let Some(chunk) = self.writes.front().filter(|_| budget > 0) {
            let tail = &chunk[self.write_offset..];
            // SAFETY: tail is live and the master is nonblocking.
            let n = unsafe { libc::write(fd, tail.as_ptr().cast(), tail.len().min(budget)) };
            if n <= 0 {
                let error = io::Error::last_os_error();
                match (n, error.kind()) {
                    (-1, io::ErrorKind::Interrupted) => continue,
                    (-1, io::ErrorKind::WouldBlock) | (0, _) => break,
                    _ if error.raw_os_error() == Some(libc::EIO) => {
                        self.end_writes(shared, id);
                        break;
                    }
                    _ => return Err(error),
                }
            }
            let n = n as usize;
            budget -= n;
            self.write_offset += n;
            if self.write_offset == chunk.len() {
                self.writes.pop_front();
                self.write_offset = 0;
            }
        }
        if !self.write_closed
            && let Some(access) = shared.inbox.lock().unwrap().sessions.get_mut(&id)
        {
            access.pending -= IO_BUDGET - budget;
        }
        self.watch_writes(&shared.queue, id)
    }

    fn resize(&mut self, shared: &Shared, id: u64, size: Size) -> io::Result<()> {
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

    fn start_close(&mut self, shared: &Shared, id: u64) {
        if self.closing.is_none() {
            let now = Instant::now();
            let Some(pty) = self.pty.as_mut() else {
                return;
            };
            self.closing = Some(Closing::start(pty, now, CLOSE_GRACE));
            self.close_due = Some(now);
            self.dirty_due = None;
            self.hold_due = None;
            self.end_writes(shared, id);
        }
    }

    fn begin_close(&mut self, shared: &Shared, id: u64) {
        self.start_close(shared, id);
        if self.watch_writes(&shared.queue, id).is_err() {
            self.fail(shared, id);
        }
    }

    fn fail(&mut self, shared: &Shared, id: u64) {
        if self.summary.io_error {
            return;
        }
        self.summary.io_error = true;
        // If a retained transport fails after natural exit, allow one last
        // diagnostic summary, still obeying the summary rate limit.
        self.final_sent = false;
        self.summary_pending |= self.summary.exit.is_some();
        {
            let mut inbox = shared.inbox.lock().unwrap();
            inbox.sessions.remove(&id);
            inbox.render_borrows.remove(&id);
        }
        self.start_close(shared, id);
        // Do not depend on a failed fd/watch for cleanup. Dropping the master
        // removes its filters; the PROC watch (or timed reap) stays active.
        if let Some(pty) = &mut self.pty {
            pty.close_master();
        }
        self.eof = true;
        self.write_enabled = false;
    }

    fn try_reap(&mut self, now: Instant) {
        if matches!(self.root_exit, RootExit::Exited(_)) {
            return;
        }
        let Some(pty) = &mut self.pty else {
            return;
        };
        if let Some(exit) = pty.reap() {
            self.root_exit = RootExit::Exited(exit);
            self.read_drained = false;
            if self.closing.is_some() {
                self.close_due = Some(now);
            }
        } else {
            // NOTE_EXIT may precede the waitable state. A failed PROC watch
            // also uses this fallback, with backoff while closing the group.
            let delay = match self.root_exit {
                RootExit::ReapAfter { delay, .. } => (delay * 2).min(Duration::from_millis(100)),
                _ => REAP_RETRY,
            };
            self.root_exit = RootExit::ReapAfter {
                due: now + delay,
                delay,
            };
        }
    }

    fn needs_drain(&self) -> bool {
        !self.eof
            && !self.read_drained
            && matches!(self.root_exit, RootExit::Exited(_))
            && (self.summary.exit.is_none() || (self.closing.is_some() && self.close_due.is_none()))
    }

    fn service(&mut self, shared: &Shared, id: u64, input: &mut [u8], now: Instant) {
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

    fn tick(&mut self, id: u64, callback: &Callback, now: Instant) -> (bool, Option<Instant>) {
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

struct Driver<'a> {
    shared: &'a Shared,
    sessions: HashMap<u64, Session>,
    next_id: u64,
    keys: Option<KeyEncoder>,
}

impl<'a> Driver<'a> {
    fn new(shared: &'a Shared) -> Self {
        Self {
            shared,
            sessions: HashMap::new(),
            next_id: 1,
            keys: KeyEncoder::new(),
        }
    }

    fn allocate_id(&mut self) -> Result<u64, Error> {
        let id = self.next_id;
        self.next_id = id.checked_add(1).ok_or(Error::System)?;
        Ok(id)
    }

    fn terminal(size: Size) -> Result<Terminal, Error> {
        let mut screen = Terminal::new(size.cols, size.rows).ok_or(Error::System)?;
        screen
            .resize(size.cols, size.rows, size.cell_w.into(), size.cell_h.into())
            .then_some(screen)
            .ok_or(Error::System)
    }

    fn spawn(&mut self, command: SpawnCommand, size: Size) -> Result<Spawned, Error> {
        let id = self.allocate_id()?;
        let uuid = uuid()?;
        let vars = env::launch_environment(std::str::from_utf8(&uuid).unwrap());
        let screen = Self::terminal(size)?;
        let pty = Pty::spawn(command, size, &vars).map_err(|error| match error {
            SpawnError::Invalid => Error::Invalid,
            SpawnError::System => Error::System,
        })?;
        self.attach(id, pty, screen)?;
        Ok(Spawned { id, uuid })
    }

    fn attach(&mut self, id: u64, pty: Pty, terminal: Terminal) -> Result<(), Error> {
        let fd = pty.master().unwrap();
        let pid = pty.pid();
        let screen = Arc::new(Mutex::new(terminal));
        let mut session = Session::new(Some(pty), screen);
        let queue = &self.shared.queue;
        // Publish only after registration succeeds. On failure, Pty::drop
        // kills and reaps the child and closing the fd removes its READ watch.
        queue
            .change(event(
                fd as usize,
                libc::EVFILT_READ,
                libc::EV_ADD,
                0,
                0,
                id,
            ))
            .map_err(|_| Error::System)?;
        if let Err(error) = queue.change(event(
            pid as usize,
            libc::EVFILT_PROC,
            libc::EV_ADD | libc::EV_ONESHOT,
            libc::NOTE_EXIT,
            0,
            id,
        )) {
            if error.raw_os_error() != Some(libc::ESRCH) {
                return Err(Error::System);
            }
            // A short-lived command may have already exited.
            session.try_reap(Instant::now());
        }
        self.register(id, session);
        Ok(())
    }

    fn replay(&mut self, bytes: Vec<u8>, size: Size) -> Result<u64, Error> {
        let id = self.allocate_id()?;
        let screen = Arc::new(Mutex::new(Self::terminal(size)?));
        let mut session = Session::new(None, screen);
        session.replay = Some(Replay { bytes, offset: 0 });
        self.register(id, session);
        Ok(id)
    }

    fn register(&mut self, id: u64, session: Session) {
        self.shared.inbox.lock().unwrap().sessions.insert(
            id,
            Access {
                screen: Arc::clone(&session.screen),
                writable: !session.write_closed,
                pending: 0,
            },
        );
        self.sessions.insert(id, session);
    }

    fn run(&mut self, callback: &Callback) -> io::Result<()> {
        let mut input = [0; IO_BUDGET];
        let mut events = [MaybeUninit::uninit(); 64];
        let mut armed = None;
        let mut commands = VecDeque::with_capacity(MOTION_QUEUE_LIMIT);
        loop {
            let stopping = {
                let mut inbox = self.shared.inbox.lock().unwrap();
                mem::swap(&mut inbox.commands, &mut commands);
                inbox.stopping
            };
            for cmd in commands.drain(..) {
                self.command(cmd, stopping);
            }
            if stopping {
                self.sessions.retain(|_, s| s.pty.is_some());
                for (&id, s) in &mut self.sessions {
                    s.begin_close(self.shared, id);
                }
            }
            let mut next = None;
            let mut has_dirty_deadline = false;
            let mut drain_pending = false;
            self.sessions.retain(|&id, s| {
                if s.pty.is_none() && s.summary.io_error {
                    return false;
                }
                s.service(self.shared, id, &mut input, Instant::now());
                let (remove, deadline) = s.tick(id, callback, Instant::now());
                next = next.into_iter().chain(deadline).min();
                has_dirty_deadline |= !remove && s.dirty_due.is_some();
                drain_pending |= !remove && (s.needs_drain() || s.replay.is_some());
                !remove
            });
            if stopping && self.sessions.is_empty() {
                return Ok(());
            }
            // Darwin's normal utility-QoS timer coalescing can turn a 4 ms
            // visible echo wake into tens of ms. Keep the existing coalescing
            // for other work when no visible render deadline is pending.
            let next = next.map(|due| (due, has_dirty_deadline));
            if armed != next {
                self.shared.queue.timer(next)?;
                armed = next;
            }
            // Worker-generated replies use the same mailbox without waking
            // this thread. If it has local work, collect other readiness
            // nonblocking before the next round; idle waits still block.
            let has_local_work =
                drain_pending || !self.shared.inbox.lock().unwrap().commands.is_empty();
            for ev in self.shared.queue.wait(&mut events, has_local_work)? {
                if ev.filter == libc::EVFILT_TIMER {
                    armed = None;
                    continue;
                }
                let id = ev.udata.addr() as u64;
                let Some(s) = self.sessions.get_mut(&id) else {
                    continue;
                };
                if ev.flags & libc::EV_ERROR != 0 {
                    if ev.filter == libc::EVFILT_PROC {
                        s.try_reap(Instant::now());
                    }
                    s.fail(self.shared, id);
                    continue;
                }
                match ev.filter {
                    libc::EVFILT_READ if !s.read_in_batch => {
                        s.read_in_batch = true;
                        if s.read(self.shared, id, &mut input).is_err() {
                            s.fail(self.shared, id);
                        }
                    }
                    libc::EVFILT_WRITE => {
                        if s.flush(self.shared, id).is_err() {
                            s.fail(self.shared, id);
                        }
                    }
                    libc::EVFILT_PROC => s.try_reap(Instant::now()),
                    _ => (),
                }
            }
        }
    }

    fn input(&mut self, id: u64, input: Input, stopping: bool) {
        let reserved = input.reserved();
        let session = if stopping {
            Err(Error::Stopped)
        } else {
            self.sessions
                .get_mut(&id)
                .ok_or(Error::Unknown)
                .and_then(|s| {
                    if s.write_closed {
                        Err(Error::NotRunning)
                    } else {
                        Ok(s)
                    }
                })
        };
        if let Input::Paste(text, allow_unsafe, reply) = input {
            let result = session.and_then(|s| {
                let (bytes, changed) = {
                    let mut terminal = s.screen.lock().unwrap();
                    let bytes = terminal
                        .paste(text.as_bytes(), allow_unsafe)
                        .map_err(|err| match err {
                            PasteError::Unsafe => Error::Unsafe,
                            PasteError::Engine => Error::System,
                        });
                    let changed = bytes.as_ref().is_ok_and(|bytes| !bytes.is_empty())
                        && terminal.reset_input_view();
                    (bytes, changed)
                };
                if changed {
                    s.visual_change(Instant::now());
                }
                s.encoded_write(self.shared, id, reserved, bytes)
            });
            let _ = reply.send(result);
        } else if let Ok(s) = session {
            let (bytes, changed) = {
                let mut terminal = s.screen.lock().unwrap();
                let changed = matches!(&input, Input::Text(_))
                    || matches!(&input, Input::Key(key) if key.resets_view());
                let changed = changed && terminal.reset_input_view();
                let bytes = match input {
                    Input::Key(key) => self
                        .keys
                        .as_mut()
                        .and_then(|encoder| encoder.key(&terminal, &key)),
                    Input::Text(text) => Some(
                        self.keys
                            .as_mut()
                            .and_then(|encoder| encoder.text(&terminal, text.as_bytes()))
                            .filter(|bytes| !bytes.is_empty())
                            .unwrap_or_else(|| text.into_bytes()),
                    ),
                    Input::Focus(focused) => terminal.focus(focused),
                    Input::Paste(..) => unreachable!(),
                };
                (bytes, changed)
            };
            if changed {
                s.visual_change(Instant::now());
            }
            let _ = s.encoded_write(self.shared, id, reserved, bytes.ok_or(Error::System));
        }
    }

    fn pointer(&mut self, id: u64, pointer: Pointer, reserved: usize) {
        let Some(s) = self.sessions.get_mut(&id) else {
            return;
        };
        if s.closing.is_some() {
            return;
        }
        let writable = !s.write_closed;
        let (bytes, changed) = {
            let mut terminal = s.screen.lock().unwrap();
            match pointer {
                Pointer::Mouse(mouse) => terminal.mouse(mouse, writable),
                Pointer::Scroll(scroll) => terminal.scroll(scroll, writable),
                Pointer::SelectAll => (Vec::new(), terminal.select_all()),
            }
        };
        if changed {
            s.visual_change(Instant::now());
        }
        // EOF resets pending reservations. Local selection still works on
        // replay and retained screens after the child exits.
        if writable {
            let _ = s.encoded_write(self.shared, id, reserved, Ok(bytes));
        }
    }

    fn command(&mut self, cmd: Command, stopping: bool) {
        match cmd {
            Command::Spawn(command, size, reply) => {
                let _ = reply.send(if stopping {
                    Err(Error::Stopped)
                } else {
                    self.spawn(command, size)
                });
            }
            Command::Replay(bytes, size, reply) => {
                let _ = reply.send(if stopping {
                    Err(Error::Stopped)
                } else {
                    self.replay(bytes, size)
                });
            }
            Command::Write(id, bytes) => {
                if let Some(s) = self.sessions.get_mut(&id).filter(|s| !s.write_closed) {
                    let _ = s.queue_write(self.shared, id, bytes);
                }
            }
            Command::Input(id, input) => self.input(id, input, stopping),
            Command::Pointer(id, pointer, reserved) => {
                if !stopping {
                    self.pointer(id, pointer, reserved);
                }
            }
            Command::SelectionBarrier(ready) => {
                if !stopping {
                    let _ = ready.send(());
                }
            }
            Command::Resize(id, size) => {
                if let Some(s) = self.sessions.get_mut(&id)
                    && s.resize(self.shared, id, size).is_err()
                {
                    s.fail(self.shared, id);
                }
            }
            Command::Visible(id, visible) => {
                if let Some(s) = self.sessions.get_mut(&id)
                    && s.visible != visible
                {
                    s.visible = visible;
                    if visible {
                        s.dirty(Instant::now(), true);
                    } else {
                        s.dirty_due = None;
                    }
                }
            }
            #[cfg(test)]
            Command::PanicForTest(child, terminal, attached, resume) => {
                let id = self.allocate_id().unwrap();
                self.attach(id, child, *terminal).unwrap();
                attached.send(id).unwrap();
                resume.recv_timeout(Duration::from_secs(5)).unwrap();
                let _inbox = self.shared.inbox.lock().unwrap();
                panic!("injected IO worker panic");
            }
            Command::Close(id) => {
                if let Some(s) = self.sessions.get_mut(&id) {
                    if s.pty.is_some() {
                        s.begin_close(self.shared, id);
                    } else {
                        self.sessions.remove(&id);
                    }
                }
            }
        }
    }
}

fn uuid() -> Result<[u8; 36], Error> {
    let mut random = [0u8; 16];
    // SAFETY: getentropy initializes the given writable 16-byte buffer.
    if unsafe { libc::getentropy(random.as_mut_ptr().cast(), random.len()) } != 0 {
        return Err(Error::System);
    }
    random[6] = (random[6] & 0x0f) | 0x40;
    random[8] = (random[8] & 0x3f) | 0x80;
    let mut text = [b'-'; 36];
    let hex = b"0123456789abcdef";
    let mut byte = 0;
    for (i, ch) in text.iter_mut().enumerate() {
        if matches!(i, 8 | 13 | 18 | 23) {
            continue;
        }
        let value = random[byte / 2];
        *ch = hex[usize::from(if byte % 2 == 0 {
            value >> 4
        } else {
            value & 0x0f
        })];
        byte += 1;
    }
    Ok(text)
}

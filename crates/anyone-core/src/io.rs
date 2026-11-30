//! One utility-QoS event loop per runtime. The mailbox reserves write bytes
//! before accepting commands, including bytes not yet transferred to the PTY.
mod kqueue;

#[cfg(test)]
mod bench;

use crate::{
    env,
    pty::{CLOSE_GRACE, Closing, Exit, Pty, Size},
    vt::{Effects, Notification, ProgramStatus, Terminal},
};
use kqueue::{Queue, event};
use std::collections::{HashMap, VecDeque};
use std::ffi::{OsString, c_int};
use std::io;
use std::mem::{self, MaybeUninit};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle, ThreadId};
use std::time::{Duration, Instant};

const IO_BUDGET: usize = 64 * 1024;
const WRITE_LIMIT: usize = 8 * 1024 * 1024;
const DIRTY_DELAY: Duration = Duration::from_millis(4);
const SUMMARY_INTERVAL: Duration = Duration::from_millis(250);
const HOLD_LIMIT: Duration = Duration::from_secs(1);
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
}

pub(crate) enum Event<'a> {
    Dirty,
    Summary(&'a Summary),
}

type Callback = Box<dyn Fn(u64, Event<'_>) + Send>;
type Screen = Arc<Mutex<Terminal>>;

struct Access {
    screen: Screen,
    writable: bool,
    pending: usize,
}

struct Shared {
    queue: Queue,
    inbox: Mutex<Inbox>,
}

#[derive(Default)]
struct Inbox {
    commands: VecDeque<Command>,
    sessions: HashMap<u64, Access>,
    stopping: bool,
}

enum Command {
    Spawn(Spawn, mpsc::SyncSender<Result<Spawned, Error>>),
    Write(u64, Vec<u8>),
    Resize(u64, Size),
    Visible(u64, bool),
    Close(u64),
}

pub(crate) struct Runtime {
    shared: Arc<Shared>,
    id: ThreadId,
    thread: Mutex<Option<JoinHandle<io::Result<()>>>>,
}

impl Runtime {
    pub fn new(callback: Callback) -> io::Result<Self> {
        let shared = Arc::new(Shared {
            queue: Queue::new()?,
            inbox: Mutex::default(),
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
                    Driver::new(&worker, callback).run()
                } else {
                    Err(io::Error::from_raw_os_error(code))
                };
                // Also disconnect any pending spawn if the kqueue loop failed.
                let mut inbox = worker.inbox.lock().unwrap();
                inbox.stopping = true;
                inbox.commands.clear();
                inbox.sessions.clear();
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
        let (send, recv) = mpsc::sync_channel(1);
        self.submit(|inbox| {
            inbox.commands.push_back(Command::Spawn(spec, send));
            Ok(())
        })?;
        recv.recv().map_err(|_| Error::Stopped)?
    }

    pub fn write(&self, id: u64, bytes: &[u8]) -> Result<(), Error> {
        self.submit(|inbox| {
            let access = inbox.sessions.get_mut(&id).ok_or(Error::Unknown)?;
            if !access.writable {
                return Err(Error::NotRunning);
            }
            if bytes.len() > WRITE_LIMIT - access.pending {
                return Err(Error::QueueFull);
            }
            if !bytes.is_empty() {
                access.pending += bytes.len();
                inbox.commands.push_back(Command::Write(id, bytes.to_vec()));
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
            inbox.sessions.remove(&id).ok_or(Error::Unknown)?;
            inbox.commands.push_back(Command::Close(id));
            Ok(())
        })
    }

    pub fn screen_text(&self, id: u64) -> Result<String, Error> {
        let screen = Arc::clone(
            &self
                .shared
                .inbox
                .lock()
                .unwrap()
                .sessions
                .get(&id)
                .ok_or(Error::Unknown)?
                .screen,
        );
        screen.lock().unwrap().screen_text().ok_or(Error::System)
    }

    fn submit(&self, f: impl FnOnce(&mut Inbox) -> Result<(), Error>) -> Result<(), Error> {
        let mut inbox = self.shared.inbox.lock().unwrap();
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
                let mut inbox = self.shared.inbox.lock().unwrap();
                inbox.stopping = true;
                inbox.sessions.clear();
                let _ = self.shared.queue.wake();
            }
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

struct Session {
    pty: Pty,
    screen: Screen,
    writes: VecDeque<Vec<u8>>,
    write_offset: usize,
    write_enabled: bool,
    write_closed: bool,
    eof: bool,
    root_exit: RootExit,
    closing: Option<Closing>,
    close_due: Option<Instant>,
    visible: bool,
    dirty_due: Option<Instant>,
    engine_held: bool,
    hold_due: Option<Instant>,
    summary: Summary,
    last_summary: Option<Instant>,
    summary_pending: bool,
    final_sent: bool,
}

enum RootExit {
    Running,
    ReapAfter(Instant),
    Exited(Exit),
}

impl Session {
    fn new(pty: Pty, screen: Screen) -> Self {
        Self {
            pty,
            screen,
            writes: VecDeque::new(),
            write_offset: 0,
            write_enabled: false,
            write_closed: false,
            eof: false,
            root_exit: RootExit::Running,
            closing: None,
            close_due: None,
            visible: false,
            dirty_due: None,
            engine_held: false,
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
            && (immediate || self.dirty_due.is_none())
        {
            self.dirty_due = Some(due);
        }
    }

    fn effects(&mut self, effects: Effects, now: Instant, updated: bool) {
        if effects.held && (!self.engine_held || effects.hold_ended) {
            self.hold_due = Some(now + HOLD_LIMIT);
            self.dirty_due = None;
        } else if effects.hold_ended && self.hold_due.take().is_some() {
            // A begin/end pair entirely inside one feed never suspended a
            // render wakeup between feeds. Coalesce it as ordinary output.
            self.dirty(now, true);
        }
        self.engine_held = effects.held;
        if updated {
            self.dirty(now + DIRTY_DELAY, false);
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

    fn watch_writes(&mut self, queue: &Queue, id: u64) -> io::Result<()> {
        let enable = !self.writes.is_empty();
        if self.write_enabled != enable {
            if let Some(fd) = self.pty.master() {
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
        let Some(fd) = self.pty.master().filter(|_| !self.eof) else {
            return Ok(());
        };
        let mut total = 0;
        while total < buf.len() {
            let remaining = &mut buf[total..];
            // SAFETY: live nonblocking master; only the initialized prefix is fed to VT.
            let n = unsafe { libc::read(fd, remaining.as_mut_ptr().cast(), remaining.len()) };
            if n > 0 {
                total += n as usize;
            } else if n == 0 {
                self.eof = true;
                break;
            } else {
                let error = io::Error::last_os_error();
                match error.kind() {
                    io::ErrorKind::Interrupted => continue,
                    io::ErrorKind::WouldBlock => break,
                    _ => {
                        self.eof = true;
                        break;
                    } // includes PTY EIO on hangup
                }
            }
        }
        if total != 0 {
            let effects = {
                let mut terminal = self.screen.lock().unwrap();
                terminal.write(&buf[..total]);
                terminal.drain()
            };
            self.apply_effects(shared, id, effects, true)?;
        }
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
            if self.closing.is_some() {
                self.close_due = Some(Instant::now());
            }
        }
        Ok(())
    }

    fn apply_effects(
        &mut self,
        shared: &Shared,
        id: u64,
        mut effects: Effects,
        updated: bool,
    ) -> io::Result<()> {
        if !effects.replies.is_empty() {
            let mut inbox = shared.inbox.lock().unwrap();
            let mut queued = false;
            for reply in effects.replies.drain(..) {
                if let Some(access) = inbox.sessions.get_mut(&id)
                    && access.writable
                    && reply.len() <= WRITE_LIMIT - access.pending
                {
                    access.pending += reply.len();
                    inbox.commands.push_back(Command::Write(id, reply));
                    queued = true;
                } else {
                    self.summary.dropped_replies = self.summary.dropped_replies.saturating_add(1);
                    self.summary_pending = true;
                }
            }
            if queued {
                shared.queue.wake()?;
            }
        }
        self.effects(effects, Instant::now(), updated);
        Ok(())
    }

    fn flush(&mut self, shared: &Shared, id: u64) -> io::Result<()> {
        let Some(fd) = self.pty.master() else {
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
                    _ => {
                        self.end_writes(shared, id);
                        break;
                    }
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

    fn begin_close(&mut self, shared: &Shared, id: u64) -> io::Result<()> {
        if self.closing.is_none() {
            let now = Instant::now();
            self.closing = Some(Closing::start(&mut self.pty, now, CLOSE_GRACE));
            self.close_due = Some(now);
            self.dirty_due = None;
            self.hold_due = None;
            self.end_writes(shared, id);
            self.watch_writes(&shared.queue, id)?;
        }
        Ok(())
    }

    fn try_reap(&mut self, now: Instant) {
        // Registration may race with a very short command. Never block in
        // waitpid, even if NOTE_EXIT/ESRCH precedes the waitable child state.
        self.root_exit = self
            .pty
            .reap()
            .map_or(RootExit::ReapAfter(now + REAP_RETRY), RootExit::Exited);
        if self.closing.is_some() {
            self.close_due = Some(now);
        }
    }

    fn tick(&mut self, id: u64, callback: &Callback, now: Instant) -> (bool, Option<Instant>) {
        if matches!(self.root_exit, RootExit::ReapAfter(due) if now >= due) {
            self.try_reap(now);
        }
        let finished = self.eof && matches!(self.root_exit, RootExit::Exited(_));
        if self.eof
            && self.summary.exit.is_none()
            && let RootExit::Exited(exit) = self.root_exit
        {
            // Cache ESRCH as soon as EOF proves no descendant still has the
            // slave open, rather than waiting for an eventual UI close.
            self.pty.signal_group(0);
            self.summary.exit = Some(exit);
            self.summary_pending = true;
        }
        if self.close_due.is_some_and(|due| now >= due) {
            self.close_due =
                self.closing
                    .as_mut()
                    .unwrap()
                    .advance(&mut self.pty, now, CLOSE_GRACE);
        }
        if finished && self.close_due.is_none() {
            self.pty.close_master();
        }
        if self.hold_due.is_some_and(|due| now >= due) {
            self.hold_due = None;
            self.dirty(now, true);
        }
        if self.dirty_due.is_some_and(|due| now >= due) {
            self.dirty_due = None;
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
                self.final_sent = finished;
            } else {
                summary_due = Some(due);
            }
        }
        let remove =
            self.closing.is_some() && self.close_due.is_none() && finished && self.final_sent;
        (
            remove,
            [
                self.close_due,
                self.hold_due,
                self.dirty_due,
                summary_due,
                match self.root_exit {
                    RootExit::ReapAfter(due) => Some(due),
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
    callback: Callback,
    sessions: HashMap<u64, Session>,
    next_id: u64,
}

impl<'a> Driver<'a> {
    fn new(shared: &'a Shared, callback: Callback) -> Self {
        Self {
            shared,
            callback,
            sessions: HashMap::new(),
            next_id: 1,
        }
    }

    fn spawn(&mut self, spec: Spawn) -> Result<Spawned, Error> {
        let id = self.next_id;
        self.next_id = id.checked_add(1).ok_or(Error::System)?;
        let uuid = uuid()?;
        let vars = env::launch_environment(std::str::from_utf8(&uuid).unwrap());
        let size = spec.size;
        let mut screen = Terminal::new(size.cols, size.rows).ok_or(Error::System)?;
        if !screen.resize(size.cols, size.rows, size.cell_w.into(), size.cell_h.into()) {
            return Err(Error::System);
        }
        let pty = Pty::spawn(&spec.argv, &spec.cwd, size, &vars).map_err(|error| {
            if error.kind() == io::ErrorKind::InvalidInput {
                Error::Invalid
            } else {
                Error::System
            }
        })?;
        let fd = pty.master().unwrap();
        let pid = pty.pid();
        let screen = Arc::new(Mutex::new(screen));
        let mut session = Session::new(pty, Arc::clone(&screen));
        let queue = &self.shared.queue;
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
            // A command may have exited before kevent registered NOTE_EXIT.
            if error.raw_os_error() != Some(libc::ESRCH) {
                return Err(Error::System);
            }
            session.try_reap(Instant::now());
        }
        self.sessions.insert(id, session);
        self.shared.inbox.lock().unwrap().sessions.insert(
            id,
            Access {
                screen,
                writable: true,
                pending: 0,
            },
        );
        Ok(Spawned { id, uuid })
    }

    fn run(&mut self) -> io::Result<()> {
        let mut input = [0; IO_BUDGET];
        let mut events = [MaybeUninit::uninit(); 64];
        let mut armed = None;
        loop {
            let (commands, stopping) = {
                let mut inbox = self.shared.inbox.lock().unwrap();
                (mem::take(&mut inbox.commands), inbox.stopping)
            };
            for cmd in commands {
                self.command(cmd, stopping)?;
            }
            if stopping {
                for (&id, s) in &mut self.sessions {
                    s.begin_close(self.shared, id)?;
                }
            }
            let mut next = None;
            self.sessions.retain(|&id, s| {
                let (remove, deadline) = s.tick(id, &self.callback, Instant::now());
                next = next.into_iter().chain(deadline).min();
                !remove
            });
            if stopping && self.sessions.is_empty() {
                return Ok(());
            }
            if armed != next {
                self.shared.queue.timer(next)?;
                armed = next;
            }
            for ev in self.shared.queue.wait(&mut events)? {
                if ev.filter == libc::EVFILT_TIMER {
                    armed = None;
                    continue;
                }
                let id = ev.udata.addr() as u64;
                let Some(s) = self.sessions.get_mut(&id) else {
                    continue;
                };
                match ev.filter {
                    libc::EVFILT_READ => s.read(self.shared, id, &mut input)?,
                    libc::EVFILT_WRITE => s.flush(self.shared, id)?,
                    libc::EVFILT_PROC => s.try_reap(Instant::now()),
                    _ => (),
                }
            }
        }
    }

    fn command(&mut self, cmd: Command, stopping: bool) -> io::Result<()> {
        match cmd {
            Command::Spawn(spec, reply) => {
                let _ = reply.send(if stopping {
                    Err(Error::Stopped)
                } else {
                    self.spawn(spec)
                });
            }
            Command::Write(id, bytes) => {
                if let Some(s) = self.sessions.get_mut(&id).filter(|s| !s.write_closed) {
                    s.writes.push_back(bytes);
                    s.watch_writes(&self.shared.queue, id)?;
                }
            }
            Command::Resize(id, size) => {
                if let Some(s) = self.sessions.get_mut(&id) {
                    let effects = {
                        let mut t = s.screen.lock().unwrap();
                        if !t.resize(size.cols, size.rows, size.cell_w.into(), size.cell_h.into()) {
                            return Ok(());
                        }
                        t.drain()
                    };
                    let _ = s.pty.resize(size);
                    s.apply_effects(self.shared, id, effects, true)?;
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
            Command::Close(id) => {
                if let Some(s) = self.sessions.get_mut(&id) {
                    s.begin_close(self.shared, id)?;
                }
            }
        }
        Ok(())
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

//! The single kqueue driver: dispatch mailbox commands and service terminal readiness.
mod kqueue;
mod runtime;
mod session;

#[cfg(test)]
mod bench;
#[cfg(test)]
mod daemon;
#[cfg(test)]
mod tests;

use crate::{
    env,
    pty::{Pty, Size, SpawnCommand, SpawnError},
    vt::{
        Terminal,
        input::{KeyEncoder, PasteError},
    },
};
use kqueue::event;
use runtime::{Access, Callback, Command, Input, MOTION_QUEUE_LIMIT, Pointer, Shared};
pub(crate) use runtime::{Error, Event, PASTE_TEXT_LIMIT, Runtime, Spawn, Spawned, WRITE_LIMIT};
use session::{Replay, Session};
#[cfg(test)]
use std::time::Duration;
use std::{
    collections::{HashMap, VecDeque},
    io,
    mem::{self, MaybeUninit},
    sync::{Arc, Mutex},
    time::Instant,
};

const IO_BUDGET: usize = 64 * 1024;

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

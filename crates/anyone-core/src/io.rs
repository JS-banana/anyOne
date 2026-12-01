//! The single kqueue driver: dispatch mailbox commands and service terminal readiness.
mod daemon;
mod kqueue;
mod runtime;
mod session;

#[cfg(test)]
mod bench;
#[cfg(test)]
pub(crate) mod test_support;
#[cfg(test)]
mod tests;

use crate::{
    env,
    vt::{
        Terminal,
        input::{KeyEncoder, PasteError},
    },
};
use anyoned::protocol::{ErrorCode, Message, Request, Size, Uuid};
use daemon::{Handshake, Socket};
use runtime::{
    Access, Callback, Command, Input, MOTION_QUEUE_LIMIT, Pointer, Screen, Shared, SpawnReply,
};
pub(crate) use runtime::{Error, Event, PASTE_TEXT_LIMIT, Runtime, Spawn, Spawned, WRITE_LIMIT};
use session::{Replay, Session};
#[cfg(test)]
use std::time::Duration;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    io,
    mem::{self, MaybeUninit},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Instant,
};

const IO_BUDGET: usize = 64 * 1024;

struct PendingSpawn {
    uuid: Uuid,
    screen: Screen,
    reply: SpawnReply,
}

fn spawn_error(code: ErrorCode) -> Error {
    match code {
        ErrorCode::InvalidArgument | ErrorCode::TooLarge => Error::Invalid,
        _ => Error::System,
    }
}

struct Driver<'a> {
    shared: &'a Shared,
    sessions: HashMap<u64, Session>,
    remote: HashMap<Uuid, u64>,
    spawning: HashMap<u32, PendingSpawn>,
    listing: HashSet<u32>,
    socket: Option<Socket>,
    home: Option<PathBuf>,
    executable: Option<PathBuf>,
    incompatible: bool,
    next_id: u64,
    keys: Option<KeyEncoder>,
}

impl<'a> Driver<'a> {
    fn new(shared: &'a Shared, executable: Option<PathBuf>, home: Option<PathBuf>) -> Self {
        Self {
            shared,
            sessions: HashMap::new(),
            remote: HashMap::new(),
            spawning: HashMap::new(),
            listing: HashSet::new(),
            socket: None,
            home,
            executable,
            incompatible: false,
            next_id: 3,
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

    fn prepare_spawn(&mut self, spec: Spawn) -> Result<(u32, Uuid, Screen, Vec<u8>), Error> {
        let id = u32::try_from(self.allocate_id()?).map_err(|_| Error::System)?;
        let uuid = Uuid::new(uuid()?).ok_or(Error::System)?;
        let uuid_text = std::str::from_utf8(uuid.as_bytes()).map_err(|_| Error::System)?;
        let home = match &self.home {
            Some(home) => home.clone(),
            None => env::home().map_err(|_| Error::System)?,
        };
        let utf8 = |arg: std::ffi::OsString| arg.into_string().map_err(|_| Error::Invalid);
        let vars = env::launch_environment(&home, uuid_text)
            .into_iter()
            .map(|(key, value)| Ok((utf8(key)?, utf8(value)?)))
            .collect::<Result<_, Error>>()?;
        let frame = Request::Spawn {
            request_id: id,
            uuid,
            argv: spec.argv.into_iter().map(utf8).collect::<Result<_, _>>()?,
            cwd: utf8(spec.cwd.into_os_string())?,
            env: vars,
            size: spec.size,
        }
        .encode()
        .map_err(|_| Error::Invalid)?;
        let screen = Arc::new(Mutex::new(Self::terminal(spec.size)?));
        self.connect(&home, true)?;
        Ok((id, uuid, screen, frame))
    }

    fn connect(&mut self, home: &Path, launch: bool) -> Result<bool, Error> {
        if self.socket.is_none() {
            let stopping = || self.shared.inbox.lock().unwrap().stopping;
            let handshake = if launch {
                daemon::connect(home, self.executable.as_deref(), stopping)
            } else {
                daemon::connect_existing(home, stopping)
            }
            .map_err(|_| {
                if stopping() {
                    Error::Stopped
                } else {
                    Error::System
                }
            })?;
            match handshake {
                Handshake::Ready(stream) => {
                    self.socket =
                        Some(Socket::new(stream, &self.shared.queue).map_err(|_| Error::System)?);
                }
                Handshake::Absent => return Ok(false),
                Handshake::Incompatible => return Err(Error::DaemonIncompatible),
                Handshake::Replace(_) => return Err(Error::System),
            }
        }
        Ok(true)
    }

    fn connect_existing(&mut self, callback: &Callback) -> Result<bool, Error> {
        let home = self
            .home
            .clone()
            .map_or_else(env::home, Ok)
            .map_err(|_| Error::System)?;
        let result = self.connect(&home, false);
        if result == Err(Error::DaemonIncompatible) {
            callback(0, Event::DaemonIncompatible);
        }
        result
    }

    fn list_sessions(&mut self, callback: &Callback) {
        match self.connect_existing(callback) {
            Ok(true) => match self
                .allocate_id()
                .and_then(|id| u32::try_from(id).map_err(|_| Error::System))
            {
                Ok(request_id) => {
                    self.listing.insert(request_id);
                    self.control(Request::List { request_id });
                }
                Err(error) => callback(0, Event::Sessions(Err(error))),
            },
            Ok(false) => callback(0, Event::Sessions(Ok(&[]))),
            Err(error) => callback(0, Event::Sessions(Err(error))),
        }
    }

    fn spawn(&mut self, spec: Spawn, reply: SpawnReply, callback: &Callback) {
        if self.incompatible {
            let _ = reply.send(Err(Error::DaemonIncompatible));
            return;
        }
        match self.prepare_spawn(spec) {
            Ok((id, uuid, screen, frame)) => {
                self.spawning.insert(
                    id,
                    PendingSpawn {
                        uuid,
                        screen,
                        reply,
                    },
                );
                self.socket
                    .as_mut()
                    .expect("spawn prepared a socket")
                    .control(frame);
            }
            Err(error) => {
                if error == Error::DaemonIncompatible {
                    self.incompatible = true;
                    callback(0, Event::DaemonIncompatible);
                }
                let _ = reply.send(Err(error));
            }
        }
    }

    fn message(&mut self, message: Message, callback: &Callback) {
        match message {
            Message::Spawned {
                request_id,
                uuid,
                pid,
            } => {
                if let Some(pending) = self.spawning.remove(&request_id) {
                    let id = u64::from(request_id);
                    if uuid == pending.uuid && pid > 1 {
                        self.register(id, Session::new(Some(uuid), pending.screen));
                        self.remote.insert(uuid, id);
                        let _ = pending.reply.send(Ok(Spawned {
                            id,
                            uuid: *uuid.as_bytes(),
                        }));
                    } else {
                        let _ = pending.reply.send(Err(Error::System));
                    }
                }
            }
            Message::Sessions {
                request_id,
                sessions,
            } => {
                if self.listing.remove(&request_id) {
                    callback(0, Event::Sessions(Ok(&sessions)));
                }
            }
            Message::Error {
                request_id, code, ..
            } => {
                if self.listing.remove(&request_id) {
                    let error = if code == ErrorCode::ProtocolMismatch {
                        callback(0, Event::DaemonIncompatible);
                        Error::DaemonIncompatible
                    } else {
                        spawn_error(code)
                    };
                    callback(0, Event::Sessions(Err(error)));
                }
                if let Some(pending) = self.spawning.remove(&request_id) {
                    let _ = pending.reply.send(Err(spawn_error(code)));
                }
            }
            Message::Output { uuid, bytes, .. } => {
                if let Some(&id) = self.remote.get(&uuid)
                    && let Some(session) = self.sessions.get_mut(&id)
                {
                    let effects = session.feed(&bytes);
                    session.apply_effects(self.shared, id, effects, !bytes.is_empty());
                }
            }
            Message::InputFlushed { uuid, bytes } => {
                if let Some(&id) = self.remote.get(&uuid)
                    && let Some(access) = self.shared.inbox.lock().unwrap().sessions.get_mut(&id)
                    && access.writable
                {
                    access.pending = access.pending.saturating_sub(bytes as usize);
                }
            }
            Message::Lagged { uuid, .. } | Message::Detached { uuid } => {
                if let Some(&id) = self.remote.get(&uuid) {
                    self.disconnect_session(id);
                }
            }
            Message::Exit { uuid, exit } => {
                if let Some(&id) = self.remote.get(&uuid)
                    && let Some(session) = self.sessions.get_mut(&id)
                {
                    session.exited(self.shared, id, exit);
                    if let Some(socket) = &mut self.socket {
                        socket.discard_input(uuid);
                    }
                }
            }
            _ => (),
        }
    }

    fn disconnect(&mut self, callback: &Callback) {
        self.socket = None;
        for _ in self.listing.drain() {
            callback(0, Event::Sessions(Err(Error::System)));
        }
        for (_, pending) in self.spawning.drain() {
            let _ = pending.reply.send(Err(Error::System));
        }
        for id in mem::take(&mut self.remote).into_values() {
            self.disconnect_session(id);
        }
    }

    fn disconnect_session(&mut self, id: u64) {
        if let Some(session) = self.sessions.get_mut(&id) {
            if let Some(uuid) = session.remote.take() {
                self.remote.remove(&uuid);
                if let Some(socket) = &mut self.socket {
                    socket.discard_input(uuid);
                }
            }
            session.disconnect(self.shared, id);
        }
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
        let mut events = [MaybeUninit::uninit(); 64];
        let mut armed = None;
        let mut commands = VecDeque::with_capacity(MOTION_QUEUE_LIMIT);
        let mut read = false;
        let mut write = false;
        loop {
            let stopping = {
                let mut inbox = self.shared.inbox.lock().unwrap();
                mem::swap(&mut inbox.commands, &mut commands);
                inbox.stopping
            };
            if stopping {
                // Only deliver closes explicitly requested before shutdown.
                for cmd in commands.drain(..) {
                    match cmd {
                        Command::Close(_) => self.command(cmd, callback),
                        Command::ListSessions => callback(0, Event::Sessions(Err(Error::Stopped))),
                        _ => (),
                    }
                }
                for _ in self.listing.drain() {
                    callback(0, Event::Sessions(Err(Error::Stopped)));
                }
                if let Some(mut socket) = self.socket.take() {
                    socket.finish_closes(&self.shared.queue);
                }
                return Ok(());
            }
            self.read_socket(read, callback);
            for cmd in commands.drain(..) {
                self.command(cmd, callback);
            }
            if let Some(socket) = &mut self.socket
                && socket.send_round(&self.shared.queue, write).is_err()
            {
                self.disconnect(callback);
            }
            let mut next = None;
            let mut has_dirty_deadline = false;
            let mut replay_pending = false;
            for (&id, s) in &mut self.sessions {
                s.replay_round(self.shared, id);
                let deadline = s.tick(id, callback, Instant::now());
                next = next.into_iter().chain(deadline).min();
                has_dirty_deadline |= s.dirty_due.is_some();
                replay_pending |= s.replay.is_some();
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
            let has_local_work = replay_pending
                || self.socket.as_ref().is_some_and(Socket::has_buffered)
                || !self.shared.inbox.lock().unwrap().commands.is_empty();
            (read, write) = (false, false);
            for ev in self.shared.queue.wait(&mut events, has_local_work)? {
                match ev.filter {
                    libc::EVFILT_TIMER => armed = None,
                    libc::EVFILT_READ => read = true,
                    libc::EVFILT_WRITE => write = true,
                    _ => (),
                }
            }
        }
    }

    fn read_socket(&mut self, read: bool, callback: &Callback) {
        if let Some(socket) = &mut self.socket
            && (read || socket.has_buffered())
        {
            match socket.read(read) {
                Ok(messages) => {
                    for message in messages {
                        self.message(message, callback);
                    }
                }
                Err(_) => self.disconnect(callback),
            }
        }
    }

    fn input(&mut self, id: u64, input: Input) {
        let reserved = input.reserved();
        let session = self
            .sessions
            .get_mut(&id)
            .ok_or(Error::Unknown)
            .and_then(|s| {
                if s.write_closed {
                    Err(Error::NotRunning)
                } else {
                    Ok(s)
                }
            });
        let socket = &mut self.socket;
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
                let bytes = s.encoded_write(self.shared, id, reserved, bytes)?;
                queue_input(socket, s, bytes);
                Ok(())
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
            if let Ok(bytes) =
                s.encoded_write(self.shared, id, reserved, bytes.ok_or(Error::System))
            {
                queue_input(socket, s, bytes);
            }
        }
    }

    fn pointer(&mut self, id: u64, pointer: Pointer, reserved: usize) {
        let Some(s) = self.sessions.get_mut(&id) else {
            return;
        };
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
        if writable && let Ok(bytes) = s.encoded_write(self.shared, id, reserved, Ok(bytes)) {
            queue_input(&mut self.socket, s, bytes);
        }
    }

    fn command(&mut self, cmd: Command, callback: &Callback) {
        match cmd {
            Command::Spawn(spec, reply) => self.spawn(spec, reply, callback),
            Command::ListSessions => self.list_sessions(callback),
            Command::Replay(bytes, size, reply) => {
                let _ = reply.send(self.replay(bytes, size));
            }
            Command::Write(id, bytes) => {
                if let Some(s) = self.sessions.get(&id).filter(|s| !s.write_closed) {
                    queue_input(&mut self.socket, s, bytes);
                }
            }
            Command::Input(id, input) => self.input(id, input),
            Command::Pointer(id, pointer, reserved) => self.pointer(id, pointer, reserved),
            Command::SelectionBarrier(ready) => {
                let _ = ready.send(());
            }
            Command::Resize(id, size) => {
                if let Some(s) = self.sessions.get_mut(&id) {
                    if s.resize(self.shared, id, size).is_err() {
                        self.disconnect_session(id);
                    } else if !s.write_closed
                        && let Some(uuid) = s.remote
                    {
                        self.control(Request::Resize {
                            request_id: 0,
                            uuid,
                            size,
                        });
                    }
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
            Command::PanicForTest(entered, resume) => {
                entered.send(()).unwrap();
                resume.recv_timeout(Duration::from_secs(5)).unwrap();
                let _inbox = self.shared.inbox.lock().unwrap();
                panic!("injected IO worker panic");
            }
            Command::Close(id) => {
                if let Some(s) = self.sessions.remove(&id)
                    && let Some(uuid) = s.remote
                {
                    self.remote.remove(&uuid);
                    if let Some(socket) = &mut self.socket {
                        socket.close(uuid);
                    }
                }
            }
        }
    }

    fn control(&mut self, request: Request) {
        if let Some(socket) = &mut self.socket
            && let Ok(frame) = request.encode()
        {
            socket.control(frame);
        }
    }
}

fn queue_input(socket: &mut Option<Socket>, session: &Session, bytes: Vec<u8>) {
    if let (Some(socket), Some(uuid)) = (socket, session.remote) {
        socket.input(uuid, bytes);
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

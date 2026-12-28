//! Single-threaded kqueue service. No terminal interpretation or global process setup.
//!
//! The daemon hosts all Agent sessions: stopping or panicking interrupts them
//! all. Once serving, stop only on explicit shutdown, SIGTERM (or a stop
//! handle), or idle timeout. Endpoint failures are logged and retried with
//! backoff; they must never stop the service or close sessions. Runtime-state
//! lookups must either degrade safely or have a documented local invariant.
mod client;
mod endpoint;
mod poll;
mod session;
#[cfg(test)]
mod tests;

pub use self::endpoint::InstanceLockHeld;
use self::{
    client::{Client, Handshake},
    endpoint::{Endpoint, no_sigpipe, size_output_buffer},
    poll::Queue,
    session::{Progress, Session, pty_size},
};
use crate::{
    protocol::{self, ErrorCode, MAX_DATA, MAX_RESTORE, Message, Request, Uuid},
    pty::{
        CLOSE_GRACE, PendingPty, Pty, SpawnCommand, SpawnError, child_reaped, reap_after_service,
    },
    ring::CAPACITY,
};
use std::collections::{BTreeMap, HashMap};
use std::ffi::OsString;
use std::io;
use std::mem::MaybeUninit;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

const DEFAULT_IDLE: Duration = Duration::from_secs(600);
const ORPHAN_POLL: Duration = Duration::from_secs(1);
const SHUTDOWN_REPLY_TIMEOUT: Duration = Duration::from_secs(1);
const ACCEPT_BUDGET: usize = 16;
const ACCEPT_BACKOFF: Duration = Duration::from_millis(100);
const REFRESH_BACKOFF: Duration = Duration::from_secs(1);
pub const SOCKET_NAME: &str = "anyoned.sock";

pub struct Config<'a> {
    pub home: &'a Path,
    pub idle_timeout: Duration,
    /// Time between each escalation signal (SIGHUP, SIGTERM, SIGKILL).
    pub close_grace: Duration,
    /// Test injection; the daemon binary always uses the default.
    pub ring_capacity: usize,
    /// Enable only when the host has blocked SIGTERM (the daemon binary).
    pub watch_sigterm: bool,
}

impl<'a> Config<'a> {
    pub fn new(home: &'a Path) -> Self {
        Self {
            home,
            idle_timeout: DEFAULT_IDLE,
            close_grace: CLOSE_GRACE,
            ring_capacity: CAPACITY,
            watch_sigterm: false,
        }
    }

    pub fn socket_path(&self) -> io::Result<PathBuf> {
        let home: PathBuf = self.home.components().collect();
        endpoint::socket_path(&home)
    }
}

/// A one-shot stop request. Wakes an idle loop without polling, and also
/// works if requested before startup finishes.
#[derive(Default)]
pub struct Stop(Mutex<(bool, Weak<Queue>)>);

impl Stop {
    pub fn request(&self) -> io::Result<()> {
        let mut state = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.0 = true;
        if let Some(queue) = state.1.upgrade() {
            queue.wake()?;
        }
        Ok(())
    }
}

pub fn run(config: Config<'_>, stop: Option<&Stop>) -> io::Result<()> {
    Server::open(config)?.serve(stop)
}

struct PendingSpawn {
    id: usize,
    owner: usize,
    request_id: u32,
    size: protocol::Size,
    pty: PendingPty,
    ready: bool,
    failed: Option<io::Error>,
    cancelled: bool,
}

/// A bound endpoint that has not yet started serving clients.
pub struct Server {
    queue: Arc<Queue>,
    version: String,
    idle_timeout: Duration,
    close_grace: Duration,
    ring_capacity: usize,
    clients: HashMap<usize, Client>,
    spawning: HashMap<Uuid, PendingSpawn>,
    sessions: BTreeMap<Uuid, Session>,
    session_ids: HashMap<usize, Uuid>,
    // Uncommitted retirements retain their entire PTY ring. A lost reply
    // cannot turn a subsequent reconnect into a blank terminal.
    reservations: HashMap<Uuid, (usize, u32)>,
    reap_only: Vec<libc::pid_t>,
    next_id: usize,
    stopping: bool,
    stop_started: bool,
    shutdown_reply: Option<(usize, Instant)>,
    #[cfg(test)]
    accept_faults: std::collections::VecDeque<i32>,
    #[cfg(test)]
    spawn_fault: Option<SpawnError>,
    endpoint: Endpoint, // Keep the lock through session teardown on errors, too.
}

#[derive(Default)]
struct EndpointRetry {
    accept_at: Option<Instant>,
    refresh_at: Option<Instant>,
}

impl Server {
    pub fn open(config: Config<'_>) -> io::Result<Self> {
        if config.ring_capacity == 0 || !config.ring_capacity.is_multiple_of(MAX_DATA) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid ring capacity",
            ));
        }
        let queue = Arc::new(Queue::new()?);
        if config.watch_sigterm {
            queue.watch(
                libc::SIGTERM as usize,
                0,
                libc::EVFILT_SIGNAL,
                libc::EV_ADD | libc::EV_CLEAR,
                0,
            )?;
        }
        let endpoint = Endpoint::open(config.home, &queue)?;
        Ok(Self {
            queue,
            version: crate::executable_version(std::env::current_exe().ok().as_deref()),
            endpoint,
            idle_timeout: config.idle_timeout,
            close_grace: config.close_grace,
            ring_capacity: config.ring_capacity,
            clients: HashMap::new(),
            spawning: HashMap::new(),
            sessions: BTreeMap::new(),
            session_ids: HashMap::new(),
            reservations: HashMap::new(),
            reap_only: Vec::new(),
            next_id: 1,
            stopping: false,
            stop_started: false,
            shutdown_reply: None,
            #[cfg(test)]
            accept_faults: Default::default(),
            #[cfg(test)]
            spawn_fault: None,
        })
    }

    pub fn serve(mut self, stop: Option<&Stop>) -> io::Result<()> {
        let queue = &self.queue;
        if let Some(stop) = stop {
            let mut state = stop
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if state.1.upgrade().is_some() {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "stop handle already in use",
                ));
            }
            state.1 = Arc::downgrade(queue);
            if state.0 {
                queue.wake()?;
            }
        }
        self.run(self.idle_timeout);
        // A library caller can outlive the daemon loop. Keep a wait owner
        // for children left over from failed spawns and timed-out closes.
        for pid in self.reap_only.drain(..) {
            reap_after_service(pid);
        }
        self.endpoint.log.record("daemon stopped");
        Ok(())
    }

    fn allocate_id(&mut self) -> io::Result<usize> {
        let id = self.next_id;
        // Never recycle a token that may identify a stale kqueue event.
        self.next_id = id
            .checked_add(1)
            .ok_or_else(|| io::Error::other("kqueue token space exhausted"))?;
        Ok(id)
    }

    fn run(&mut self, idle_timeout: Duration) {
        let mut buf = [0; MAX_DATA];
        let mut events = [MaybeUninit::uninit(); 128];
        let mut deadline = Some(Instant::now());
        let mut idle_since = None;
        let mut orphan_poll = None;
        let mut reap_only_poll = None;
        let mut reads = Vec::new();
        let mut writes = Vec::new();
        let mut endpoint_retry = EndpointRetry::default();
        loop {
            let mut accept = false;
            let mut refresh = false;
            let batch = match self.queue.wait(&mut events, deadline) {
                Ok(batch) => batch,
                Err(_) => {
                    self.endpoint.log.record("kqueue wait failed; retrying");
                    std::thread::sleep(ACCEPT_BACKOFF);
                    &[]
                }
            };
            for ev in batch {
                let id = ev.udata.addr();
                if id == 0 {
                    match ev.filter {
                        libc::EVFILT_USER | libc::EVFILT_SIGNAL => self.stopping = true,
                        libc::EVFILT_READ => accept = true,
                        libc::EVFILT_VNODE => refresh = true,
                        _ => (),
                    }
                } else if self.clients.contains_key(&id) {
                    match ev.filter {
                        libc::EVFILT_READ => reads.push(id),
                        libc::EVFILT_WRITE => writes.push(id),
                        _ => (),
                    }
                } else if let Some(uuid) = self.session_ids.get(&id) {
                    if let Some(s) = self.sessions.get_mut(uuid) {
                        match ev.filter {
                            libc::EVFILT_READ => s.read_ready = true,
                            libc::EVFILT_WRITE => s.write_ready = true,
                            libc::EVFILT_PROC => s.note_exit(Instant::now()),
                            _ => (),
                        }
                    } else if let Some(pending) = self.spawning.get_mut(uuid) {
                        pending.ready = true;
                    }
                }
            }
            if !self.stopping {
                self.service_endpoint(&mut endpoint_retry, accept, refresh, Instant::now());
            }
            for id in reads.drain(..) {
                if self.stopping {
                    break;
                }
                self.receive(id, &mut buf);
            }
            let now = Instant::now();
            if self.stopping {
                self.begin_stop(now);
            }
            deadline = self.service_spawns(now);
            deadline = earlier(deadline, self.service_sessions(&mut buf, now));
            let send_now = Instant::now();
            for (&id, client) in &mut self.clients {
                // Try newly queued output in this round. Only wait for
                // EVFILT_WRITE if a previous send left bytes pending.
                if !client.broken
                    && (!client.watching_write || writes.contains(&id))
                    && client.send_at(&self.sessions, send_now) == Some(send_now)
                    && client.send(id, &mut self.sessions, send_now).is_err()
                {
                    client.broken = true;
                }
            }
            writes.clear();
            deadline = earlier(deadline, self.retire_closed(Instant::now()));
            if !self.reap_only.is_empty() {
                if reap_only_poll.is_none_or(|due| now >= due) {
                    self.reap_only.retain(|&pid| !child_reaped(pid));
                    reap_only_poll = Some(now + ORPHAN_POLL);
                }
                if !self.reap_only.is_empty() {
                    deadline = earlier(deadline, reap_only_poll);
                }
            }
            if self.service_clients(&mut deadline, send_now)
                || self.sessions.iter().any(|(&uuid, session)| {
                    session.read_can_resume(|| attached_next(&self.clients, session.owner, uuid))
                })
            {
                // Sending can cross the resume threshold in the last writable
                // round. Don't sleep with both the write and PTY read watches off.
                // A late disconnect can also release a closing/paused session.
                deadline = earlier(deadline, Some(Instant::now()));
            }
            if self.stopping {
                if self.sessions.is_empty() && self.clients.is_empty() {
                    return;
                }
                deadline = earlier(deadline, self.shutdown_reply.map(|(_, due)| due));
            } else if !self.clients.is_empty()
                || !self.spawning.is_empty()
                || self.sessions.values().any(|s| !s.root_reaped())
            {
                // Clients or a live root already keep us alive. Wait for a
                // disconnect or NOTE_EXIT instead of probing orphan groups.
                idle_since = None;
                orphan_poll = None;
            } else {
                if orphan_poll.is_none_or(|due| now >= due) {
                    orphan_poll = self
                        .sessions
                        .values_mut()
                        .any(Session::alive)
                        .then(|| now + ORPHAN_POLL);
                }
                if orphan_poll.is_some() {
                    idle_since = None;
                    deadline = earlier(deadline, orphan_poll);
                } else {
                    let since = *idle_since.get_or_insert(now);
                    if now.saturating_duration_since(since) >= idle_timeout {
                        return;
                    }
                    deadline = earlier(deadline, since.checked_add(idle_timeout));
                }
            }
            if !self.stopping {
                deadline = earlier(
                    deadline,
                    earlier(endpoint_retry.accept_at, endpoint_retry.refresh_at),
                );
            }
        }
    }

    fn service_endpoint(
        &mut self,
        retry: &mut EndpointRetry,
        accept: bool,
        refresh: bool,
        now: Instant,
    ) {
        let resume = retry.accept_at.take_if(|due| now >= *due).is_some();
        let refresh = retry.refresh_at.map_or(refresh, |due| now >= due);
        if refresh {
            if self
                .endpoint
                .refresh(&self.queue, retry.accept_at.is_none())
                .is_ok()
            {
                retry.refresh_at = None;
            } else {
                self.endpoint.log.record("socket refresh failed; retrying");
                // Don't accept new connections via a path whose identity no
                // longer checks out. Existing clients and PTYs remain active.
                let _ = self.endpoint.set_accepting(&self.queue, false);
                retry.refresh_at = Some(now + REFRESH_BACKOFF);
            }
        } else if resume
            && retry.refresh_at.is_none()
            && self.endpoint.set_accepting(&self.queue, true).is_err()
        {
            self.endpoint
                .log
                .record("socket listener resume failed; retrying");
            retry.refresh_at = Some(now + ACCEPT_BACKOFF);
        }
        if accept
            && retry.accept_at.is_none()
            && retry.refresh_at.is_none()
            && let Err(error) = self.accept()
        {
            self.endpoint.log.record(match error.raw_os_error() {
                Some(libc::EMFILE | libc::ENFILE | libc::ENOBUFS | libc::ENOMEM) => {
                    "accept resources exhausted; retrying"
                }
                _ => "accept failed; retrying",
            });
            if self.endpoint.set_accepting(&self.queue, false).is_err() {
                retry.refresh_at = Some(now + ACCEPT_BACKOFF);
            }
            retry.accept_at = Some(now + ACCEPT_BACKOFF);
        }
    }

    fn accept_socket(&mut self) -> io::Result<std::os::unix::net::UnixStream> {
        #[cfg(test)]
        if let Some(errno) = self.accept_faults.pop_front() {
            return Err(io::Error::from_raw_os_error(errno));
        }
        self.endpoint.accept()
    }

    fn accept(&mut self) -> io::Result<()> {
        for _ in 0..ACCEPT_BUDGET {
            let socket = match self.accept_socket() {
                Ok(socket) => socket,
                Err(error) => match error.kind() {
                    io::ErrorKind::WouldBlock => break,
                    io::ErrorKind::ConnectionReset
                    | io::ErrorKind::ConnectionAborted
                    | io::ErrorKind::Interrupted => continue,
                    _ => return Err(error),
                },
            };
            let Some(socket) = self.endpoint.check_peer(socket) else {
                continue;
            };
            if no_sigpipe(socket.as_raw_fd())
                .and_then(|()| socket.set_nonblocking(true))
                .is_err()
            {
                self.endpoint
                    .log
                    .record("rejected socket peer: socket setup failed");
                continue;
            }
            size_output_buffer(socket.as_raw_fd());
            let id = self.allocate_id()?;
            self.queue.watch(
                socket.as_raw_fd() as usize,
                id,
                libc::EVFILT_READ,
                libc::EV_ADD,
                0,
            )?;
            self.clients.insert(id, Client::new(socket));
        }
        Ok(())
    }

    fn receive(&mut self, id: usize, buf: &mut [u8]) {
        let Some(mut client) = self.clients.remove(&id) else {
            return;
        };
        match client.read(buf) {
            Ok(0) => client.broken = true,
            Ok(n) => {
                // UnixStream::read only reports bytes within this buffer.
                let mut remaining = &buf[..n];
                while !remaining.is_empty() && !client.broken && !self.stopping {
                    match client.receiver.next(&mut remaining) {
                        Ok(Some(request)) => self.request(id, &mut client, request),
                        Ok(None) => break,
                        Err(_) => client.broken = true,
                    }
                }
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => (),
            Err(_) => client.broken = true,
        }
        if client.broken {
            self.release(id, client);
        } else {
            self.clients.insert(id, client);
        }
    }

    fn release(&mut self, id: usize, client: Client) {
        self.reservations.retain(|_, (owner, _)| *owner != id);
        for cursor in client.cursors {
            if let Some(s) = self.sessions.get_mut(&cursor.uuid)
                && s.owner == Some(id)
            {
                s.owner = None;
            }
        }
    }

    fn spawn_error(&mut self, error: SpawnError) -> ErrorCode {
        match error {
            SpawnError::Invalid => ErrorCode::InvalidArgument,
            SpawnError::System(_) => ErrorCode::System,
            SpawnError::PendingReap { pid, .. } => {
                self.reap_only.push(pid);
                ErrorCode::System
            }
        }
    }

    fn service_spawns(&mut self, now: Instant) -> Option<Instant> {
        let mut deadline = None;
        let mut completed = Vec::new();
        for (&uuid, start) in &mut self.spawning {
            if self.stopping || start.cancelled {
                completed.push((uuid, Err(io::ErrorKind::Interrupted.into())));
                continue;
            }
            if let Some(error) = start.failed.take() {
                if start.pty.waitable() || now >= start.pty.deadline {
                    completed.push((uuid, Err(error)));
                    continue;
                }
                start.failed = Some(error);
            } else if std::mem::take(&mut start.ready) || now >= start.pty.deadline {
                match start.pty.ready() {
                    Ok(false) => (),
                    // The child writes errno just before _exit. Keep the UUID
                    // reserved until it can be reaped, without sleeping here.
                    Err(error) if now < start.pty.deadline && !start.pty.waitable() => {
                        start.failed = Some(error);
                    }
                    result => {
                        completed.push((uuid, result));
                        continue;
                    }
                }
            }
            if start.failed.is_some() {
                deadline = earlier(deadline, Some(now + Duration::from_millis(1)));
            }
            deadline = earlier(deadline, Some(start.pty.deadline));
        }
        for (uuid, result) in completed {
            // Only the service thread owns these records. The pipe watch
            // goes away with the fd before the PTY master takes over.
            let Some(start) = self.spawning.remove(&uuid) else {
                continue;
            };
            let request_id = start.request_id;
            let session = match result {
                Ok(_) => Session::new(
                    start.id,
                    start.pty.finish(),
                    start.size,
                    &self.queue,
                    self.close_grace,
                    self.ring_capacity,
                    &mut self.reap_only,
                )
                .map_err(|_| ErrorCode::System),
                Err(error) => Err(self.spawn_error(start.pty.abort(error))),
            };
            // A successful launch survives a lost acknowledgement. A new
            // client can discover it by UUID without inheriting ownership.
            let owner = self.clients.get_mut(&start.owner);
            match session {
                Ok(mut session) => {
                    if let Some(client) = owner {
                        session.owner = Some(start.owner);
                        client.attach(uuid, 0);
                        client.enqueue(Message::Spawned {
                            request_id,
                            uuid,
                            pid: session.pty.pid(),
                        });
                    }
                    self.sessions.insert(uuid, session);
                }
                Err(code) => {
                    self.session_ids.remove(&start.id);
                    if let Some(client) = owner {
                        client.enqueue(Message::Error {
                            request_id,
                            code,
                            message: error_text(code).into(),
                        });
                    }
                }
            }
        }
        deadline
    }

    fn service_sessions(&mut self, buf: &mut [u8], now: Instant) -> Option<Instant> {
        let mut deadline = None;
        for (&uuid, s) in &mut self.sessions {
            let next = attached_next(&self.clients, s.owner, uuid);
            let progress = match s.service(&self.queue, buf, now, next) {
                Ok(progress) => progress,
                Err(_) => {
                    s.fail_transport(now);
                    // A read may already have advanced the ring before the
                    // transport failed; still check the attachment below.
                    Progress {
                        deadline: Some(now),
                        ..Progress::default()
                    }
                }
            };
            s.pty
                .report_close_issues(|message| self.endpoint.log.record(message));
            for (id, bytes) in progress.flushed {
                if let Some(client) = self.clients.get_mut(&id) {
                    client.enqueue(Message::InputFlushed { uuid, bytes });
                }
            }
            if let Some(owner) = s.owner {
                match next {
                    Some(at) if at < s.ring.head() => {
                        if let Some(client) = self.clients.get_mut(&owner) {
                            client.detach(uuid);
                            client.enqueue(Message::Lagged { uuid, at });
                        }
                        s.owner = None;
                    }
                    None => s.owner = None,
                    _ => (),
                }
            }
            deadline = earlier(deadline, progress.deadline);
        }
        deadline
    }

    fn retire_closed(&mut self, now: Instant) -> Option<Instant> {
        let mut deadline = None;
        self.sessions.retain(|&uuid, s| {
            let Some(due) = s.retire_at else {
                return true;
            };
            if let Some(client) = s.owner.and_then(|owner| self.clients.get_mut(&owner))
                && !client.broken
                && let Some(cursor) = client.cursors.iter().find(|c| c.uuid == uuid)
            {
                let sent = s.pty.master().is_none()
                    && cursor.next == s.ring.tail()
                    && cursor.exit_sent
                    && !client.transmitting(uuid);
                if !sent && now < due {
                    deadline = earlier(deadline, Some(due));
                    return true;
                }
                client.detach(uuid);
                client.enqueue(Message::Detached { uuid });
            }
            self.session_ids.remove(&s.id);
            if s.pty.cleanup_abandoned() && !s.root_reaped() {
                // Close is done. Reap this direct child if it exits later,
                // without keeping the session or another signaling target.
                self.reap_only.push(s.pty.pid());
            }
            false
        });
        deadline
    }

    fn service_clients(&mut self, deadline: &mut Option<Instant>, now: Instant) -> bool {
        let mut disconnect = Vec::new();
        for (&id, client) in &mut self.clients {
            if client.broken
                || (self.stopping
                    && (!client.has_control()
                        || self
                            .shutdown_reply
                            .is_some_and(|(_, due)| Instant::now() >= due)))
            {
                disconnect.push(id);
                continue;
            }
            let due = client.send_at(&self.sessions, now);
            let watch = due == Some(now);
            if !watch {
                *deadline = earlier(*deadline, due);
            }
            if watch != client.watching_write {
                if self
                    .queue
                    .watch(
                        client.socket.as_raw_fd() as usize,
                        id,
                        libc::EVFILT_WRITE,
                        if watch { libc::EV_ADD } else { libc::EV_DELETE },
                        0,
                    )
                    .is_err()
                {
                    disconnect.push(id);
                }
                client.watching_write = watch;
            }
        }
        let disconnected = !disconnect.is_empty();
        for id in disconnect {
            if let Some(client) = self.clients.remove(&id) {
                self.release(id, client);
            }
        }
        disconnected
    }

    fn begin_stop(&mut self, now: Instant) {
        if self.stop_started {
            return;
        }
        self.stop_started = true;
        if self.endpoint.set_accepting(&self.queue, false).is_err() {
            self.endpoint
                .log
                .record("could not disable listener on shutdown");
        }
        let keep = self.shutdown_reply.map(|(id, _)| id);
        if !self.clients.is_empty() {
            let clients = std::mem::take(&mut self.clients);
            for (id, client) in clients {
                if Some(id) == keep {
                    if !client.broken {
                        let _ = self.queue.watch(
                            client.socket.as_raw_fd() as usize,
                            id,
                            libc::EVFILT_READ,
                            libc::EV_DELETE,
                            0,
                        );
                    }
                    self.clients.insert(id, client);
                } else {
                    self.release(id, client);
                }
            }
        }
        for session in self.sessions.values_mut() {
            session.start_close(now);
        }
    }

    fn request(&mut self, id: usize, client: &mut Client, request: Request) {
        let request_id = request.request_id();
        let reply = match (&request, client.handshake) {
            (
                Request::Hello {
                    protocol,
                    client_version,
                    ..
                },
                Handshake::Pending,
            ) => {
                client.handshake = if *protocol == protocol::VERSION {
                    Handshake::Compatible
                } else {
                    Handshake::Incompatible
                };
                let alive_sessions = self
                    .sessions
                    .values_mut()
                    .filter_map(|s| s.alive().then_some(()))
                    .count() as u32
                    + self.spawning.len() as u32;
                Ok(Some(Message::Hello {
                    request_id,
                    protocol: protocol::VERSION,
                    daemon_version: if client_version.ends_with(protocol::RELEASE_SUFFIX) {
                        format!("{}{}", self.version, protocol::RELEASE_SUFFIX)
                    } else {
                        self.version.clone()
                    },
                    pid: std::process::id() as i32,
                    alive_sessions,
                }))
            }
            (_, Handshake::Pending) => {
                client.broken = true;
                return;
            }
            (Request::Shutdown { .. }, _) => {
                if !self.spawning.is_empty()
                    || !self.reservations.is_empty()
                    || self.sessions.values_mut().any(Session::alive)
                {
                    Err(ErrorCode::Busy)
                } else {
                    self.stopping = true;
                    self.shutdown_reply = Some((id, Instant::now() + SHUTDOWN_REPLY_TIMEOUT));
                    Ok(Some(Message::Ok { request_id }))
                }
            }
            (_, Handshake::Incompatible) => Err(ErrorCode::ProtocolMismatch),
            _ => self.dispatch(id, client, request),
        };
        match reply {
            Ok(Some(message)) => client.enqueue(message),
            Ok(None) => (),
            Err(code) => client.enqueue(Message::Error {
                request_id,
                code,
                message: error_text(code).into(),
            }),
        }
    }

    fn dispatch(
        &mut self,
        id: usize,
        client: &mut Client,
        request: Request,
    ) -> Result<Option<Message>, ErrorCode> {
        let request_id = request.request_id();
        match request {
            Request::Spawn {
                uuid,
                argv,
                cwd,
                env,
                size,
                ..
            } => {
                if self.sessions.contains_key(&uuid) || self.spawning.contains_key(&uuid) {
                    return Err(ErrorCode::AlreadyExists);
                }
                if !pty_size(size).valid() {
                    return Err(ErrorCode::InvalidArgument);
                }
                let argv: Vec<_> = argv.into_iter().map(OsString::from).collect();
                let vars: Vec<_> = env.into_iter().map(|(k, v)| (k.into(), v.into())).collect();
                let command = SpawnCommand::prepare(&argv, Path::new(&cwd))
                    .ok_or(ErrorCode::InvalidArgument)?;
                let session_id = self.allocate_id().map_err(|_| ErrorCode::System)?;
                let spawn = || Pty::begin_spawn(command, pty_size(size), &vars);
                #[cfg(test)]
                let pty = self.spawn_fault.take().map_or_else(spawn, Err);
                #[cfg(not(test))]
                let pty = spawn();
                let pty = pty.map_err(|error| self.spawn_error(error))?;
                if let Err(error) = self.queue.watch(
                    pty.fd() as usize,
                    session_id,
                    libc::EVFILT_READ,
                    libc::EV_ADD | libc::EV_CLEAR,
                    0,
                ) {
                    return Err(self.spawn_error(pty.abort(error)));
                }
                self.session_ids.insert(session_id, uuid);
                self.spawning.insert(
                    uuid,
                    PendingSpawn {
                        id: session_id,
                        owner: id,
                        request_id,
                        size,
                        pty,
                        ready: true,
                        failed: None,
                        cancelled: false,
                    },
                );
                return Ok(None);
            }
            Request::Attach { uuid, from, .. } => {
                if self.spawning.contains_key(&uuid) || self.reservations.contains_key(&uuid) {
                    return Err(ErrorCode::Busy);
                }
                let s = self
                    .sessions
                    .get_mut(&uuid)
                    .ok_or(ErrorCode::UnknownSession)?;
                if s.is_closing() {
                    return Err(ErrorCode::NotRunning);
                }
                let end = s.ring.tail();
                if from > end {
                    return Err(ErrorCode::InvalidArgument);
                }
                let start = from.max(s.ring.head());
                let truncated = start != from;
                let restore = if truncated {
                    s.restore
                        .as_ref()
                        .map(|(_, bytes)| bytes.clone())
                        .unwrap_or_default()
                } else {
                    Vec::new()
                };
                if let Some(old) = s.owner.replace(id).filter(|&old| old != id)
                    && let Some(old) = self.clients.get_mut(&old)
                {
                    old.detach(uuid);
                    old.enqueue(Message::Detached { uuid });
                }
                client.attach(uuid, start);
                return Ok(Some(Message::Attached {
                    request_id,
                    uuid,
                    pid: s.pty.pid(),
                    size: s.size,
                    start,
                    end,
                    truncated,
                    restore,
                    exit: s.exit,
                }));
            }
            Request::Detach { uuid, .. } => {
                let s = self.session(uuid)?;
                if s.owner == Some(id) {
                    s.owner = None;
                    client.detach(uuid);
                }
            }
            Request::Input { uuid, bytes, .. } => {
                self.session(uuid)?.queue_input(id, bytes)?;
                return Ok(None);
            }
            Request::Resize { uuid, size, .. } => {
                let s = self.session(uuid)?;
                if !pty_size(size).valid() {
                    return Err(ErrorCode::InvalidArgument);
                }
                if !s.running() {
                    return Err(ErrorCode::NotRunning);
                }
                if s.owner != Some(id) {
                    return Err(ErrorCode::Busy);
                }
                s.pty
                    .resize(pty_size(size))
                    .map_err(|_| ErrorCode::System)?;
                s.size = size;
            }
            Request::Restore {
                uuid, at, bytes, ..
            } => {
                let s = self.session(uuid)?;
                if bytes.len() > MAX_RESTORE {
                    return Err(ErrorCode::TooLarge);
                }
                if at > s.ring.tail() {
                    return Err(ErrorCode::InvalidArgument);
                }
                if s.restore.as_ref().is_none_or(|(saved, _)| at >= *saved) {
                    s.restore = Some((at, bytes));
                }
            }
            Request::Close { uuid, .. } => {
                if self.reservations.contains_key(&uuid) {
                    return Err(ErrorCode::Busy);
                }
                if let Some(start) = self.spawning.get_mut(&uuid) {
                    start.cancelled = true;
                } else {
                    self.session(uuid)?.start_close(Instant::now());
                }
            }
            Request::ResolveExited {
                reservation,
                commit,
                ..
            } => {
                self.reservations.retain(|uuid, key| {
                    if *key != (id, reservation) {
                        return true;
                    }
                    if commit && let Some(session) = self.sessions.remove(uuid) {
                        client.detach(*uuid);
                        self.session_ids.remove(&session.id);
                    }
                    false
                });
            }
            Request::List { .. } | Request::ReserveExited { .. } => {
                // Protocol v1 has no pending row. Never let a partial List
                // authorize another spawn, adoption or archive.
                if !self.spawning.is_empty() {
                    return Err(ErrorCode::Busy);
                }
                // Validate the entire batch on the PTY owner thread. A busy
                // target leaves *all* rings intact. Missing UUIDs are already
                // released and make retry after a lost reply idempotent.
                // List travels in the control queue. Do not claim that a
                // stream is drained while its last frame is still behind it.
                let unread = |uuid, tail| {
                    client.cursors.iter().any(|cursor| {
                        cursor.uuid == uuid && (cursor.next != tail || client.transmitting(uuid))
                    })
                };
                let release = match request {
                    Request::ReserveExited { uuids, .. }
                        if !self.reservations.values().any(|(peer, _)| *peer == id)
                            && uuids.iter().all(|uuid| {
                                self.sessions.get_mut(uuid).is_none_or(|s| {
                                    !self.reservations.contains_key(uuid)
                                        && s.owner.is_none_or(|owner| owner == id)
                                        && !unread(*uuid, s.ring.tail())
                                        && s.can_release()
                                })
                            }) =>
                    {
                        uuids.into_iter().collect::<std::collections::HashSet<_>>()
                    }
                    _ => Default::default(),
                };
                let sessions = self
                    .sessions
                    .iter_mut()
                    .filter(|(uuid, _)| !release.contains(*uuid))
                    .map(|(&uuid, s)| {
                        let mut row = s.snapshot(uuid);
                        row.group_alive |= row.exit.is_some() && unread(uuid, row.tail);
                        row
                    })
                    .collect();
                let bytes = Message::Sessions {
                    request_id,
                    sessions,
                }
                .encode()
                .map_err(|_| ErrorCode::TooLarge)?;
                // Only this reply projects the post-retirement inventory.
                // Keep both the ring and UUID until this peer commits.
                for uuid in release {
                    if self.sessions.contains_key(&uuid) {
                        self.reservations.insert(uuid, (id, request_id));
                    }
                }
                client.enqueue_encoded(bytes);
                return Ok(None);
            }
            Request::Hello { .. } | Request::Shutdown { .. } => {
                return Err(ErrorCode::InvalidArgument);
            }
        }
        Ok(Some(Message::Ok { request_id }))
    }

    fn session(&mut self, uuid: Uuid) -> Result<&mut Session, ErrorCode> {
        self.sessions
            .get_mut(&uuid)
            .ok_or(ErrorCode::UnknownSession)
    }
}

fn attached_next(
    clients: &HashMap<usize, Client>,
    owner: Option<usize>,
    uuid: Uuid,
) -> Option<u64> {
    let client = clients.get(&owner?).filter(|client| !client.broken)?;
    client
        .cursors
        .iter()
        .find(|cursor| cursor.uuid == uuid)
        .map(|cursor| cursor.next)
}

fn earlier(a: Option<Instant>, b: Option<Instant>) -> Option<Instant> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.min(b)),
        _ => a.or(b),
    }
}

fn error_text(code: ErrorCode) -> &'static str {
    match code {
        ErrorCode::InvalidArgument => "invalid request argument",
        ErrorCode::AlreadyExists => "session already exists",
        ErrorCode::UnknownSession => "unknown session",
        ErrorCode::NotRunning => "session is not running",
        ErrorCode::QueueFull => "PTY input queue is full",
        ErrorCode::Busy => "live sessions or another attachment prevent operation",
        ErrorCode::ProtocolMismatch => "incompatible daemon protocol",
        ErrorCode::TooLarge => "request or result exceeds size limit",
        ErrorCode::System => "PTY operation failed",
    }
}

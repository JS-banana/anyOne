//! The single kqueue driver: dispatch mailbox commands and service terminal readiness.
mod daemon;
pub(crate) mod kqueue;
mod runtime;
mod session;

#[cfg(test)]
mod bench;
#[cfg(test)]
pub(crate) mod daemon_fixture;
#[cfg(test)]
mod reconnect_tests;
#[cfg(test)]
mod tests;

use crate::{
    env,
    vt::{
        AnyoneTerminalTheme, Terminal,
        input::{KeyEncoder, PasteError},
    },
};
use anyoned::protocol::{ErrorCode, Message, Request, Size, Uuid};
pub(crate) use daemon::DaemonProcess;
use daemon::{FIRST_INPUT_REQUEST, Handshake, OutdatedPeer, Socket};
#[cfg(test)]
pub(crate) use runtime::TerminalNotification;
use runtime::{
    Access, AttachReply, Callback, Command, Input, ListMode, MOTION_QUEUE_LIMIT, Pointer,
    RemoteCallback, ResolvedSpawn, Screen, Shared, SpawnReply,
};
pub(crate) use runtime::{
    AttachFailure, PASTE_TEXT_LIMIT, RemoteEvent, RestartList, Spawn, SpawnError, Spawned,
    StatusChange, WRITE_LIMIT, utility_qos,
};
pub use runtime::{Error, Event, Runtime, Summary};
use session::{Catchup, DeferredInput, Redraw, Replay, Session};
use std::{
    collections::{HashMap, VecDeque},
    io,
    mem::{self, MaybeUninit},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const IO_BUDGET: usize = 64 * 1024;
const REDRAW_DELAY: Duration = Duration::from_millis(25);
// Longer than the daemon's two-second exec confirmation deadline.
const SPAWN_TIMEOUT: Duration = Duration::from_secs(5);
// Like fire-and-forget ID 0, but reserved for Restore so its errors can be counted.
const RESTORE_REQUEST: u32 = 2;

// A rejected click needs feedback, but only typing or pasting starts
// the user-input boundary for terminal notifications.
#[derive(Clone, Copy, PartialEq, Eq)]
enum InputSource {
    Passive,
    Keyboard,
    Pointer,
}

use crate::ffi::AnyoneOptionAsAlt;

struct PendingSpawn {
    deadline: Instant,
    uuid: Uuid,
    screen: Screen,
    size: Size,
    option_as_alt: AnyoneOptionAsAlt,
    reply: SpawnReply,
}

struct PendingAttach {
    uuid: Uuid,
    kind: AttachKind,
}

struct PendingList {
    mode: ListMode,
    deadline: Instant,
}

fn report_list(
    mode: ListMode,
    remote: Option<&RemoteCallback>,
    callback: &Callback,
    result: Result<&[anyoned::protocol::Session], Error>,
) {
    if let (Some(stage), Some(remote)) = (mode.restart_stage(), remote) {
        remote(RemoteEvent::DaemonRestartList(
            stage,
            result.map(<[_]>::to_vec),
        ));
    } else {
        callback(0, Event::Sessions(result));
    }
}

enum AttachKind {
    New {
        target: Size,
        option_as_alt: AnyoneOptionAsAlt,
        reply: AttachReply,
    },
    Recover(u64),
}

fn request_error(code: ErrorCode) -> Error {
    match code {
        ErrorCode::InvalidArgument | ErrorCode::TooLarge => Error::Invalid,
        ErrorCode::UnknownSession => Error::Unknown,
        ErrorCode::NotRunning => Error::NotRunning,
        ErrorCode::QueueFull => Error::QueueFull,
        ErrorCode::ProtocolMismatch => Error::DaemonIncompatible,
        code => {
            crate::diag::report(
                crate::diag::Stage::DaemonRequest,
                &format_args!("{code:?}"),
                None,
            );
            Error::System
        }
    }
}

fn home_error(error: env::Error) -> Error {
    crate::diag::report(crate::diag::Stage::Home, &format_args!("{error:?}"), None);
    Error::System
}

fn spawn_error(code: ErrorCode) -> Error {
    match code {
        ErrorCode::InvalidArgument | ErrorCode::TooLarge => Error::Invalid,
        code => {
            crate::diag::report(
                crate::diag::Stage::DaemonRequest,
                &format_args!("{code:?}"),
                None,
            );
            Error::System
        }
    }
}

struct Driver<'a> {
    shared: &'a Shared,
    sessions: HashMap<u64, Session>,
    remote: HashMap<Uuid, u64>,
    spawning: HashMap<u32, PendingSpawn>,
    listing: HashMap<u32, PendingList>,
    closing: HashMap<u32, (Uuid, u64, Instant)>,
    watches: HashMap<libc::pid_t, (Uuid, u64)>,
    remote_event: Option<Box<RemoteCallback>>,
    attaching: HashMap<u32, PendingAttach>,
    restore_errors: u64,
    send_activity_watermark: bool,
    socket: Option<Socket>,
    release_exited: bool,
    // At most one reservation under the workspace inventory barrier.
    // Request IDs have meaning only on the socket that issued them.
    reservation: Option<u32>,
    outdated_daemon: Option<(u64, OutdatedPeer)>,
    daemon_suspended: bool,
    home: Option<PathBuf>,
    executable: Option<PathBuf>,
    incompatible: bool,
    next_id: u64,
    keys: Option<KeyEncoder>,
    theme: AnyoneTerminalTheme,
}

impl<'a> Driver<'a> {
    fn new(
        shared: &'a Shared,
        executable: Option<PathBuf>,
        home: Option<PathBuf>,
        remote_event: Option<Box<RemoteCallback>>,
    ) -> Self {
        Self {
            shared,
            sessions: HashMap::new(),
            remote: HashMap::new(),
            spawning: HashMap::new(),
            listing: HashMap::new(),
            closing: HashMap::new(),
            watches: HashMap::new(),
            remote_event,
            attaching: HashMap::new(),
            restore_errors: 0,
            send_activity_watermark: false,
            socket: None,
            release_exited: false,
            reservation: None,
            outdated_daemon: None,
            daemon_suspended: false,
            home,
            executable,
            incompatible: false,
            next_id: 3,
            keys: KeyEncoder::new(),
            theme: AnyoneTerminalTheme::default(),
        }
    }

    fn allocate_id(&mut self) -> Result<u64, Error> {
        let id = self.next_id;
        self.next_id = id.checked_add(1).ok_or(Error::System)?;
        Ok(id)
    }

    fn request_id(&mut self) -> Result<u32, Error> {
        let id = self.allocate_id()?;
        if id >= u64::from(FIRST_INPUT_REQUEST) {
            return Err(Error::System);
        }
        Ok(id as u32)
    }

    fn terminal(size: Size, theme: &AnyoneTerminalTheme) -> Result<Terminal, Error> {
        let mut screen = Terminal::with_theme(size.cols, size.rows, theme).ok_or(Error::System)?;
        screen
            .resize(size.cols, size.rows, size.cell_w.into(), size.cell_h.into())
            .then_some(screen)
            .ok_or(Error::System)
    }

    fn prepare_spawn(
        &mut self,
        spec: Spawn,
        resolved: Option<ResolvedSpawn>,
    ) -> Result<(u32, Uuid, Screen, Vec<u8>), Error> {
        if self.daemon_suspended {
            return Err(Error::WouldBlock);
        }
        let id = self.request_id()?;
        let home = match &self.home {
            Some(home) => home.clone(),
            None => env::home().map_err(home_error)?,
        };
        let ResolvedSpawn { uuid, env, .. } = match resolved {
            Some(resolved) => resolved,
            None => {
                let uuid = new_uuid()?;
                let text = std::str::from_utf8(uuid.as_bytes()).map_err(|_| Error::System)?;
                ResolvedSpawn {
                    uuid,
                    env: env::launch_environment(&home, text),
                    option_as_alt: AnyoneOptionAsAlt::default(),
                }
            }
        };
        let utf8 = |arg: std::ffi::OsString| arg.into_string().map_err(|_| Error::Invalid);
        let vars = env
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
        let screen = Arc::new(Mutex::new(Self::terminal(spec.size, &self.theme)?));
        self.connect(&home, true)?;
        Ok((id, uuid, screen, frame))
    }

    fn connect(&mut self, home: &Path, launch: bool) -> Result<bool, Error> {
        if self.socket.is_none() {
            let stopping = || self.shared.inbox.lock().unwrap().stopping;
            let handshake = if launch || (self.remote_event.is_some() && self.executable.is_some())
            {
                daemon::connect(home, self.executable.as_deref(), launch, stopping)
            } else {
                daemon::connect_existing(home, stopping)
            }
            .map_err(|error| {
                if stopping() {
                    Error::Stopped
                } else {
                    daemon::connect_error(error)
                }
            })?;
            match handshake {
                Handshake::Ready(stream, outdated, release_exited) => {
                    let generation = outdated.as_ref().map(|_| self.allocate_id()).transpose()?;
                    self.socket =
                        Some(Socket::new(stream, &self.shared.queue).map_err(|error| {
                            crate::diag::report_io(crate::diag::Stage::DaemonSocket, &error);
                            Error::System
                        })?);
                    self.outdated_daemon = generation.zip(outdated);
                    self.release_exited = release_exited;
                    self.report_remote(RemoteEvent::DaemonConnected(generation, release_exited));
                }
                Handshake::Absent => return Ok(false),
                Handshake::ReplacementPending(error) => {
                    let generation = self.allocate_id()?;
                    self.outdated_daemon = None;
                    self.report_remote(RemoteEvent::DaemonReplacementPending(generation));
                    return Err(daemon::connect_error(error));
                }
                Handshake::Incompatible => return Err(Error::DaemonIncompatible),
                Handshake::Replace(_) => return Err(Error::System),
            }
        }
        Ok(true)
    }

    fn connect_for_control(&mut self, launch: bool, callback: &Callback) -> Result<bool, Error> {
        if self.daemon_suspended && self.socket.is_none() && !launch {
            return Err(Error::WouldBlock);
        }
        let home = self
            .home
            .clone()
            .map_or_else(env::home, Ok)
            .map_err(home_error)?;
        let result = self.connect(&home, launch);
        if result == Err(Error::DaemonIncompatible) {
            callback(0, Event::DaemonIncompatible);
        }
        result
    }

    fn list_sessions(&mut self, mode: ListMode, release: Vec<Uuid>, callback: &Callback) {
        let connected = match mode {
            ListMode::Observe => self.connect_for_control(false, callback),
            ListMode::BeforeRestart(_) if self.socket.is_none() => Err(Error::DaemonChanged),
            ListMode::BeforeRestart(generation) => match self.restart_needed(generation) {
                Ok(false) => {
                    self.report_remote(RemoteEvent::DaemonRestartReady(Ok(None)));
                    return;
                }
                result => result,
            },
            ListMode::AfterRestart => self
                .check_replacement()
                .and_then(|_| self.connect_for_control(true, callback)),
        };
        match connected {
            Ok(true) => match self.request_id() {
                Ok(request_id) => {
                    self.daemon_suspended |=
                        mode.restart_stage().is_some() && self.remote_event.is_some();
                    self.listing.insert(
                        request_id,
                        PendingList {
                            mode,
                            deadline: Instant::now() + Duration::from_secs(2),
                        },
                    );
                    // Never substitute Close: an older peer may still own
                    // live groups. Its ordinary List can prove absence only.
                    if self.release_exited && !release.is_empty() {
                        self.reservation = Some(request_id);
                        self.control(Request::ReserveExited {
                            request_id,
                            uuids: release,
                        });
                    } else {
                        self.control(Request::List { request_id });
                    }
                }
                Err(error) => report_list(mode, self.remote_event.as_deref(), callback, Err(error)),
            },
            Ok(false) if mode.restart_stage().is_some() => report_list(
                mode,
                self.remote_event.as_deref(),
                callback,
                Err(Error::System),
            ),
            Ok(false) => report_list(mode, self.remote_event.as_deref(), callback, Ok(&[])),
            Err(error) => report_list(mode, self.remote_event.as_deref(), callback, Err(error)),
        }
    }

    fn spawn(
        &mut self,
        spec: Spawn,
        resolved: Option<ResolvedSpawn>,
        reply: SpawnReply,
        callback: &Callback,
    ) {
        // A workspace launch is an explicit request. Recheck an incompatible
        // peer in case its sessions have since ended; the hello/shutdown guard
        // still prevents replacing a daemon with live sessions.
        if self.incompatible && resolved.is_none() {
            reply(Err(Error::DaemonIncompatible.into()));
            return;
        }
        let size = spec.size;
        let option_as_alt = resolved
            .as_ref()
            .map_or_else(AnyoneOptionAsAlt::default, |r| r.option_as_alt);
        match self.prepare_spawn(spec, resolved) {
            Ok((id, uuid, screen, frame)) => {
                self.incompatible = false;
                let deadline = Instant::now() + SPAWN_TIMEOUT;
                self.spawning.insert(
                    id,
                    PendingSpawn {
                        deadline,
                        uuid,
                        screen,
                        size,
                        option_as_alt,
                        reply,
                    },
                );
                self.socket
                    .as_mut()
                    .expect("spawn prepared a socket")
                    .spawn(id, frame, deadline);
            }
            Err(error) => {
                if error == Error::DaemonIncompatible {
                    self.incompatible = true;
                    callback(0, Event::DaemonIncompatible);
                }
                reply(Err(error.into()));
            }
        }
    }

    fn attach(
        &mut self,
        uuid: Uuid,
        target: Size,
        option_as_alt: AnyoneOptionAsAlt,
        reply: AttachReply,
        callback: &Callback,
    ) {
        let result = (|| {
            // The daemon does not send Detached when this same socket attaches
            // again. Keep one local handle per attachment.
            if self.remote.contains_key(&uuid) || self.attaching.values().any(|p| p.uuid == uuid) {
                return Err(Error::Invalid.into());
            }
            if !self
                .connect_for_control(false, callback)
                .map_err(AttachFailure::Connection)?
            {
                return Err(AttachFailure::Connection(Error::Unknown));
            }
            self.request_id().map_err(AttachFailure::from)
        })();
        match result {
            Ok(request_id) => {
                self.attaching.insert(
                    request_id,
                    PendingAttach {
                        uuid,
                        kind: AttachKind::New {
                            target,
                            option_as_alt,
                            reply,
                        },
                    },
                );
                self.control(Request::Attach {
                    request_id,
                    uuid,
                    from: 0,
                });
            }
            Err(error) => {
                self.reply_attach(reply, Err(error));
            }
        }
    }

    fn attached(&mut self, message: Message, callback: &Callback) {
        let Message::Attached {
            request_id,
            uuid,
            pid,
            size,
            start,
            end,
            truncated,
            restore,
            exit,
        } = message
        else {
            unreachable!("attached handles only Attached frames");
        };
        let Some(pending) = self.attaching.remove(&request_id) else {
            return;
        };
        let result = (|| {
            if uuid != pending.uuid || pid <= 1 || !size.valid() || start > end {
                return Err(Error::System);
            }
            let (id, mut new) = match &pending.kind {
                AttachKind::New {
                    target,
                    option_as_alt,
                    reply,
                } => {
                    let mut terminal = Self::terminal(size, &self.theme)?;
                    terminal.render_paused = true;
                    let mut session =
                        Session::new(Some(uuid), Arc::new(Mutex::new(terminal)), *target);
                    session.option_as_alt = *option_as_alt;
                    if let AttachReply::Workspace(ticket) = reply {
                        session.attach_ticket = Some(*ticket);
                    }
                    session.user_input();
                    (u64::from(request_id), Some(session))
                }
                AttachKind::Recover(id) => {
                    // Lagged already installed a fresh (and still empty) VT.
                    let session = self.sessions.get(id).ok_or(Error::Unknown)?;
                    if !session.screen.lock().unwrap().resize(
                        size.cols,
                        size.rows,
                        size.cell_w.into(),
                        size.cell_h.into(),
                    ) {
                        return Err(Error::System);
                    }
                    (*id, None)
                }
            };
            let session = new
                .as_mut()
                .unwrap_or_else(|| self.sessions.get_mut(&id).expect("recovering session"));
            session.remote = Some(uuid);
            session.recovering = false;
            session.write_closed = exit.is_some();
            session.stream_offset = start;
            session.catchup = Some(Catchup {
                end,
                truncated,
                size,
                inputs: Vec::new(),
            });
            if truncated && !restore.is_empty() {
                session.feed_replay(&restore);
            }
            if let Some(session) = new {
                self.register(id, session);
            } else if let Some(access) = self.shared.inbox.lock().unwrap().sessions.get_mut(&id) {
                access.writable = exit.is_none();
            }
            self.remote.insert(uuid, id);
            Ok(id)
        })();
        match result {
            Ok(id) => {
                if let AttachKind::New { reply, .. } = pending.kind {
                    self.reply_attach(reply, Ok(id));
                }
                if start == end {
                    self.finish_replay(id, callback);
                }
            }
            Err(error) => {
                if uuid == pending.uuid {
                    self.control(Request::Detach {
                        request_id: 0,
                        uuid,
                    });
                }
                self.attach_failed(pending.kind, error.into());
            }
        }
    }

    fn reply_attach(&self, reply: AttachReply, result: Result<u64, AttachFailure>) {
        match reply {
            AttachReply::Blocking(reply) => {
                let _ = reply.send(result.map_err(Error::from));
            }
            AttachReply::Workspace(ticket) => {
                self.report_remote(RemoteEvent::AttachResult(ticket, result))
            }
        }
    }

    fn attach_failed(&mut self, kind: AttachKind, error: AttachFailure) {
        match kind {
            AttachKind::New { reply, .. } => self.reply_attach(reply, Err(error)),
            AttachKind::Recover(id) => self.disconnect_session(id),
        }
    }

    fn cancel_attach(&mut self, ticket: u64) {
        let pending = self.attaching.iter().find_map(|(&id, pending)| {
            matches!(pending.kind, AttachKind::New { reply: AttachReply::Workspace(active), .. } if active == ticket).then_some(id)
        });
        let uuid = if let Some(id) = pending {
            self.attaching.remove(&id).map(|pending| pending.uuid)
        } else if let Some(id) = self
            .sessions
            .iter()
            .find_map(|(&id, session)| (session.attach_ticket == Some(ticket)).then_some(id))
        {
            self.shared.inbox.lock().unwrap().sessions.remove(&id);
            self.remove_session(id)
        } else {
            None
        };
        if let Some(uuid) = uuid {
            if let Some(socket) = &mut self.socket {
                socket.discard_input(uuid);
            }
            // Attach and Detach are ordered on this socket. Ignore a late
            // Attached or trailing Output for the cancelled request.
            self.control(Request::Detach {
                request_id: 0,
                uuid,
            });
        }
    }

    fn lagged(&mut self, uuid: Uuid, at: u64) {
        let Some(&id) = self.remote.get(&uuid) else {
            return;
        };
        let prepared = self.request_id().and_then(|request_id| {
            let mut terminal = Self::terminal(self.sessions[&id].target, &self.theme)?;
            terminal.render_paused = true;
            Ok((request_id, Arc::new(Mutex::new(terminal))))
        });
        let mut inbox = self.shared.inbox.lock().unwrap();
        let Some(access) = inbox.sessions.get_mut(&id) else {
            // Runtime::close removes Access before the IO thread sees Close.
            // Preserve the UUID so that queued command can still close it.
            return;
        };
        let Ok((request_id, screen)) = prepared else {
            drop(inbox);
            self.disconnect_session(id);
            return;
        };
        access.writable = false;
        access.pending = 0;
        access.screen = Arc::clone(&screen);
        inbox.commands.retain(|cmd| !cmd.discard_lagged_input(id));
        drop(inbox);

        self.unlink_remote(id);
        self.sessions
            .get_mut(&id)
            .expect("remote session registered")
            .reset_for_attach(screen);
        self.report_remote(RemoteEvent::ReplayReset(id));
        self.attaching.insert(
            request_id,
            PendingAttach {
                uuid,
                kind: AttachKind::Recover(id),
            },
        );
        self.control(Request::Attach {
            request_id,
            uuid,
            from: at,
        });
    }

    fn detached(&mut self, uuid: Uuid, callback: &Callback) {
        let Some(&id) = self.remote.get(&uuid) else {
            return;
        };
        self.unlink_remote(id);
        let s = self
            .sessions
            .get_mut(&id)
            .expect("remote session registered");
        if s.summary.exit.is_none() {
            s.disconnected_screen(self.shared, id);
            callback(id, Event::Detached);
        }
    }

    fn finish_replay(&mut self, id: u64, callback: &Callback) {
        let s = self.sessions.get_mut(&id).expect("replaying session");
        let catchup = s.catchup.take().expect("replay boundary reached");
        s.advance_user_input_boundary();
        s.publish_replay_end(id, catchup.truncated, callback);
        for input in catchup.inputs {
            match input {
                DeferredInput::Write(bytes, user) => self.write(id, bytes, user),
                DeferredInput::Encode(input) => self.input(id, input),
            }
        }
        let s = self.sessions.get_mut(&id).expect("replaying session");
        let target = s.target;
        if !s.write_closed && s.screen.lock().unwrap().alternate_screen() {
            s.redraw = Some(Redraw::WhenVisible(catchup.size));
            self.redraw_if_visible(id);
        } else if catchup.size != target {
            self.resize(id, target);
        }
        let s = self.sessions.get_mut(&id).expect("replaying session");
        s.finish_replay_render();
        s.mark_restore_pending();
    }

    fn redraw_if_visible(&mut self, id: u64) {
        let s = self
            .sessions
            .get_mut(&id)
            .expect("redraw session registered");
        if !s.visible || s.write_closed || !matches!(s.redraw, Some(Redraw::WhenVisible(_))) {
            return;
        }
        let Some(Redraw::WhenVisible(size)) = s.redraw.take() else {
            unreachable!()
        };
        let target = s.target;
        if (size.cols, size.rows) != (target.cols, target.rows) {
            self.resize(id, target);
            return;
        }
        if size != target && s.resize(self.shared, id, target).is_err() {
            self.disconnect_session(id);
            return;
        }
        // Live output may have switched back to the primary screen while
        // hidden. Sync local pixel size above, but don't kick a same-grid PTY.
        if !s.screen.lock().unwrap().alternate_screen() {
            return;
        }
        let Some(uuid) = s.remote else { return };
        let Ok(request_id) = self.request_id() else {
            return;
        };
        let s = self
            .sessions
            .get_mut(&id)
            .expect("redraw session registered");
        s.redraw = Some(Redraw::Waiting(request_id));
        s.dirty_due = None;
        s.screen.lock().unwrap().render_paused = true;
        let cols = if target.cols == 1 { 2 } else { target.cols - 1 };
        let size = Size {
            cols,
            cell_w: target.cell_w.min(u16::MAX / cols),
            ..target
        };
        self.control(Request::Resize {
            request_id,
            uuid,
            size,
        });
    }

    fn redraw_reply(&mut self, request_id: u32, ok: bool) {
        if request_id != 0
            && let Some(s) = self
                .sessions
                .values_mut()
                .find(|s| matches!(s.redraw, Some(Redraw::Waiting(id)) if id == request_id))
        {
            if ok {
                // Measure from the daemon's TIOCSWINSZ acknowledgment, not
                // enqueue time: a busy socket must not collapse the interval.
                s.redraw = Some(Redraw::RestoreAt(Instant::now() + REDRAW_DELAY));
            } else {
                s.cancel_redraw();
            }
        }
    }

    fn output(&mut self, uuid: Uuid, offset: u64, bytes: &[u8], callback: &Callback) {
        let Some(&id) = self.remote.get(&uuid) else {
            return;
        };
        let s = self
            .sessions
            .get_mut(&id)
            .expect("remote session registered");
        let Some(next) = offset
            .checked_add(bytes.len() as u64)
            .filter(|_| offset == s.stream_offset)
        else {
            self.control(Request::Detach {
                request_id: 0,
                uuid,
            });
            self.disconnect_session(id);
            return;
        };
        let mut live = bytes;
        if let Some(catchup) = &s.catchup {
            let end = catchup.end;
            let split = (end - offset).min(bytes.len() as u64) as usize;
            let (history, rest) = bytes.split_at(split);
            s.feed_replay(history);
            s.stream_offset += split as u64;
            if s.stream_offset != end {
                if split != 0 && s.attach_ticket.is_some() {
                    self.report_remote(RemoteEvent::ReplayProgress(id, Instant::now()));
                }
                return;
            }
            self.finish_replay(id, callback);
            live = rest;
        }
        if self.remote.contains_key(&uuid) {
            let s = self
                .sessions
                .get_mut(&id)
                .expect("remote session registered");
            if !live.is_empty() {
                let start = next - live.len() as u64;
                let split = if s.first_user_write_ack.is_some() && !s.summary.has_user_input {
                    s.user_input_offset.map_or(live.len(), |boundary| {
                        boundary.saturating_sub(start).min(live.len() as u64) as usize
                    })
                } else {
                    0
                };
                let (before, after) = live.split_at(split);
                if !before.is_empty() {
                    let effects = s.feed(before);
                    s.apply_effects(self.shared, id, effects, true);
                }
                s.stream_offset = start + split as u64;
                s.advance_user_input_boundary();
                if !after.is_empty() {
                    let effects = s.feed(after);
                    s.apply_effects(self.shared, id, effects, true);
                }
                s.stream_offset = next;
                s.mark_restore_pending();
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
                    if uuid == pending.uuid && pid > 1 && Instant::now() < pending.deadline {
                        let mut session = Session::new(Some(uuid), pending.screen, pending.size);
                        session.option_as_alt = pending.option_as_alt;
                        self.register(id, session);
                        self.remote.insert(uuid, id);
                        (pending.reply)(Ok(Spawned {
                            id,
                            uuid: *uuid.as_bytes(),
                            pid,
                            at: Instant::now(),
                        }));
                    } else {
                        (pending.reply)(Err(SpawnError::Uncertain));
                    }
                }
            }
            Message::Sessions {
                request_id,
                sessions,
            } => {
                if let Some(pending) = self.listing.remove(&request_id) {
                    report_list(
                        pending.mode,
                        self.remote_event.as_deref(),
                        callback,
                        Ok(&sessions),
                    );
                } else if let Some(s) = self.take_input_fence(request_id) {
                    if let Some(remote) =
                        sessions.iter().find(|remote| Some(remote.uuid) == s.remote)
                    {
                        s.user_input_offset = Some(remote.tail.max(s.stream_offset));
                        s.advance_user_input_boundary();
                    } else {
                        s.allow_input_fallback();
                    }
                }
            }
            Message::Ok {
                request_id: RESTORE_REQUEST,
            } => (),
            Message::Ok { request_id } => {
                if self.closing.remove(&request_id).is_none() {
                    self.redraw_reply(request_id, true);
                }
            }
            Message::Error {
                request_id: RESTORE_REQUEST,
                ..
            } => {
                self.restore_errors = self.restore_errors.saturating_add(1);
            }
            Message::Error {
                request_id, code, ..
            } => {
                if let Some((uuid, ticket, _)) = self.closing.remove(&request_id) {
                    if code == ErrorCode::UnknownSession {
                        self.report_remote(RemoteEvent::CloseUnknown(uuid, ticket));
                    }
                    return;
                }
                if request_id >= FIRST_INPUT_REQUEST {
                    if let Some((uuid, released, user)) = self
                        .socket
                        .as_mut()
                        .and_then(|s| s.reject_input(request_id))
                    {
                        self.release_input(uuid, released);
                        if user
                            && let Some(id) = self.remote.get(&uuid)
                            && let Some(session) = self.sessions.get_mut(id)
                        {
                            session.reject_input();
                        }
                    }
                    return;
                }
                self.redraw_reply(request_id, false);
                if let Some(pending) = self.listing.remove(&request_id) {
                    let error = request_error(code);
                    if error == Error::DaemonIncompatible {
                        callback(0, Event::DaemonIncompatible);
                    }
                    report_list(
                        pending.mode,
                        self.remote_event.as_deref(),
                        callback,
                        Err(error),
                    );
                }
                if let Some(s) = self.take_input_fence(request_id) {
                    s.allow_input_fallback();
                }
                if let Some(pending) = self.spawning.remove(&request_id) {
                    (pending.reply)(Err(SpawnError::Rejected(spawn_error(code))));
                }
                if let Some(pending) = self.attaching.remove(&request_id) {
                    let error = request_error(code);
                    if error == Error::DaemonIncompatible {
                        callback(0, Event::DaemonIncompatible);
                    }
                    let failure = if code == ErrorCode::UnknownSession {
                        AttachFailure::UnknownSession
                    } else {
                        error.into()
                    };
                    self.attach_failed(pending.kind, failure);
                }
            }
            message @ Message::Attached { .. } => self.attached(message, callback),
            Message::Output {
                uuid,
                offset,
                bytes,
            } => self.output(uuid, offset, &bytes, callback),
            Message::InputFlushed { uuid, bytes } => {
                if let Some(socket) = &mut self.socket {
                    let (released, user_written) = socket.acknowledge_input(uuid, bytes as usize);
                    self.release_input(uuid, released);
                    if user_written
                        && let Some(session) = self
                            .remote
                            .get(&uuid)
                            .and_then(|id| self.sessions.get_mut(id))
                        && !session.summary.has_user_input
                    {
                        session
                            .first_user_write_ack
                            .get_or_insert_with(Instant::now);
                        if self.remote_event.is_none() {
                            session.allow_input_fallback();
                        } else {
                            session.confirm_user_input_boundary();
                        }
                    }
                }
            }
            Message::Lagged { uuid, at } => self.lagged(uuid, at),
            Message::Detached { uuid } => self.detached(uuid, callback),
            Message::Exit { uuid, exit } => {
                if let Some(&id) = self.remote.get(&uuid)
                    && let Some(session) = self.sessions.get_mut(&id)
                {
                    if session.catchup.is_some() {
                        // The daemon sends Exit only after the replay and all
                        // subsequent output. Avoid stranding deferred input.
                        self.control(Request::Detach {
                            request_id: 0,
                            uuid,
                        });
                        self.disconnect_session(id);
                        return;
                    }
                    if session.input_fence.is_some() {
                        session.allow_input_fallback();
                    }
                    session.exited(self.shared, id, exit);
                    if self.remote_event.is_some() {
                        // Workspace state needs the authoritative exit before
                        // the next inventory can retire a closing session.
                        session.publish_summary(id, callback);
                    }
                    if let Some(socket) = &mut self.socket {
                        socket.forget_input(uuid);
                    }
                }
            }
            _ => (),
        }
    }

    fn release_input(&self, uuid: Uuid, bytes: usize) {
        if bytes != 0
            && let Some(&id) = self.remote.get(&uuid)
            && let Some(access) = self.shared.inbox.lock().unwrap().sessions.get_mut(&id)
            && access.writable
        {
            access.pending = access.pending.saturating_sub(bytes);
        }
    }

    fn take_input_fence(&mut self, request: u32) -> Option<&mut Session> {
        let s = self
            .sessions
            .values_mut()
            .find(|s| s.input_fence.is_some_and(|(id, _)| id == request))?;
        s.input_fence_deadline(Instant::now())?;
        s.input_fence = None;
        Some(s)
    }

    fn expire_spawns(&mut self, callback: &Callback) {
        if self.spawning.is_empty() {
            return;
        }
        let now = Instant::now();
        let mut partial = false;
        for (request, pending) in self.spawning.extract_if(|_, p| p.deadline <= now) {
            if let Some(socket) = &mut self.socket {
                partial |= !socket.cancel_spawn(request);
            }
            (pending.reply)(Err(SpawnError::Uncertain));
        }
        if partial {
            self.disconnect(callback);
        }
    }

    fn disconnect(&mut self, callback: &Callback) {
        self.reservation = None;
        if self.socket.take().is_some() {
            // Invalidate the workspace inventory before waking request waiters.
            self.report_remote(RemoteEvent::Disconnected);
        }
        for (_, pending) in self.listing.drain() {
            report_list(
                pending.mode,
                self.remote_event.as_deref(),
                callback,
                Err(Error::System),
            );
        }
        self.closing.clear();
        for (_, pending) in self.spawning.drain() {
            (pending.reply)(Err(SpawnError::Uncertain));
        }
        for pending in mem::take(&mut self.attaching).into_values() {
            self.attach_failed(pending.kind, AttachFailure::Connection(Error::System));
        }
        for id in mem::take(&mut self.remote).into_values() {
            self.disconnect_session(id);
        }
    }

    fn restart_peer(&self, generation: u64) -> Result<&OutdatedPeer, Error> {
        self.outdated_daemon
            .as_ref()
            .filter(|(id, _)| *id == generation)
            .map(|(_, peer)| peer)
            .ok_or(Error::DaemonChanged)
    }

    fn check_replacement(&self) -> Result<String, Error> {
        self.executable
            .as_deref()
            .and_then(|binary| daemon::replacement_version(binary).ok())
            .ok_or(Error::DaemonExecutableUnavailable)
    }

    fn restart_needed(&mut self, generation: u64) -> Result<bool, Error> {
        let installed = self.check_replacement()?;
        let peer = self.restart_peer(generation)?;
        if self.socket.is_some() && peer.version == installed {
            self.outdated_daemon = None;
            self.report_remote(RemoteEvent::DaemonUpdateAvailable(None));
            return Ok(false);
        }
        Ok(true)
    }

    fn suspend_daemon(&mut self, generation: u64, callback: &Callback) {
        let result = self.restart_needed(generation).and_then(|needed| {
            if !needed {
                return Ok(None);
            }
            let peer = self.restart_peer(generation)?;
            let process = peer
                .process
                .or_else(|| self.socket.as_ref()?.peer_process(peer.pid));
            process.map(Some).ok_or(Error::DaemonProcessUnavailable)
        });
        if matches!(result, Ok(Some(_))) {
            self.daemon_suspended = true;
            self.disconnect(callback);
        }
        self.report_remote(RemoteEvent::DaemonRestartReady(result));
    }

    fn report_remote(&self, event: RemoteEvent) {
        if let Some(callback) = &self.remote_event {
            callback(event);
        }
    }

    // v1 only sends Exit to the attachment owner. A one-shot process watch
    // tells the workspace when to ask List for the authoritative exit status.
    fn watch_exit(&mut self, uuid: Uuid, pid: libc::pid_t) {
        if self.watches.get(&pid).is_some_and(|&(old, _)| old == uuid) {
            return;
        }
        let Ok(token) = self.allocate_id() else {
            self.report_remote(RemoteEvent::WatchFailed(uuid));
            return;
        };
        match self.shared.queue.change(kqueue::event(
            pid as usize,
            libc::EVFILT_PROC,
            libc::EV_ADD | libc::EV_ONESHOT,
            libc::NOTE_EXIT,
            0,
            token,
        )) {
            Ok(()) => {
                self.watches.insert(pid, (uuid, token));
            }
            Err(error) if error.raw_os_error() == Some(libc::ESRCH) => {
                self.report_remote(RemoteEvent::ProcessEnded(uuid));
            }
            Err(_) => self.report_remote(RemoteEvent::WatchFailed(uuid)),
        }
    }

    fn unlink_remote(&mut self, id: u64) {
        if let Some(uuid) = self.sessions.get_mut(&id).and_then(|s| s.remote.take()) {
            self.remote.remove(&uuid);
            if let Some(socket) = &mut self.socket {
                socket.discard_input(uuid);
            }
        }
    }

    fn disconnect_session(&mut self, id: u64) {
        self.unlink_remote(id);
        if let Some(session) = self.sessions.get_mut(&id) {
            session.disconnect(self.shared, id);
        }
    }

    fn replay(&mut self, bytes: Vec<u8>, size: Size) -> Result<u64, Error> {
        let id = self.allocate_id()?;
        let screen = Arc::new(Mutex::new(Self::terminal(size, &self.theme)?));
        let mut session = Session::new(None, screen, size);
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
                last_program_report: None,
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
        let mut last_delivery = None;
        #[cfg(test)]
        let mut timer_woke = false;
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
                        Command::Close(_) | Command::CloseRemote(..) => self.command(cmd, callback),
                        Command::ListSessions(mode, _) => {
                            report_list(
                                mode,
                                self.remote_event.as_deref(),
                                callback,
                                Err(Error::Stopped),
                            );
                        }
                        _ => (),
                    }
                }
                for (_, pending) in self.listing.drain() {
                    report_list(
                        pending.mode,
                        self.remote_event.as_deref(),
                        callback,
                        Err(Error::Stopped),
                    );
                }
                if let Some(mut socket) = self.socket.take() {
                    socket.finish_closes(&self.shared.queue);
                }
                return Ok(());
            }
            // Expire before accepting a late reply or writing a queued Spawn.
            self.expire_spawns(callback);
            self.read_socket(read, callback);
            for cmd in commands.drain(..) {
                self.command(cmd, callback);
            }
            if let Some(socket) = &mut self.socket
                && let Err(error) = socket.send_round(&self.shared.queue, write)
            {
                crate::diag::report_io(crate::diag::Stage::DaemonWrite, &error);
                self.disconnect(callback);
            }
            let now = Instant::now();
            self.listing.retain(|_, pending| {
                if now >= pending.deadline {
                    report_list(
                        pending.mode,
                        self.remote_event.as_deref(),
                        callback,
                        Err(Error::System),
                    );
                    false
                } else {
                    true
                }
            });
            self.closing.retain(|_, (_, _, deadline)| *deadline > now);
            let mut next = self
                .listing
                .values()
                .map(|pending| pending.deadline)
                .chain(self.spawning.values().map(|pending| pending.deadline))
                .chain(self.closing.values().map(|(_, _, deadline)| *deadline))
                .min();
            let mut precise = false;
            let mut replay_pending = false;
            let mut control_queued = false;
            let mut oldest_pending = None;
            let mut newest_delivery = last_delivery;
            for (&id, s) in &mut self.sessions {
                next = next.into_iter().chain(s.input_fence_deadline(now)).min();
                if let Some(Redraw::RestoreAt(due)) = s.redraw {
                    if Instant::now() >= due {
                        s.cancel_redraw();
                        if let Some(uuid) = s.remote {
                            queue_control(
                                &mut self.socket,
                                Request::Resize {
                                    request_id: 0,
                                    uuid,
                                    size: s.target,
                                },
                            );
                            control_queued = true;
                        }
                    } else {
                        next = next.into_iter().chain(Some(due)).min();
                        precise = true;
                    }
                }
                s.replay_round(self.shared, id);
                let (deadline, restore) = s.tick(id, callback, Instant::now());
                if let Some(restore) = restore {
                    #[cfg(test)]
                    let Request::Restore { at, .. } = &restore else {
                        unreachable!("session tick can only queue Restore")
                    };
                    #[cfg(test)]
                    let at = *at;
                    queue_control(&mut self.socket, restore);
                    control_queued = true;
                    #[cfg(test)]
                    if let Some(observer) = &self.shared.inbox.lock().unwrap().restore_observer {
                        let _ = observer.send(runtime::RestoreQueued { id, at, timer_woke });
                    }
                }
                next = next.into_iter().chain(deadline).min();
                precise |= s.dirty_due.is_some();
                replay_pending |= s.replay.is_some();
                if self.remote_event.is_some() {
                    oldest_pending = oldest_pending.into_iter().chain(s.pending_activity()).min();
                    newest_delivery = newest_delivery.max(s.last_summary);
                }
            }
            if self.remote_event.is_some()
                && (std::mem::take(&mut self.send_activity_watermark)
                    || newest_delivery > last_delivery)
            {
                last_delivery = newest_delivery;
                self.report_remote(RemoteEvent::ActivityDelivered(
                    oldest_pending.unwrap_or_else(Instant::now),
                ));
            }
            // Darwin's normal utility-QoS timer coalescing can turn a 4 ms
            // visible echo wake into tens of ms. Keep the existing coalescing
            // for other work when no visible render deadline is pending.
            let next = next.map(|due| (due, precise));
            if armed != next {
                self.shared.queue.timer(next)?;
                armed = next;
            }
            // Worker-generated replies use the same mailbox without waking
            // this thread. If it has local work, collect other readiness
            // nonblocking before the next round; idle waits still block.
            let has_local_work = control_queued
                || replay_pending
                || self.socket.as_ref().is_some_and(Socket::has_buffered)
                || !self.shared.inbox.lock().unwrap().commands.is_empty();
            (read, write) = (false, false);
            #[cfg(test)]
            {
                timer_woke = false;
            }
            for ev in self.shared.queue.wait(&mut events, has_local_work)? {
                match ev.filter {
                    libc::EVFILT_TIMER => {
                        armed = None;
                        #[cfg(test)]
                        {
                            timer_woke = true;
                        }
                    }
                    libc::EVFILT_READ => read = true,
                    libc::EVFILT_WRITE => write = true,
                    libc::EVFILT_PROC => {
                        let pid = ev.ident as libc::pid_t;
                        if let Some(&(uuid, token)) = self.watches.get(&pid)
                            && ev.udata.addr() as u64 == token
                        {
                            self.watches.remove(&pid);
                            if ev.flags & libc::EV_ERROR != 0 {
                                self.report_remote(RemoteEvent::WatchFailed(uuid));
                            } else {
                                self.report_remote(RemoteEvent::ProcessEnded(uuid));
                            }
                        }
                    }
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
                Err(error) => {
                    crate::diag::report_io(crate::diag::Stage::DaemonRead, &error);
                    self.disconnect(callback);
                }
            }
        }
    }

    fn write(&mut self, id: u64, bytes: Vec<u8>, user: bool) {
        if let Some(s) = self.sessions.get_mut(&id).filter(|s| !s.write_closed) {
            if let Some(catchup) = &mut s.catchup {
                catchup.inputs.push(DeferredInput::Write(bytes, user));
            } else {
                let source = if user {
                    InputSource::Keyboard
                } else {
                    InputSource::Passive
                };
                self.queue_input(id, bytes, source, false);
            }
        }
    }

    fn input(&mut self, id: u64, input: Input) {
        if let Some(s) = self.sessions.get_mut(&id)
            && !s.write_closed
            && let Some(catchup) = &mut s.catchup
        {
            catchup.inputs.push(DeferredInput::Encode(input));
            return;
        }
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
            let _ = reply.send(
                result.map(|bytes| self.queue_input(id, bytes, InputSource::Keyboard, false)),
            );
        } else if let Ok(s) = session {
            let source = match &input {
                Input::Focus(_) => InputSource::Passive,
                _ => InputSource::Keyboard,
            };
            let submitted = matches!(
                &input, Input::Key(key)
                    if key.action != 0 && !key.composing && matches!(key.key_code, 36 | 76)
            );
            let (bytes, changed) = {
                let mut terminal = s.screen.lock().unwrap();
                let changed = matches!(&input, Input::Text(_))
                    || matches!(&input, Input::Key(key) if key.resets_view());
                let changed = changed && terminal.reset_input_view();
                let bytes = match input {
                    Input::Key(key) => self
                        .keys
                        .as_mut()
                        .and_then(|encoder| encoder.key(&terminal, &key, s.option_as_alt)),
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
                self.queue_input(id, bytes, source, submitted);
            } else if source == InputSource::Keyboard {
                s.reject_input();
            }
        }
    }

    fn pointer(&mut self, id: u64, pointer: Pointer, reserved: usize) {
        let Some(s) = self.sessions.get_mut(&id) else {
            return;
        };
        // Selection and local scrolling are still usable, but don't report
        // pointer events using partly restored modes.
        let writable = !s.write_closed && s.catchup.is_none();
        let source = match &pointer {
            Pointer::Mouse(mouse) if mouse.action == crate::ffi::ANYONE_MOUSE_MOTION => {
                InputSource::Passive
            }
            _ => InputSource::Pointer,
        };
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
        if !s.write_closed {
            match s.encoded_write(self.shared, id, reserved, Ok(bytes)) {
                Ok(bytes) => self.queue_input(id, bytes, source, false),
                Err(_) if source == InputSource::Pointer => s.reject_input(),
                Err(_) => {}
            }
        }
    }

    fn set_theme(&mut self, theme: AnyoneTerminalTheme) {
        if self.theme == theme {
            return;
        }
        self.theme = theme;
        // Spawn allocates the terminal before the daemon acknowledges the
        // child. Attach and lag recovery allocate with the current theme.
        for pending in self.spawning.values() {
            if !pending.screen.lock().unwrap().set_theme(&theme) {
                crate::diag::report(crate::diag::Stage::TerminalColors, &"before spawn", None);
            }
        }
        let now = Instant::now();
        for session in self.sessions.values_mut() {
            if session.screen.lock().unwrap().set_theme(&theme) {
                session.visual_change(now);
            } else {
                crate::diag::report(crate::diag::Stage::TerminalColors, &"update", None);
            }
        }
    }

    fn resize(&mut self, id: u64, size: Size) {
        if let Some(s) = self.sessions.get_mut(&id) {
            s.target = size;
            if s.replaying() || matches!(s.redraw, Some(Redraw::WhenVisible(_))) {
                return;
            }
            s.cancel_redraw();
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

    fn command(&mut self, cmd: Command, callback: &Callback) {
        match cmd {
            Command::Spawn(spec, resolved, reply) => self.spawn(spec, resolved, reply, callback),
            Command::ListSessions(mode, release) => self.list_sessions(mode, release, callback),
            Command::SuspendDaemon(generation) => self.suspend_daemon(generation, callback),
            Command::UnsuspendDaemon => self.daemon_suspended = false,
            Command::Attach(uuid, size, option, reply) => {
                self.attach(uuid, size, option, reply, callback)
            }
            Command::CancelAttach(ticket) => self.cancel_attach(ticket),
            Command::ActivityWatermark => self.send_activity_watermark = true,
            Command::Replay(bytes, size, reply) => {
                let _ = reply.send(self.replay(bytes, size));
            }
            Command::Write(id, bytes, user) => self.write(id, bytes, user),
            Command::Input(id, input) => self.input(id, input),
            Command::Pointer(id, pointer, reserved) => self.pointer(id, pointer, reserved),
            Command::SelectionBarrier(ready) => {
                let _ = ready.send(());
            }
            Command::Theme(theme) => self.set_theme(theme),
            Command::Resize(id, size) => {
                // A host rebind repeats the window size. Internal replay/redraw
                // calls still force resize: the PTY can be at a different size
                // than the saved target while those paths catch up.
                if self.sessions.get(&id).is_some_and(|s| s.target != size) {
                    self.resize(id, size);
                }
            }
            Command::Visible(id, visible) => {
                if let Some(s) = self.sessions.get_mut(&id)
                    && s.visible != visible
                {
                    s.visible = visible;
                    if visible {
                        s.dirty(Instant::now(), true);
                        self.redraw_if_visible(id);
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
            Command::Close(id) | Command::Release(id) => {
                if let Some(uuid) = self.remove_session(id) {
                    if matches!(cmd, Command::Close(_)) {
                        if let Some(socket) = &mut self.socket {
                            socket.close(uuid, 0);
                        }
                    } else {
                        if let Some(socket) = &mut self.socket {
                            socket.discard_input(uuid);
                        }
                        self.control(Request::Detach {
                            request_id: 0,
                            uuid,
                        });
                    }
                }
            }
            Command::RetireExited(uuid) => {
                // These orphaned records are already absent from the live
                // model. Queue both frames on this connection only. A failed
                // reservation makes its matching commit a no-op. Never send
                // Close, or reconnect a stale cleanup to another daemon.
                if self.release_exited
                    && self.socket.is_some()
                    && let Ok(request_id) = self.request_id()
                {
                    self.control(Request::ReserveExited {
                        request_id,
                        uuids: vec![uuid],
                    });
                    self.control(Request::ResolveExited {
                        request_id: 0,
                        reservation: request_id,
                        commit: true,
                    });
                }
            }
            Command::ResolveExited(commit) => {
                if let Some(reservation) = self.reservation.take() {
                    self.control(Request::ResolveExited {
                        request_id: 0,
                        reservation,
                        commit,
                    });
                }
            }
            Command::WatchExit(uuid, pid) => self.watch_exit(uuid, pid),
            Command::CloseRemote(uuid, ticket) => {
                if let Some(&id) = self.remote.get(&uuid)
                    && let Some(s) = self.sessions.get_mut(&id)
                {
                    s.end_writes(self.shared, id);
                }
                if self.connect_for_control(false, callback) == Ok(true) {
                    let request_id = ticket
                        .and_then(|ticket| {
                            let request_id = self.request_id().ok()?;
                            self.closing.insert(
                                request_id,
                                (uuid, ticket, Instant::now() + Duration::from_secs(2)),
                            );
                            Some(request_id)
                        })
                        .unwrap_or(0);
                    self.socket.as_mut().unwrap().close(uuid, request_id);
                }
            }
        }
    }

    fn remove_session(&mut self, id: u64) -> Option<Uuid> {
        let mut s = self.sessions.remove(&id)?;
        s.cancel_replay();
        let uuid = s.remote.or_else(|| {
            let (&request_id, _) = self.attaching.iter().find(|(_, pending)| {
                matches!(pending.kind, AttachKind::Recover(recovering) if recovering == id)
            })?;
            // A reply already on the wire must not register this ID again.
            self.attaching
                .remove(&request_id)
                .map(|pending| pending.uuid)
        })?;
        self.remote.remove(&uuid);
        Some(uuid)
    }

    fn control(&mut self, request: Request) {
        queue_control(&mut self.socket, request);
    }

    fn queue_input(&mut self, id: u64, bytes: Vec<u8>, source: InputSource, enter: bool) {
        if bytes.is_empty() {
            return;
        }
        let user = source == InputSource::Keyboard;
        // Keep this workspace-only hint off the 4Hz summary clock. An
        // input must never delay the next status, title or exit callback.
        if user
            && self.remote_event.is_some()
            && (enter || matches!(bytes.last(), Some(b'\r' | b'\n')))
            && self
                .sessions
                .get_mut(&id)
                .unwrap()
                .take_submit_hint(Instant::now())
        {
            self.report_remote(RemoteEvent::InputSubmitted(id));
        }
        let s = &self.sessions[&id];
        let Some(uuid) = s.remote else {
            return;
        };
        let first_user = user && !s.summary.has_user_input;
        if first_user
            && self.remote_event.is_some()
            && s.input_fence.is_none()
            && !s.input_fence_fallback
            && s.user_input_offset.is_none()
        {
            // v1 input receipts carry only a byte count and can overtake Output.
            // List fences older output, but startup bytes read between sampling
            // its tail and the actual PTY write can still produce a notification.
            // An exact boundary requires an offset on the daemon's write receipt.
            if let Ok(request_id) = self.request_id() {
                self.sessions.get_mut(&id).unwrap().input_fence =
                    Some((request_id, Instant::now() + Duration::from_secs(2)));
                self.control(Request::List { request_id });
            } else {
                self.sessions.get_mut(&id).unwrap().allow_input_fallback();
            }
        }
        if let Some(socket) = &mut self.socket {
            socket.input(uuid, bytes, source);
        }
    }
}

fn queue_control(socket: &mut Option<Socket>, request: Request) {
    if let Some(socket) = socket
        && let Ok(frame) = request.encode()
    {
        socket.control(frame);
    }
}

pub(crate) fn new_uuid() -> Result<Uuid, Error> {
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
    Uuid::new(text).ok_or(Error::System)
}

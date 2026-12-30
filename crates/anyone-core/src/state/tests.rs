pub(super) mod benchmark;
mod commands;
mod companion;
mod daemon_update;
mod excerpt;
mod history;
mod metadata;
mod reconciliation;
mod recovery;
mod scheduling;
mod shell;
mod status;

use super::*;
use crate::test_support::{
    Embedded, SIZE, eventually, hello, recv, respond as reply, send, temp, until, wire,
};
use anyoned::protocol::{self, ErrorCode, Exit, Message as Wire, Request, Session as Remote};
use rusqlite::{Connection, OpenFlags};
use std::{
    ffi::OsString,
    fs,
    io::{Read, Write},
    mem::MaybeUninit,
    os::{
        fd::AsRawFd,
        unix::{
            fs::{MetadataExt, PermissionsExt},
            net::{UnixListener, UnixStream},
        },
    },
    process::Command as Process,
    time::Duration,
};

const WAIT: Duration = Duration::from_secs(8);

// Tests driving a State directly have no mailbox loop. Process the same
// launch messages a workspace receives, in order, on the test thread.
fn finish_test_launch(state: &mut State) {
    let deadline = Instant::now() + WAIT;
    loop {
        match state.mailbox.receive(Some(deadline)).unwrap() {
            Some(Message::Launch(request, uuid)) => state.launch(request, uuid).unwrap(),
            Some(Message::SpawnResult(request, result)) => {
                state.spawn_result(request, result);
                return;
            }
            _ => panic!("expected launch or its reply"),
        }
    }
}

fn script(path: &Path, body: &str) {
    fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
}

struct Fixture {
    home: PathBuf,
    bin: PathBuf,
    shell: PathBuf,
    project: PathBuf,
}

struct BundledApp(std::process::Child);

impl Drop for BundledApp {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Fixture {
    fn open_window(&self) -> BundledApp {
        let app = std::env::var_os("ANYONE_BENCH_APP").expect("absolute bundled executable path");
        assert!(Path::new(&app).is_absolute());
        BundledApp(
            Process::new(app)
                .env_clear()
                .envs(self.vars(None))
                .env("ANYONE_HOME", &self.home)
                .env("CFFIXED_USER_HOME", &self.home)
                .spawn()
                .unwrap(),
        )
    }

    fn new(home: &Path) -> Self {
        fs::set_permissions(home, fs::Permissions::from_mode(0o700)).unwrap();
        let bin = home.join("bin");
        let shell = bin.join("hydrator");
        let project = home.join("project");
        fs::create_dir(&bin).unwrap();
        fs::create_dir(&project).unwrap();
        script(
            &shell,
            r#"
            if [ -n "$GATE" ]; then
                while [ ! -e "$GATE" ]; do /bin/sleep .01; done
            fi
            printf '\000anyOne-env-v1\000PATH=%s\000SHELL=%s\000HOME=%s\000GIT_CONFIG_GLOBAL=/dev/null\000GIT_CONFIG_NOSYSTEM=1\000' "$PATH" "$SHELL" "$HOME"
        "#,
        );
        for kind in ["claude", "codex", "agy", "pi", "node"] {
            script(
                &bin.join(kind),
                r#"
                printf 'workspace fixture\n'
                if [ "$M2_ENV" = 'snapshot-secret-9ea' ] && [ "$2" = "$ANYONE_SESSION_ID" ]; then
                    printf 'overlay and identity ok\n'
                fi
                exec /bin/sleep 60
            "#,
            );
        }
        Self {
            home: home.into(),
            bin,
            shell,
            project,
        }
    }

    fn vars(&self, gate: Option<&Path>) -> Vec<(OsString, OsString)> {
        let mut vars = vec![
            (
                "PATH".into(),
                format!("{}:/usr/bin:/bin", self.bin.display()).into(),
            ),
            ("HOME".into(), self.home.as_os_str().into()),
            ("SHELL".into(), self.shell.as_os_str().into()),
        ];
        if let Some(gate) = gate {
            vars.push(("GATE".into(), gate.as_os_str().into()));
        }
        vars
    }

    fn warm(&self) {
        env::refresh_from(&self.home, &self.shell, self.vars(None), None, &|| false).unwrap();
    }

    fn hydrate(&self, gate: Option<&Path>) -> Box<Hydrate> {
        let shell = self.shell.clone();
        let vars = self.vars(gate);
        Box::new(move |home, cancelled| env::refresh_from(home, &shell, vars, None, cancelled))
    }

    fn open(&self) -> Client {
        Client::open(&self.home, self.hydrate(None))
    }
}

#[derive(Debug)]
enum Seen {
    VendorRoundDrained(Uuid),
    Snapshot(Box<WorkspaceSnapshot>, Instant, libc::mach_port_t),
    Command(CommandId, Result<Outcome, Error>),
    History(CommandId, Vec<ArchivedSession>),
    Warning(Error),
    Rebuilt,
    DaemonDisconnected,
    Dirty(u64, String),
    Detached(u64),
    Notification(Uuid, Notification),
    TerminalExit,
    ProgramReport {
        id: u64,
        state: Option<(u32, u32)>,
        replay: bool,
        had_input: bool,
    },
}

struct Client {
    workspace: Workspace,
    events: mpsc::Receiver<Seen>,
    queued: VecDeque<Seen>,
}

impl Client {
    fn open(home: &Path, hydrate: Box<Hydrate>) -> Self {
        Self::open_with_daemon(home, hydrate, None)
    }

    fn open_with_daemon(home: &Path, hydrate: Box<Hydrate>, anyoned_path: Option<PathBuf>) -> Self {
        Self::open_inner(home, Some(hydrate), anyoned_path)
    }

    fn open_inner(
        home: &Path,
        hydrate: Option<Box<Hydrate>>,
        anyoned_path: Option<PathBuf>,
    ) -> Self {
        Self::observing(home, hydrate, anyoned_path, |_| {})
    }

    fn observing(
        home: &Path,
        hydrate: Option<Box<Hydrate>>,
        anyoned_path: Option<PathBuf>,
        observe: impl for<'a> Fn(&Event<'a>) + Send + Sync + 'static,
    ) -> Self {
        Self::filtered(home, hydrate, anyoned_path, move |event| {
            observe(event);
            true
        })
    }

    fn filtered(
        home: &Path,
        hydrate: Option<Box<Hydrate>>,
        anyoned_path: Option<PathBuf>,
        forward: impl for<'a> Fn(&Event<'a>) -> bool + Send + Sync + 'static,
    ) -> Self {
        let (tx, events) = mpsc::channel();
        let workspace = Workspace::open_inner(
            home.into(),
            anyoned_path,
            move |event| {
                if !forward(&event) {
                    return;
                }
                let event = match event {
                    Event::VendorRoundDrained(uuid) => Seen::VendorRoundDrained(uuid),
                    Event::Snapshot(s) => {
                        assert_eq!(thread::current().name(), Some("anyone-state"));
                        // SAFETY: the returned port names this live worker's Mach thread.
                        let port = unsafe { libc::pthread_mach_thread_np(libc::pthread_self()) };
                        Seen::Snapshot(Box::new(s.clone()), Instant::now(), port)
                    }
                    Event::Command { request, result } => Seen::Command(request, result),
                    Event::Changes { .. } | Event::FilePreview { .. } => return,
                    Event::History { request, sessions } => {
                        Seen::History(request, sessions.to_vec())
                    }
                    Event::Warning(error) => Seen::Warning(error),
                    Event::StoreRebuilt => Seen::Rebuilt,
                    Event::DaemonDisconnected => Seen::DaemonDisconnected,
                    Event::Notification { uuid, note, .. } => {
                        Seen::Notification(uuid, note.clone())
                    }
                    Event::Io {
                        id,
                        event: IoEvent::Summary(s),
                    } => {
                        if s.exit.is_some() && !s.io_error {
                            let _ = tx.send(Seen::TerminalExit);
                        }
                        Seen::ProgramReport {
                            id,
                            state: s.status.as_ref().map(|status| (status.state, status.kind)),
                            replay: s.replay_baseline,
                            had_input: s.has_user_input,
                        }
                    }
                    Event::Io {
                        id,
                        event: IoEvent::Dirty,
                    } => Seen::Dirty(id, thread::current().name().unwrap().into()),
                    Event::Io {
                        id,
                        event: IoEvent::Detached,
                    } => Seen::Detached(id),
                    _ => return,
                };
                let _ = tx.send(event);
            },
            hydrate,
            false,
        )
        .unwrap();
        Self {
            workspace,
            events,
            queued: VecDeque::new(),
        }
    }

    #[track_caller]
    fn wait(&mut self, matches: impl FnMut(&Seen) -> bool) -> Seen {
        self.wait_for(WAIT, matches)
    }

    #[track_caller]
    fn wait_for(&mut self, timeout: Duration, mut matches: impl FnMut(&Seen) -> bool) -> Seen {
        if let Some(index) = self.queued.iter().position(&mut matches) {
            return self.queued.remove(index).unwrap();
        }
        until(&self.events, timeout, |event| {
            if matches(&event) {
                return Some(event);
            }
            self.queued.push_back(event);
            None
        })
        .unwrap_or_else(|error| panic!("{error}, unmatched events: {:?}", self.queued))
    }

    fn snapshot(
        &mut self,
        mut predicate: impl FnMut(&WorkspaceSnapshot) -> bool,
    ) -> (WorkspaceSnapshot, Instant, libc::mach_port_t) {
        match self
            .wait(|event| matches!(event, Seen::Snapshot(snapshot, ..) if predicate(snapshot)))
        {
            Seen::Snapshot(snapshot, time, thread) => (*snapshot, time, thread),
            _ => unreachable!(),
        }
    }

    fn result(&mut self, id: CommandId) -> Result<Outcome, Error> {
        match self.wait(|event| matches!(event, Seen::Command(request, _) if *request == id)) {
            Seen::Command(_, result) => result,
            _ => unreachable!(),
        }
    }

    fn project(&mut self, path: &Path) -> i64 {
        let request = self.workspace.add_project(path.into()).unwrap();
        let Outcome::Project(id) = self.result(request).unwrap() else {
            panic!("expected project")
        };
        id
    }

    fn launch(&mut self, path: &Path, project: i64, profile: i64) -> Uuid {
        let (request, uuid) = self
            .workspace
            .create_session(project, path.into(), profile)
            .unwrap();
        assert_eq!(self.result(request).unwrap(), Outcome::Session(uuid));
        assert!(
            self.queued
                .iter()
                .any(|event| matches!(event, Seen::Snapshot(s, ..)
            if session(s, uuid).is_some_and(|s| s.core_id.is_some()))),
            "the new core id must be published before the command result"
        );
        uuid
    }
}

fn session(s: &WorkspaceSnapshot, uuid: Uuid) -> Option<&SessionSnapshot> {
    s.sessions.iter().find(|s| s.uuid == uuid)
}

fn db(home: &Path) -> Connection {
    Connection::open_with_flags(home.join("anyone.db"), OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap()
}

#[derive(Debug)]
pub(super) struct Row {
    pub(super) state: String,
    pub(super) closing: bool,
    pub(super) archived: Option<i64>,
    pub(super) pid: Option<u32>,
    pub(super) started: Option<i64>,
    pub(super) error: Option<String>,
}

pub(super) fn row(home: &Path, uuid: Uuid) -> Row {
    db(home).query_row(
        "SELECT state, closing, archived_at, pid, pid_started_at, last_error FROM sessions WHERE id = ?",
        [model::uuid_text(&uuid)],
        |r| Ok(Row { state: r.get(0)?, closing: r.get(1)?, archived: r.get(2)?, pid: r.get(3)?, started: r.get(4)?, error: r.get(5)? }),
    ).unwrap()
}

fn bind(home: &Path) -> UnixListener {
    fs::create_dir(home.join("run")).unwrap();
    fs::set_permissions(home.join("run"), fs::Permissions::from_mode(0o700)).unwrap();
    UnixListener::bind(home.join("run/anyoned.sock")).unwrap()
}

fn accepted(listener: UnixListener, version: u32, alive_sessions: u32) -> UnixStream {
    accepted_pid(listener, version, alive_sessions, 42)
}

fn accepted_pid(listener: UnixListener, version: u32, alive_sessions: u32, pid: i32) -> UnixStream {
    accepted_version(listener, version, alive_sessions, pid, "fixture".into())
}

fn accepted_version(
    listener: UnixListener,
    version: u32,
    alive_sessions: u32,
    pid: i32,
    daemon_version: String,
) -> UnixStream {
    let (mut conn, _) = listener.accept().unwrap();
    conn.set_read_timeout(Some(WAIT)).unwrap();
    conn.set_write_timeout(Some(WAIT)).unwrap();
    let Request::Hello { request_id, .. } = request(&mut conn).unwrap() else {
        panic!("expected Hello")
    };
    reply(
        &mut conn,
        Wire::Hello {
            request_id,
            protocol: version,
            daemon_version,
            pid,
            alive_sessions,
        },
    );
    conn
}

fn request(conn: &mut UnixStream) -> Option<Request> {
    let mut prefix = [0; 4];
    if let Err(error) = conn.read_exact(&mut prefix) {
        assert!(
            matches!(
                error.kind(),
                std::io::ErrorKind::UnexpectedEof | std::io::ErrorKind::ConnectionReset
            ),
            "{error}"
        );
        return None;
    }
    let bytes = wire::read_payload(conn, prefix).unwrap();
    Some(Request::decode(&bytes).unwrap())
}

fn list(conn: &mut UnixStream, sessions: Vec<Remote>) {
    let Request::List { request_id } = request(conn).unwrap() else {
        panic!("expected List")
    };
    reply(
        conn,
        Wire::Sessions {
            request_id,
            sessions,
        },
    );
}

fn empty_list(conn: &mut UnixStream) {
    list(conn, Vec::new());
}

pub(super) fn remote_list(home: &Path) -> Vec<Remote> {
    let mut socket = UnixStream::connect(home.join("run/anyoned.sock")).unwrap();
    socket.set_read_timeout(Some(WAIT)).unwrap();
    send(&mut socket, hello("probe")).unwrap();
    assert!(matches!(recv(&mut socket).unwrap(), Wire::Hello { .. }));
    send(&mut socket, Request::List { request_id: 2 }).unwrap();
    match recv(&mut socket).unwrap() {
        Wire::Sessions { sessions, .. } => sessions,
        _ => panic!("expected sessions"),
    }
}

#[test]
fn waits_for_first_hydration_and_persists_before_a_rejected_spawn() {
    let temp = temp();
    let f = Fixture::new(temp.path());
    let gate = f.home.join("gate");
    let listener = bind(&f.home);
    let home = f.home.clone();
    let peer = thread::spawn(move || {
        let mut conn = accepted(listener, protocol::VERSION, 0);
        empty_list(&mut conn);
        let Request::Spawn {
            request_id,
            uuid,
            argv,
            env,
            ..
        } = request(&mut conn).unwrap()
        else {
            panic!("expected Spawn")
        };
        assert_eq!(row(&home, uuid).state, "Starting");
        assert!(argv[0].ends_with("/bin/claude"));
        assert_eq!(&argv[1..], ["--session-id", model::uuid_text(&uuid)]);
        assert!(
            env.iter()
                .any(|(k, v)| k == "ANYONE_SESSION_ID" && v == model::uuid_text(&uuid))
        );
        // Reject before creating a PTY: the daemon has observed the committed row.
        reply(
            &mut conn,
            Wire::Error {
                request_id,
                code: ErrorCode::System,
                message: "fixture rejection".into(),
            },
        );
        assert!(request(&mut conn).is_none());
    });
    let mut client = Client::open(&f.home, f.hydrate(Some(&gate)));
    let project = client.project(&f.project);
    let (create, uuid) = client
        .workspace
        .create_session(project, f.project.clone(), 1)
        .unwrap();
    client.snapshot(|snap| session(snap, uuid).is_some_and(|s| s.lifecycle == Lifecycle::Starting));
    let fence = client.workspace.set_app_active(true).unwrap();
    client.result(fence).unwrap();
    assert_eq!(row(&f.home, uuid).state, "Starting");
    assert!(!f.home.join("env-cache.json").exists());
    fs::write(gate, b"").unwrap();
    assert!(matches!(
        client.result(create),
        Err(Error::Runtime(RuntimeError::System))
    ));
    assert!(
        client
            .queued
            .iter()
            .any(|event| matches!(event, Seen::Snapshot(s, ..)
        if session(s, uuid).is_some_and(|s| s.lifecycle == Lifecycle::Exited)))
    );
    let (snapshot, ..) =
        client.snapshot(|s| session(s, uuid).is_some_and(|s| s.lifecycle == Lifecycle::Exited));
    let failure = row(&f.home, uuid);
    assert_eq!(failure.state, "Exited");
    assert!(failure.pid.is_none() && failure.archived.is_none());
    assert_eq!(session(&snapshot, uuid).unwrap().last_error, failure.error);
    assert!(failure.error.is_some());
    drop(client);
    peer.join().unwrap();
}

#[test]
fn cancelling_hydration_retains_the_unlaunched_row_for_startup() {
    let temp = temp();
    let f = Fixture::new(temp.path());
    let mut client = Client::open(&f.home, f.hydrate(Some(&f.home.join("never"))));
    let project = client.project(&f.project);
    let (_, uuid) = client
        .workspace
        .create_session(project, f.project.clone(), 1)
        .unwrap();
    client.snapshot(|s| session(s, uuid).is_some());
    client.workspace.close();
    assert_eq!(row(&f.home, uuid).state, "Starting");
    assert!(!f.home.join("run/anyoned.sock").exists());
    let mut reopened = Client::open(&f.home, Box::new(|_, _| Err(env::Error::NoMarker)));
    reopened.snapshot(|s| session(s, uuid).is_some_and(|s| s.lifecycle == Lifecycle::Dormant));
    assert_eq!(row(&f.home, uuid).state, "Dormant");
    let focus = reopened.workspace.focus(uuid).unwrap();
    assert!(matches!(
        reopened.result(focus),
        Err(Error::Launch(crate::agents::LaunchError::MissingCli(
            crate::agents::AgentKind::Claude
        )))
    ));
    let (req, failed) = reopened
        .workspace
        .create_session(project, f.project.clone(), 1)
        .unwrap();
    assert!(matches!(
        reopened.result(req),
        Err(Error::Launch(crate::agents::LaunchError::MissingCli(
            crate::agents::AgentKind::Claude
        )))
    ));
    assert_eq!(row(&f.home, failed).state, "Exited");
    assert!(!f.home.join("run/anyoned.sock").exists());
}

#[test]
fn close_records_intent_ignores_detached_and_archives_after_exit() {
    let temp = temp();
    let f = Fixture::new(temp.path());
    f.warm();
    let listener = bind(&f.home);
    let home = f.home.clone();
    let (seen, close_seen) = mpsc::channel();
    let (send_exit, exit_now) = mpsc::channel();
    let peer = thread::spawn(move || {
        let mut conn = accepted(listener, protocol::VERSION, 0);
        empty_list(&mut conn);
        let Request::Spawn {
            request_id, uuid, ..
        } = request(&mut conn).unwrap()
        else {
            panic!("expected Spawn")
        };
        let pid = std::process::id() as i32;
        reply(
            &mut conn,
            Wire::Spawned {
                request_id,
                uuid,
                pid,
            },
        );
        let Request::Close {
            request_id,
            uuid: closed,
        } = request(&mut conn).unwrap()
        else {
            panic!("expected Close")
        };
        assert_eq!(uuid, closed);
        let closing = row(&home, uuid);
        assert!(closing.closing && closing.archived.is_none());
        assert_eq!(closing.state, "Starting");
        reply(&mut conn, Wire::Ok { request_id });
        seen.send(()).unwrap();
        exit_now.recv_timeout(WAIT).unwrap();
        // A closing session can be detached before the owner sees Exit.
        reply(&mut conn, Wire::Detached { uuid });
        let mut retained_exit = true;
        while let Some(req) = request(&mut conn) {
            let response = match req {
                Request::List { request_id } => {
                    assert!(row(&home, uuid).archived.is_none());
                    let sessions = std::mem::take(&mut retained_exit)
                        .then_some(Remote {
                            uuid,
                            pid,
                            size: SIZE,
                            head: 0,
                            tail: 0,
                            exit: Some(Exit::Signal(libc::SIGHUP)),
                            group_alive: false,
                        })
                        .into_iter()
                        .collect();
                    Wire::Sessions {
                        request_id,
                        sessions,
                    }
                }
                Request::Close {
                    request_id,
                    uuid: closed,
                }
                | Request::Detach {
                    request_id,
                    uuid: closed,
                } => {
                    assert_eq!(closed, uuid);
                    Wire::Ok { request_id }
                }
                _ => panic!("unexpected request during close"),
            };
            // A final Detach can race workspace shutdown after archiving.
            if let Err(error) = conn.write_all(&response.encode().unwrap()) {
                assert!(
                    matches!(
                        error.kind(),
                        std::io::ErrorKind::BrokenPipe | std::io::ErrorKind::ConnectionReset
                    ),
                    "{error}"
                );
                break;
            }
        }
    });
    // A valid cache permits this launch while a fresh hydration is still blocked.
    let mut client = Client::open(&f.home, f.hydrate(Some(&f.home.join("blocked-refresh"))));
    let project = client.project(&f.project);
    let uuid = client.launch(&f.project, project, 1);
    let close = client.workspace.close_session(uuid).unwrap();
    client.result(close).unwrap();
    close_seen.recv_timeout(WAIT).unwrap();
    let (closing, ..) =
        client.snapshot(|s| session(s, uuid).is_some_and(|s| s.lifecycle == Lifecycle::Closing));
    assert_eq!(closing.running_count, 0);
    let id = session(&closing, uuid).unwrap().core_id.unwrap();
    assert!(row(&f.home, uuid).archived.is_none());
    client
        .queued
        .retain(|event| !matches!(event, Seen::Snapshot(..)));
    send_exit.send(()).unwrap();
    client.wait(|event| matches!(event, Seen::Detached(raw) if *raw == id));
    client.snapshot(|s| session(s, uuid).is_none());
    assert!(
        !client
            .queued
            .iter()
            .any(|e| matches!(e, Seen::Warning(Error::SessionDisplaced(_))))
    );
    let archived = row(&f.home, uuid);
    assert_eq!(archived.state, "Exited");
    assert!(archived.pid.is_none());
    assert!(archived.error.is_none());
    drop(client);
    peer.join().unwrap();
}

#[test]
fn a_released_uuid_archives_once_with_or_without_a_queued_exit() {
    for exit_queued in [true, false] {
        let home = temp();
        let f = Fixture::new(home.path());
        f.warm();
        let listener = bind(&f.home);
        let peer = thread::spawn(move || {
            let mut conn = accepted(listener, protocol::VERSION, 0);
            empty_list(&mut conn);
            let Request::Spawn {
                request_id, uuid, ..
            } = request(&mut conn).unwrap()
            else {
                panic!("expected initial Spawn")
            };
            reply(
                &mut conn,
                Wire::Spawned {
                    request_id,
                    uuid,
                    pid: std::process::id() as i32,
                },
            );
            let Request::Close {
                request_id,
                uuid: closed,
            } = request(&mut conn).unwrap()
            else {
                panic!("expected Close")
            };
            assert_eq!(closed, uuid);
            reply(&mut conn, Wire::Ok { request_id });
            let Request::List { request_id } = request(&mut conn).unwrap() else {
                panic!("expected List to confirm release")
            };
            if exit_queued {
                reply(
                    &mut conn,
                    Wire::Exit {
                        uuid,
                        exit: Exit::Code(17),
                    },
                );
            }
            reply(&mut conn, Wire::Detached { uuid });
            reply(
                &mut conn,
                Wire::Sessions {
                    request_id,
                    sessions: vec![],
                },
            );
            if exit_queued {
                let Request::Spawn {
                    request_id,
                    uuid: reopened,
                    ..
                } = request(&mut conn).unwrap()
                else {
                    panic!("expected Spawn after the observed exit")
                };
                assert_eq!(reopened, uuid);
                reply(
                    &mut conn,
                    Wire::Error {
                        request_id,
                        code: ErrorCode::System,
                        message: "fixture rejects spawn".into(),
                    },
                );
            }
            assert!(
                request(&mut conn).is_none(),
                "unexpected repeat List or Spawn"
            );
        });
        let mut client = f.open();
        let project = client.project(&f.project);
        let uuid = client.launch(&f.project, project, 5);
        let request = client.workspace.close_session(uuid).unwrap();
        assert_eq!(client.result(request).unwrap(), Outcome::Done);
        let (archived, ..) = client.snapshot(|s| s.has_archived_sessions && s.sessions.is_empty());
        assert_eq!(archived.history_revision, 1);
        let (exit, dispatch): (Option<i32>, Option<i64>) = db(&f.home)
            .query_row(
                "SELECT last_exit_code, dispatched_at FROM sessions WHERE id = ?1",
                [model::uuid_text(&uuid)],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(exit, exit_queued.then_some(17));
        assert!(dispatch.is_some());
        let reopen = client.workspace.reopen_session(Some(uuid)).unwrap();
        if exit_queued {
            assert_eq!(client.result(reopen).unwrap(), Outcome::Session(uuid));
            let (reopened, ..) = client
                .snapshot(|s| session(s, uuid).is_some_and(|s| s.lifecycle == Lifecycle::Dormant));
            assert_eq!(reopened.history_revision, 2);
        } else {
            assert!(matches!(
                client.result(reopen),
                Err(Error::OldProcessRunning)
            ));
            assert!(row(&f.home, uuid).archived.is_some());
        }
        let saved = row(&f.home, uuid);
        assert_eq!(saved.pid, (!exit_queued).then_some(std::process::id()));
        assert_eq!(saved.started.is_some(), !exit_queued);
        let dispatch: Option<i64> = db(&f.home)
            .query_row(
                "SELECT dispatched_at FROM sessions WHERE id = ?1",
                [model::uuid_text(&uuid)],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(dispatch.is_some(), !exit_queued);
        if exit_queued {
            let focus = client.workspace.focus(uuid).unwrap();
            assert!(matches!(
                client.result(focus),
                Err(Error::Runtime(RuntimeError::System))
            ));
        }
        drop(client);
        peer.join().unwrap();
    }
}

#[test]
fn close_unknown_confirms_release_without_waiting_for_a_list() {
    let home = temp();
    let f = Fixture::new(home.path());
    f.warm();
    let listener = bind(&f.home);
    let peer = thread::spawn(move || {
        let mut conn = accepted(listener, protocol::VERSION, 0);
        empty_list(&mut conn);
        let Request::Spawn {
            request_id, uuid, ..
        } = request(&mut conn).unwrap()
        else {
            panic!("expected Spawn")
        };
        reply(
            &mut conn,
            Wire::Spawned {
                request_id,
                uuid,
                pid: std::process::id() as i32,
            },
        );
        let Request::Close {
            request_id,
            uuid: closed,
        } = request(&mut conn).unwrap()
        else {
            panic!("expected Close")
        };
        assert_eq!(closed, uuid);
        assert_ne!(request_id, 0);
        reply(
            &mut conn,
            Wire::Error {
                request_id,
                code: ErrorCode::UnknownSession,
                message: String::new(),
            },
        );
        // Release may send Detach for the old local handle.
        while let Some(req) = request(&mut conn) {
            assert!(matches!(req, Request::Detach { uuid: detached, .. } if detached == uuid));
        }
    });
    let mut client = f.open();
    let project = client.project(&f.project);
    let uuid = client.launch(&f.project, project, 5);
    let close = client.workspace.close_session(uuid).unwrap();
    assert_eq!(client.result(close).unwrap(), Outcome::Done);
    let (archived, ..) = client.snapshot(|s| s.has_archived_sessions && s.sessions.is_empty());
    assert_eq!(archived.history_revision, 1);
    drop(client);
    peer.join().unwrap();
}

fn set_extra_env(home: &Path) {
    let (mut store, _) = store::Store::open_at(home).unwrap();
    let mut claude = store.load().unwrap().profiles.remove(0);
    claude.fields.launch.extra_env_json = r#"{"M2_ENV":"snapshot-secret-9ea"}"#.into();
    store.update_profile(claude.id, &claude.fields).unwrap();
}

#[test]
fn persists_fingerprint_and_reopens_invisibly_without_idle_polling() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    f.warm();
    set_extra_env(&f.home);
    let mut client = f.open();
    let project = client.project(&f.project);
    let uuid = client.launch(&f.project, project, 1);
    let (live, _, _) = client.snapshot(|s| session(s, uuid).is_some_and(|s| s.core_id.is_some()));
    assert_eq!(live.running_count, 0);
    assert!(!format!("{live:?}").contains("snapshot-secret-9ea"));
    let bound = row(&f.home, uuid);
    assert_eq!(bound.pid, session(&live, uuid).unwrap().pid);
    assert_eq!(
        bound.started,
        crate::observe::start_time(bound.pid.unwrap() as i32).unwrap()
    );
    assert!(bound.started.is_some());
    let blocked = client.workspace.remove_project(project).unwrap();
    assert!(matches!(client.result(blocked), Err(Error::ProjectInUse)));
    drop(client);

    // Use the warmed cache without starting a refresh that could race sampling.
    let mut client = Client::open_inner(&f.home, None, None);
    let (reopened, _, state_thread) = client.snapshot(|s| {
        session(s, uuid).is_some_and(|s| s.lifecycle == Lifecycle::Starting && s.core_id.is_some())
    });
    assert!(!session(&reopened, uuid).unwrap().visible);
    assert_eq!(remote_list(&f.home)[0].pid, bound.pid.unwrap() as i32);
    client.wait(|event| matches!(event, Seen::VendorRoundDrained(id) if *id == uuid));
    // After the finite probes an invisible attachment needs no idle polling.
    let cpu = thread_cpu_micros(state_thread);
    thread::sleep(Duration::from_millis(500));
    let idle = thread_cpu_micros(state_thread) - cpu;
    println!("invisible agent, state thread idle for 500ms: {idle} µs CPU");
    assert!(idle < 200, "state thread used {idle} µs CPU in 500ms");

    let focus = client.workspace.focus(uuid).unwrap();
    client.result(focus).unwrap();
    let (attached, _, _) = client.snapshot(|s| s.focused == Some(uuid));
    let id = session(&attached, uuid).unwrap().core_id.unwrap();
    let visible = client.workspace.set_visible(uuid, true).unwrap();
    client.result(visible).unwrap();
    client.wait(
        |event| matches!(event, Seen::Dirty(raw, thread) if *raw == id && thread == "anyone-io"),
    );
    eventually(|| {
        client
            .workspace
            .runtime()
            .screen_text(id)
            .is_ok_and(|s| s.contains("overlay and identity ok"))
    });

    // An independent client can displace us, but focus must not take it back.
    let second = daemon.runtime(Box::new(|_, _| {}));
    let second_id = second.attach(uuid, SIZE).unwrap();
    client.wait(|event| matches!(event, Seen::Detached(raw) if *raw == id));
    client.snapshot(|s| {
        session(s, uuid).is_some_and(|s| s.displaced && s.lifecycle == Lifecycle::Starting)
    });
    let focus = client.workspace.focus(uuid).unwrap();
    assert!(matches!(client.result(focus), Err(Error::Detached)));
    second.write(second_id, b"a").unwrap();
}

#[test]
fn background_exits_are_throttled_and_the_last_snapshot_has_both() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    script(
        &f.bin.join("claude"),
        r#"
        printf '\033]7501;state=working:app=claude\007'
        while [ ! -e "$HOME/finish" ]; do /bin/sleep .01; done
        exit 32
    "#,
    );
    f.warm();
    let mut client = f.open();
    let project = client.project(&f.project);
    let first = client.launch(&f.project, project, 1);
    let second = client.launch(&f.project, project, 1);
    let (_, live, _) = client.snapshot(|s| s.running_count == 2);
    fs::write(f.home.join("finish"), b"").unwrap();
    let (final_snapshot, complete, _) = client.snapshot(|s| {
        [first, second]
            .iter()
            .all(|id| session(s, *id).is_some_and(|s| s.last_exit_code == Some(32)))
    });
    assert_eq!(final_snapshot.running_count, 0);
    let mut last = live;
    for time in client
        .queued
        .iter()
        .filter_map(|seen| match seen {
            Seen::Snapshot(_, time, _) if *time > live => Some(*time),
            _ => None,
        })
        .chain([complete])
    {
        assert!(time.duration_since(last) >= Duration::from_millis(250));
        last = time;
    }
}

fn thread_cpu_micros(thread: libc::mach_port_t) -> i64 {
    // SAFETY: thread is a live port and thread_info initializes this layout on success.
    unsafe {
        let mut info = MaybeUninit::<libc::thread_basic_info>::uninit();
        let mut count = libc::THREAD_BASIC_INFO_COUNT;
        assert_eq!(
            libc::thread_info(
                thread,
                libc::THREAD_BASIC_INFO as u32,
                info.as_mut_ptr().cast(),
                &mut count
            ),
            0
        );
        let info = info.assume_init();
        i64::from(info.user_time.seconds + info.system_time.seconds) * 1_000_000
            + i64::from(info.user_time.microseconds + info.system_time.microseconds)
    }
}

#[test]
fn error_display_names_the_failure_without_paths_input_or_daemon_text() {
    let secret = "/Users/someone/project TOKEN=abc";
    for (error, shown) in [
        (
            Error::Runtime(RuntimeError::DaemonStartup(secret.into())),
            "Runtime(DaemonStartup)",
        ),
        (Error::DaemonReconcile(secret.into()), "DaemonReconcile"),
        (
            Error::InvalidProfile(crate::profile::FieldError {
                field: crate::profile::Field::ExtraEnv,
                reason: secret.into(),
            }),
            "InvalidProfile(ExtraEnv)",
        ),
        (
            Error::System(std::io::ErrorKind::PermissionDenied),
            "System(PermissionDenied)",
        ),
        (
            Error::Runtime(RuntimeError::DaemonChanged),
            "Runtime(DaemonChanged)",
        ),
        (
            Error::AdoptionUnavailable(
                Uuid::new(*b"0b9e6c1e-8d3f-4a5b-9c7d-2e1f0a3b4c5d").unwrap(),
            ),
            "AdoptionUnavailable",
        ),
        (
            Error::Store(store::Error::NewerSchema {
                found: 9,
                supported: 8,
            }),
            "Store: database schema version 9 is newer than supported version 8; refusing to write",
        ),
    ] {
        assert_eq!(error.to_string(), shown);
    }
}

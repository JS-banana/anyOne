use super::*;
use crate::{
    io::test_support::{Embedded, eventually},
    store,
};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::Path,
    sync::{
        atomic::{AtomicPtr, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

#[derive(Debug)]
struct Snapshot {
    projects: Vec<(i64, String, String)>,
    profiles: Vec<(i64, Vec<Option<String>>, bool, AnyoneOptionAsAlt)>,
    sessions: Vec<Session>,
    active: bool,
    running: usize,
    focused: Option<AnyoneUuid>,
}

#[derive(Debug)]
struct Session {
    id: AnyoneUuid,
    core: u64,
    profile: i64,
    visible: bool,
    strings: [Option<String>; 6],
    created: i64,
    active: i64,
}

#[derive(Debug)]
enum Seen {
    Snapshot(Snapshot),
    Result(
        u64,
        AnyoneStatus,
        AnyoneWorkspaceOutcome,
        i64,
        Option<AnyoneUuid>,
    ),
    Dirty(u64, bool),
    Reentrant(String, [AnyoneStatus; 3], bool),
}

struct Context {
    tx: mpsc::Sender<Seen>,
    handle: AtomicPtr<AnyoneWorkspace>,
    home: PathBuf,
}

unsafe extern "C" fn receive(context: *mut c_void, event: *const AnyoneWorkspaceEvent) {
    // SAFETY: Client retains Context until after free joins both worker threads;
    // the emitter keeps every event, array and text range alive during the call.
    unsafe {
        let ctx = &*context.cast::<Context>();
        let event = &*event;
        let read = |t: AnyoneText| (!t.ptr.is_null()).then(|| text(t).unwrap().to_owned());
        let value = match event.kind {
            AnyoneWorkspaceEventKind::AnyoneWorkspaceUpdated => {
                let s = &*event.snapshot;
                Seen::Snapshot(Snapshot {
                    projects: input(s.projects, s.project_count)
                        .unwrap()
                        .iter()
                        .map(|p| (p.id, read(p.name).unwrap(), read(p.root).unwrap()))
                        .collect(),
                    profiles: input(s.profiles, s.profile_count)
                        .unwrap()
                        .iter()
                        .map(|p| {
                            (
                                p.id,
                                vec![
                                    read(p.agent_kind),
                                    read(p.name),
                                    read(p.model),
                                    read(p.effort),
                                ],
                                p.is_default,
                                p.option_as_alt,
                            )
                        })
                        .collect(),
                    sessions: input(s.sessions, s.session_count)
                        .unwrap()
                        .iter()
                        .map(|s| Session {
                            id: s.uuid,
                            core: s.core_id,
                            profile: s.profile_id,
                            visible: s.visible,
                            strings: [
                                read(s.cwd),
                                read(s.agent_kind),
                                read(s.model),
                                read(s.effort),
                                read(s.title),
                                read(s.last_error),
                            ],
                            created: s.created_at,
                            active: s.last_active_at,
                        })
                        .collect(),
                    active: s.app_active,
                    running: s.running_count,
                    focused: s.has_focused.then_some(s.focused),
                })
            }
            AnyoneWorkspaceEventKind::AnyoneWorkspaceCommand => Seen::Result(
                event.request,
                event.status,
                event.outcome,
                event.row_id,
                event.has_uuid.then_some(event.uuid),
            ),
            AnyoneWorkspaceEventKind::AnyoneWorkspaceIo => {
                let io = &*event.io;
                if io.kind != AnyoneEventKind::AnyoneDirty {
                    return;
                }
                Seen::Dirty(io.id, std::thread::current().name() == Some("anyone-io"))
            }
            _ => return,
        };
        if matches!(value, Seen::Result(..) | Seen::Dirty(..)) {
            let handle = ctx.handle.load(Ordering::Relaxed);
            if !handle.is_null() {
                let mut opened = ptr::dangling_mut();
                let status = anyone_workspace_open(
                    AnyoneText::borrowed(ctx.home.to_str().unwrap()),
                    optional(None),
                    None,
                    ptr::null_mut(),
                    &mut opened,
                );
                let _ = ctx.tx.send(Seen::Reentrant(
                    std::thread::current().name().unwrap_or_default().to_owned(),
                    [
                        status,
                        anyone_workspace_close(handle),
                        anyone_workspace_free(handle),
                    ],
                    opened.is_null(),
                ));
            }
        }
        let _ = ctx.tx.send(value);
    }
}

struct Client {
    ctx: Box<Context>,
    rx: mpsc::Receiver<Seen>,
    queued: Vec<Seen>,
    ws: *mut AnyoneWorkspace,
}

impl Client {
    fn open(home: &Path) -> Result<Self, AnyoneStatus> {
        let (tx, rx) = mpsc::channel();
        let ctx = Box::new(Context {
            tx,
            handle: AtomicPtr::new(ptr::null_mut()),
            home: home.to_owned(),
        });
        let mut ws = ptr::null_mut();
        TEST_HYDRATE.with(|value| value.replace(Some(None)));
        // SAFETY: ws is writable, ctx lives through shutdown and home is borrowed for the call.
        let status = unsafe {
            anyone_workspace_open(
                AnyoneText::borrowed(home.to_str().unwrap()),
                optional(None),
                Some(receive),
                ptr::from_ref(&*ctx).cast_mut().cast(),
                &mut ws,
            )
        };
        if status != AnyoneStatus::AnyoneOk {
            assert!(ws.is_null());
            return Err(status);
        }
        ctx.handle.store(ws, Ordering::Relaxed);
        Ok(Self {
            ctx,
            rx,
            queued: Vec::new(),
            ws,
        })
    }

    #[track_caller]
    fn wait(&mut self, mut predicate: impl FnMut(&Seen) -> bool) -> Seen {
        if let Some(i) = self.queued.iter().position(&mut predicate) {
            return self.queued.remove(i);
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let event = self
                .rx
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap_or_else(|error| panic!("{error}: {:?}", self.queued));
            if predicate(&event) {
                return event;
            }
            self.queued.push(event);
        }
    }

    fn snapshot(&mut self, mut predicate: impl FnMut(&Snapshot) -> bool) -> Snapshot {
        let Seen::Snapshot(s) = self.wait(|e| matches!(e, Seen::Snapshot(s) if predicate(s)))
        else {
            unreachable!()
        };
        s
    }

    fn enqueue(
        &mut self,
        call: impl FnOnce(*const AnyoneWorkspace, *mut u64) -> AnyoneStatus,
    ) -> u64 {
        let mut request = 0;
        assert_eq!(call(self.ws, &mut request), AnyoneStatus::AnyoneOk);
        assert_ne!(request, 0);
        request
    }

    fn command(
        &mut self,
        call: impl FnOnce(*const AnyoneWorkspace, *mut u64) -> AnyoneStatus,
    ) -> (AnyoneWorkspaceOutcome, i64, Option<AnyoneUuid>) {
        let request = self.enqueue(call);
        let Seen::Result(_, status, outcome, id, uuid) =
            self.wait(|e| matches!(e, Seen::Result(r, ..) if *r == request))
        else {
            unreachable!()
        };
        assert_eq!(status, AnyoneStatus::AnyoneOk);
        (outcome, id, uuid)
    }

    fn close(&self) {
        self.ctx.handle.store(ptr::null_mut(), Ordering::Relaxed);
        // SAFETY: no other call borrows ws; reentrant close and free only inspect TLS.
        let status = unsafe { anyone_workspace_close(self.ws) };
        assert_eq!(status, AnyoneStatus::AnyoneOk);
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.ctx.handle.store(ptr::null_mut(), Ordering::Relaxed);
        // SAFETY: the client owns ws uniquely; ctx remains alive across free.
        let _ = unsafe { anyone_workspace_free(self.ws) };
    }
}

const SECRET: &str = "environment-secret-b4";
const EXTRA_ARG: &str = "--not-in-a-presentation-snapshot";

fn seed(home: &Path) -> i64 {
    let shell = home.join("test-shell");
    fs::write(&shell, format!(r#"#!/bin/sh
if [ "$#" -gt 1 ]; then
    printf '\000anyOne-env-v1\000PATH=/usr/bin:/bin\000SHELL=%s\000HOME=%s\000GIT_CONFIG_GLOBAL=/dev/null\000GIT_CONFIG_NOSYSTEM=1\000' "$SHELL" "$HOME"
else
    /bin/stty raw -echo
    [ "$M2_B4_SECRET" != "{SECRET}" ] || printf 'overlay-ok:'
    exec /bin/cat
fi
"#)).unwrap();
    fs::set_permissions(&shell, fs::Permissions::from_mode(0o700)).unwrap();
    env::refresh_from(
        home,
        &shell,
        vec![
            ("SHELL".into(), shell.as_os_str().into()),
            ("HOME".into(), home.as_os_str().into()),
        ],
        None,
        &|| false,
    )
    .unwrap();
    let (mut db, _) = store::Store::open_at(home).unwrap();
    let mut p = db
        .load()
        .unwrap()
        .profiles
        .into_iter()
        .find(|p| p.fields.agent_kind == "shell")
        .unwrap();
    p.fields.name = "终端".into();
    p.fields.launch.model = Some(String::new());
    p.fields.launch.extra_args_json = serde_json::json!([EXTRA_ARG]).to_string();
    p.fields.launch.extra_env_json = serde_json::json!({"M2_B4_SECRET":SECRET}).to_string();
    p.fields.launch.option_as_alt = "right".into();
    db.update_profile(p.id, &p.fields).unwrap();
    p.id
}

#[test]
fn workspace_abi_snapshots_commands_and_borrowed_terminal() {
    use AnyoneStatus::*;
    use AnyoneWorkspaceOutcome::*;
    let daemon = Embedded::new();
    let home = daemon.home.path();
    let profile = seed(home);
    let mut client = Client::open(home).unwrap();
    assert!(matches!(Client::open(home), Err(AnyoneAlreadyRunning)));
    let s = client.snapshot(|_| true);
    assert!(s.projects.is_empty() && s.sessions.is_empty());
    let shell = s.profiles.iter().find(|p| p.0 == profile).unwrap();
    assert_eq!(
        shell.1,
        vec![
            Some("shell".into()),
            Some("终端".into()),
            Some(String::new()),
            None
        ]
    );
    assert!(shell.2);
    assert_eq!(shell.3, AnyoneOptionAsAlt::AnyoneAltRight);
    for kind in ["claude", "codex", "agy", "pi", "shell"] {
        assert_eq!(
            s.profiles
                .iter()
                .filter(|p| p.2 && p.1[0].as_deref() == Some(kind))
                .count(),
            1
        );
    }

    let project = home.join("项目");
    fs::create_dir(&project).unwrap();
    // SAFETY: Client keeps the workspace and writable request slot live on every submission.
    unsafe {
        let mut request = u64::MAX;
        assert_eq!(
            anyone_workspace_add_project(client.ws, optional(None), &mut request),
            AnyoneInvalidArgument
        );
        assert_eq!(request, 0);
        let (outcome, project, _) = client.command(|ws, out| {
            anyone_workspace_add_project(ws, AnyoneText::borrowed(project.to_str().unwrap()), out)
        });
        assert_eq!(outcome, AnyoneWorkspaceProject);
        assert_eq!(
            client
                .command(|ws, out| anyone_workspace_set_app_active(ws, true, out))
                .0,
            AnyoneWorkspaceDone
        );
        let (outcome, _, uuid) = client.command(|ws, out| {
            anyone_workspace_create_session(ws, project, optional(None), profile, out)
        });
        assert_eq!(outcome, AnyoneWorkspaceSessionId);
        let uuid = uuid.unwrap();
        let s =
            client.snapshot(|s| s.active && s.sessions.iter().any(|s| s.id == uuid && s.core != 0));
        assert_eq!(s.running, 1);
        let row = &s.sessions[0];
        let core = row.core;
        assert_eq!(row.profile, profile);
        assert_eq!(s.projects[0].1, "项目");
        assert_eq!(
            row.strings,
            [
                Some(s.projects[0].2.clone()),
                Some("shell".into()),
                Some(String::new()),
                None,
                None,
                None
            ]
        );
        assert!(row.created > 0 && row.active >= row.created);
        let printed = format!("{s:?}");
        assert!(!printed.contains(SECRET) && !printed.contains(EXTRA_ARG));
        assert!(matches!(
            client.wait(|e| matches!(e, Seen::Reentrant(thread, ..) if thread == "anyone-state")),
            Seen::Reentrant(
                _,
                [AnyoneWouldBlock, AnyoneWouldBlock, AnyoneWouldBlock],
                true
            )
        ));
        let rt = anyone_workspace_runtime(client.ws);
        assert!(!rt.is_null());
        assert_eq!(anyone_runtime_request_stop(rt), AnyoneInvalidArgument);
        assert_eq!(anyone_runtime_free(rt.cast_mut()), AnyoneInvalidArgument);
        client.command(|ws, out| anyone_workspace_focus(ws, uuid, out));
        client.command(|ws, out| anyone_workspace_set_visible(ws, uuid, true, out));
        client.command(|ws, out| {
            anyone_workspace_rename_session(ws, uuid, AnyoneText::borrowed(""), out)
        });
        client.snapshot(|s| {
            s.focused == Some(uuid)
                && s.sessions[0].visible
                && s.sessions[0].strings[4].as_deref() == Some("")
        });
        client.wait(|e| matches!(e, Seen::Dirty(id, true) if *id == core));
        assert!(matches!(
            client.wait(|e| matches!(e, Seen::Reentrant(thread, ..) if thread == "anyone-io")),
            Seen::Reentrant(
                _,
                [AnyoneWouldBlock, AnyoneWouldBlock, AnyoneWouldBlock],
                true
            )
        ));
        let screen = || {
            let text = anyone_session_screen_text(rt, core);
            assert_eq!(text.status, AnyoneOk);
            let owned = super::text(text.text).unwrap().to_owned();
            anyone_screen_text_free(text);
            owned
        };
        eventually(|| screen().contains("overlay-ok:"));
        let message = b"through workspace";
        assert_eq!(
            anyone_session_write(rt, core, message.as_ptr(), message.len()),
            AnyoneOk
        );
        eventually(|| screen().contains("overlay-ok:through workspace"));
        assert_ne!(anyone_glyphs_reset(rt, 64, 64), 0);
        let mut cells = vec![AnyoneRenderCell::default(); 80 * 24];
        let mut frame = AnyoneFrame::default();
        let draw = |cells: &mut [AnyoneRenderCell], frame: &mut AnyoneFrame| {
            anyone_render_frame(rt, core, cells.as_mut_ptr(), mem::size_of_val(cells), frame)
        };
        assert_eq!(
            draw(&mut cells, &mut frame),
            AnyoneRenderResult::AnyoneDrawn
        );
        assert!(frame.missing_count > 0);
        assert_eq!(
            draw(&mut cells, &mut frame),
            AnyoneRenderResult::AnyoneUnchanged
        );
        assert_eq!(anyone_session_request_frame_copy(rt, core), AnyoneOk);
        assert_eq!(
            draw(&mut cells, &mut frame),
            AnyoneRenderResult::AnyoneDrawn
        );
        assert_eq!(frame.missing_count, 0);
        let generation = frame.generation;
        client.close();
        client.close();
        drop(client);
        let mut reopened = Client::open(home).unwrap();
        let restored = reopened.snapshot(|s| s.running == 1);
        assert_eq!(restored.sessions[0].id, uuid);
        assert_eq!(restored.sessions[0].core, 0);
        reopened.command(|ws, out| anyone_workspace_focus(ws, uuid, out));
        let attached = reopened.snapshot(|s| s.sessions[0].core != 0);
        assert_eq!(attached.sessions[0].strings[4].as_deref(), Some(""));
        assert_ne!(generation, 0);
        reopened.command(|ws, out| anyone_workspace_close_session(ws, uuid, out));
        reopened.snapshot(|s| s.sessions.is_empty());
        reopened.command(|ws, out| anyone_workspace_remove_project(ws, project, out));
        reopened.snapshot(|s| s.projects.is_empty());
    }
}

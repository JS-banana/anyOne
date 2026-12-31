use super::*;
use crate::{
    store,
    test_support::{Embedded, eventually, temp},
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

#[test]
fn daemon_startup_timeout_is_forwarded_as_a_command_error_detail() {
    let records = crate::diag::tests::recorded();
    let detail = "anyoned startup failed while waiting for the daemon socket: timed out. See /tmp/test/run/anyoned.start.log";
    let mut copied: Option<(u64, AnyoneStatus, String)> = None;
    unsafe extern "C" fn receive_detail(context: *mut c_void, event: *const AnyoneWorkspaceEvent) {
        // SAFETY: the test lends this slot during emit, and event borrows its text for this call.
        unsafe {
            let event = &*event;
            *context.cast::<Option<(u64, AnyoneStatus, String)>>() = Some((
                event.request,
                event.status,
                text(event.error_detail).unwrap().to_owned(),
            ));
        }
    }
    let callback = ForeignCallback {
        function: receive_detail,
        ctx: ptr::from_mut(&mut copied).cast(),
    };
    callback.emit(state::Event::Command {
        request: 42,
        result: Err(state::Error::Runtime(io::Error::DaemonStartup(
            detail.into(),
        ))),
    });
    assert_eq!(
        copied,
        Some((42, AnyoneStatus::AnyoneLaunchError, detail.into()))
    );

    unsafe extern "C" fn ignore(_: *mut c_void, _: *const AnyoneWorkspaceEvent) {}
    let quiet = ForeignCallback {
        function: ignore,
        ctx: ptr::null_mut(),
    };
    let session = crate::state::Uuid::new(*b"0b9e6c1e-8d3f-4a5b-9c7d-2e1f0a3b4c5d").unwrap();
    quiet.emit(state::Event::Warning(state::Error::SessionDisplaced(
        session,
    )));
    // The log gets the stage and error name; the alert keeps the full detail
    // and the warning keeps its session in the event, not in the log line.
    use crate::diag::{Level, tests::*};
    let records = snapshot(records);
    assert!(has(
        &records,
        Level::Error,
        "command: Runtime(DaemonStartup)"
    ));
    assert!(has(&records, Level::Error, "workspace: SessionDisplaced"));
    assert!(!records.iter().any(|(_, text)| text.contains("/tmp/test")));
}

#[derive(Debug)]
struct Snapshot {
    projects: Vec<(i64, String, String)>,
    git: Vec<(i64, AnyoneGitState, Option<String>, usize, u64, u64)>,
    profiles: Vec<CopiedProfile>,
    fallback: i64,
    sessions: Vec<Session>,
    subcalls: Vec<CopiedSubcall>,
    active: bool,
    system_memory: u64,
    running: usize,
    focused: Option<AnyoneUuid>,
}

struct CopiedProfile {
    id: i64,
    fields: Vec<Option<String>>,
    is_default: bool,
    alt: AnyoneOptionAsAlt,
    args: String,
    env: String,
    order: i64,
}

impl std::fmt::Debug for CopiedProfile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CopiedProfile")
            .field("id", &self.id)
            .field("fields", &self.fields)
            .field("is_default", &self.is_default)
            .field("alt", &self.alt)
            .field("order", &self.order)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, PartialEq, Eq)]
struct CopiedChanges {
    revision: u64,
    cwd: String,
    worktree: String,
    branch: String,
    has_head: bool,
    total: usize,
    entries: Vec<(Vec<u8>, AnyoneGitChangeKind, u64, u64, bool, bool)>,
}

#[derive(Debug, Eq, PartialEq)]
struct CopiedHistoryRow {
    id: AnyoneUuid,
    project: i64,
    project_name: String,
    agent: String,
    title: Option<String>,
    model: Option<String>,
    effort: Option<String>,
    created_at: i64,
    archived_at: i64,
    cwd: String,
    recovery: AnyoneRecoveryPlan,
}

#[derive(Debug)]
struct Session {
    id: AnyoneUuid,
    core: u64,
    run_us: i64,
    read_version: u64,
    profile: i64,
    visible: bool,
    strings: [Option<String>; 6],
    created: i64,
    active: i64,
    extra_running_subcalls: usize,
}

#[derive(Debug, PartialEq, Eq)]
struct CopiedSubcall {
    id: u64,
    parent_id: u64,
    session: AnyoneUuid,
    pid: i32,
    started_at_ms: i64,
    ended_at_ms: i64,
    cpu_ns: u64,
    stdin: AnyoneSubcallStdin,
    warning: AnyoneSubcallWarning,
    warning_keyword: Option<String>,
    pending_warning: u64,
    strings: [Option<String>; 8],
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
    Notification(Option<AnyoneUuid>, i64, u64, String, String),
    Changes(u64, i64, Option<CopiedChanges>),
    Preview(
        u64,
        AnyonePreviewIssue,
        AnyonePreviewMode,
        Vec<(AnyonePreviewLineKind, usize, usize, String)>,
    ),
    History(u64, Vec<CopiedHistoryRow>),
    SubcallLog(u64, AnyoneSubcallStream, bool, String, u32),
    Timeline(u64, u64, AnyoneTimelineStatus, Vec<String>),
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
                    git: input(s.projects, s.project_count)
                        .unwrap()
                        .iter()
                        .map(|p| {
                            (
                                p.id,
                                p.git_state,
                                read(p.branch),
                                p.changed_files,
                                p.lines_added,
                                p.lines_removed,
                            )
                        })
                        .collect(),
                    fallback: s.fallback_profile_id,
                    profiles: input(s.profiles, s.profile_count)
                        .unwrap()
                        .iter()
                        .map(|p| CopiedProfile {
                            id: p.id,
                            fields: vec![
                                read(p.agent_kind),
                                read(p.name),
                                read(p.model),
                                read(p.effort),
                            ],
                            is_default: p.is_default,
                            alt: p.option_as_alt,
                            args: read(p.extra_args).unwrap(),
                            env: read(p.extra_env).unwrap(),
                            order: p.sort_order,
                        })
                        .collect(),
                    sessions: input(s.sessions, s.session_count)
                        .unwrap()
                        .iter()
                        .map(|s| Session {
                            id: s.uuid,
                            core: s.core_id,
                            run_us: s.run_us,
                            read_version: s.read_version,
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
                            extra_running_subcalls: s.extra_running_subcalls,
                        })
                        .collect(),
                    subcalls: input(s.subcalls, s.subcall_count)
                        .unwrap()
                        .iter()
                        .map(|c| CopiedSubcall {
                            id: c.id,
                            parent_id: c.parent_id,
                            session: c.session,
                            pid: c.pid,
                            started_at_ms: c.started_at_ms,
                            ended_at_ms: c.ended_at_ms,
                            cpu_ns: c.cpu_ns,
                            stdin: c.stdin_kind,
                            warning: c.warning,
                            warning_keyword: read(c.warning_keyword),
                            pending_warning: c.pending_warning,
                            strings: [
                                read(c.agent_kind),
                                read(c.model),
                                read(c.effort),
                                read(c.cwd),
                                read(c.stdout_path),
                                read(c.stderr_path),
                                read(c.result_path),
                                read(c.warning_line),
                            ],
                        })
                        .collect(),
                    active: s.app_active,
                    system_memory: s.system_mem_used_bytes,
                    running: s.running_count,
                    focused: s.has_focused.then_some(s.focused),
                })
            }
            AnyoneWorkspaceEventKind::AnyoneWorkspaceCommand
                if event.outcome == AnyoneWorkspaceOutcome::AnyoneWorkspaceFilePreview =>
            {
                assert!(event.changes.is_null() && event.snapshot.is_null());
                let value = event.preview.as_ref().unwrap();
                let rows = input(value.lines, value.line_count)
                    .unwrap()
                    .iter()
                    .map(|line| {
                        (
                            line.kind,
                            line.old_line,
                            line.new_line,
                            read(line.text).unwrap(),
                        )
                    })
                    .collect();
                Seen::Preview(event.request, value.issue, value.mode, rows)
            }
            AnyoneWorkspaceEventKind::AnyoneWorkspaceCommand
                if event.outcome == AnyoneWorkspaceOutcome::AnyoneWorkspaceChanges =>
            {
                Seen::Changes(
                    event.request,
                    event.row_id,
                    event.changes.as_ref().map(|list| CopiedChanges {
                        revision: list.revision,
                        cwd: read(list.cwd).unwrap(),
                        worktree: read(list.worktree).unwrap(),
                        branch: read(list.branch).unwrap(),
                        has_head: list.has_head,
                        total: list.total_count,
                        entries: input(list.files, list.file_count)
                            .unwrap()
                            .iter()
                            .map(|file| {
                                (
                                    input(file.path, file.path_len).unwrap().to_vec(),
                                    file.kind,
                                    file.lines_added,
                                    file.lines_removed,
                                    file.binary,
                                    file.available,
                                )
                            })
                            .collect(),
                    }),
                )
            }
            AnyoneWorkspaceEventKind::AnyoneWorkspaceCommand
                if event.outcome == AnyoneWorkspaceOutcome::AnyoneWorkspaceHistory =>
            {
                assert_eq!(event.status, AnyoneStatus::AnyoneOk);
                let history = &*event.history;
                let rows = input(history.sessions, history.session_count)
                    .unwrap()
                    .iter()
                    .map(|row| CopiedHistoryRow {
                        id: row.uuid,
                        project: row.project_id,
                        project_name: read(row.project_name).unwrap(),
                        agent: read(row.agent_kind).unwrap(),
                        title: read(row.title),
                        model: read(row.model),
                        effort: read(row.effort),
                        created_at: row.created_at,
                        archived_at: row.archived_at,
                        cwd: read(row.cwd).unwrap(),
                        recovery: row.recovery,
                    })
                    .collect();
                Seen::History(event.request, rows)
            }
            AnyoneWorkspaceEventKind::AnyoneWorkspaceCommand => Seen::Result(
                event.request,
                event.status,
                event.outcome,
                event.row_id,
                event.has_uuid.then_some(event.uuid),
            ),
            AnyoneWorkspaceEventKind::AnyoneWorkspaceNotification => Seen::Notification(
                event.has_uuid.then_some(event.uuid),
                event.notification_run_us,
                event.notification_subcall_id,
                read(event.notification_title).unwrap(),
                read(event.notification_body).unwrap(),
            ),
            AnyoneWorkspaceEventKind::AnyoneWorkspaceSubcallTimeline => {
                let view = &*event.subcall_timeline;
                let rows = input(view.items, view.item_count)
                    .unwrap()
                    .iter()
                    .map(|i| read(i.text).unwrap())
                    .collect();
                Seen::Timeline(view.id, view.subscription, view.status, rows)
            }
            AnyoneWorkspaceEventKind::AnyoneWorkspaceSubcallLog => {
                let log = &*event.subcall_log;
                Seen::SubcallLog(
                    log.id,
                    log.stream,
                    log.reset,
                    read(log.text).unwrap(),
                    log.stop_reason as u32,
                )
            }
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
                    false,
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
        // SAFETY: ws is writable, ctx lives through shutdown and home is borrowed for the call.
        let status = unsafe {
            anyone_workspace_open_cached(
                AnyoneText::borrowed(home.to_str().unwrap()),
                optional(None),
                false,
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

/// The fallback the Swift picker computed before the core reported it:
/// the Claude default, otherwise the first default by sort order and ID.
fn previous_swift_fallback(snapshot: &Snapshot) -> i64 {
    let defaults = snapshot.profiles.iter().filter(|p| p.is_default);
    defaults
        .clone()
        .find(|p| p.fields[0].as_deref() == Some("claude"))
        .or_else(|| defaults.min_by_key(|p| (p.order, p.id)))
        .map_or(0, |p| p.id)
}

const SECRET: &str = "environment-secret-b4";
const EXTRA_ARG: &str = "--not-in-a-presentation-snapshot";

#[test]
fn profile_commands_copy_update_and_promote_presets() {
    use AnyoneProfileField::*;
    use AnyoneStatus::*;
    use AnyoneWorkspaceOutcome::*;
    let home = temp();
    fs::set_permissions(home.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let mut client = Client::open(home.path()).unwrap();
    let kind = AnyoneText::borrowed("codex");
    // SAFETY: client owns the workspace, and all values and outputs live through each call.
    unsafe {
        let initial = client.snapshot(|s| s.profiles.len() == 5);
        let builtin = initial.profiles[1].id;
        let (added_outcome, first, _) =
            client.command(|ws, req| anyone_workspace_add_profile(ws, kind, req));
        assert_eq!(added_outcome, AnyoneWorkspaceProfile);
        let (_, second, _) = client.command(|ws, req| anyone_workspace_add_profile(ws, kind, req));
        assert!(first > 0 && second > first);
        let added = client.snapshot(|s| s.profiles.iter().any(|p| p.id == second));
        let preset = added.profiles.iter().find(|p| p.id == second).unwrap();
        assert_eq!(preset.fields[1].as_deref(), Some("codex 预设 2"));
        assert_eq!(preset.fields[2].as_deref(), Some("gpt-6.2-sol"));
        assert_eq!(preset.fields[3].as_deref(), Some("high"));
        assert!(!preset.is_default);
        assert_eq!(preset.args, "--no-daemon");
        assert_eq!(preset.order, 3);

        for (field, value) in [
            (AnyoneProfileName, "  自定义  "),
            (AnyoneProfileExtraArgs, "--no-daemon \"two words\""),
            (AnyoneProfileExtraEnv, "Z=value\nA=one=two"),
            (AnyoneProfileOptionAsAlt, "right"),
        ] {
            client.command(|ws, req| {
                anyone_workspace_update_profile(
                    ws,
                    second,
                    field as u32,
                    AnyoneText::borrowed(value),
                    req,
                )
            });
        }
        let edited = client.snapshot(|s| {
            s.profiles
                .iter()
                .any(|p| p.id == second && p.alt == AnyoneOptionAsAlt::AnyoneAltRight)
        });
        let preset = edited.profiles.iter().find(|p| p.id == second).unwrap();
        assert_eq!(preset.fields[0].as_deref(), Some("codex"));
        assert_eq!(preset.fields[1].as_deref(), Some("自定义"));
        assert!(!preset.is_default);
        assert_eq!(preset.args, "--no-daemon 'two words'");
        assert_eq!(preset.env, "A=one=two\nZ=value");
        assert_eq!(preset.order, 3);
        let mut request = u64::MAX;
        assert_eq!(
            anyone_workspace_update_profile(
                client.ws,
                second,
                u32::MAX,
                optional(None),
                &mut request
            ),
            AnyoneInvalidArgument
        );
        assert_eq!(request, 0);
        let bad = client.enqueue(|ws, req| {
            anyone_workspace_update_profile(
                ws,
                second,
                AnyoneProfileExtraArgs as u32,
                AnyoneText::borrowed("'"),
                req,
            )
        });
        assert!(matches!(
            client.wait(|event| matches!(event, Seen::Result(id, ..) if *id == bad)),
            Seen::Result(_, AnyoneInvalidArgument, ..)
        ));

        client.command(|ws, req| anyone_workspace_set_default_profile(ws, second, req));
        let _ = client.snapshot(|s| s.profiles.iter().any(|p| p.id == second && p.is_default));
        for (removed, successor) in [
            (second, Some(builtin)),
            (builtin, Some(first)),
            (first, None),
        ] {
            client.queued.clear();
            client.command(|ws, req| anyone_workspace_remove_profile(ws, removed, req));
            let saved = client
                .queued
                .iter()
                .rev()
                .find_map(|event| match event {
                    Seen::Snapshot(snapshot) => Some(snapshot),
                    _ => None,
                })
                .expect("deletion must publish its snapshot before its result");
            assert!(saved.profiles.iter().all(|p| p.id != removed));
            assert_eq!(saved.fallback, previous_swift_fallback(saved));
            let codex = saved
                .profiles
                .iter()
                .filter(|p| p.fields[0].as_deref() == Some("codex"));
            assert_eq!(
                codex
                    .filter(|p| p.is_default)
                    .map(|p| p.id)
                    .collect::<Vec<_>>(),
                successor.into_iter().collect::<Vec<_>>()
            );
            if successor.is_none() {
                assert!(
                    saved
                        .profiles
                        .iter()
                        .all(|p| p.fields[0].as_deref() != Some("codex"))
                );
            }
        }
        let missing =
            client.enqueue(|ws, req| anyone_workspace_set_default_profile(ws, first, req));
        assert!(matches!(
            client.wait(|event| matches!(event, Seen::Result(id, ..) if *id == missing)),
            Seen::Result(_, AnyoneWorkspaceNotFound, ..)
        ));
        let (_, recreated, _) =
            client.command(|ws, req| anyone_workspace_add_profile(ws, kind, req));
        let blank =
            client.snapshot(|s| s.profiles.iter().any(|p| p.id == recreated && p.is_default));
        let preset = blank.profiles.iter().find(|p| p.id == recreated).unwrap();
        assert_eq!(preset.fields[1].as_deref(), Some("codex 预设 1"));
        assert_eq!(preset.fields[2], None);
        assert!(preset.args.is_empty() && preset.env.is_empty());

        // Without a Claude preset the fallback becomes the first default by
        // order. Every snapshot so far must agree with the old Swift rule.
        let claude = blank
            .profiles
            .iter()
            .find(|p| p.fields[0].as_deref() == Some("claude"))
            .unwrap()
            .id;
        client.command(|ws, req| anyone_workspace_remove_profile(ws, claude, req));
        let without = client.snapshot(|s| s.profiles.iter().all(|p| p.id != claude));
        assert_ne!(without.fallback, 0);
        for snapshot in [&initial, &added, &edited, &blank, &without] {
            assert_eq!(snapshot.fallback, previous_swift_fallback(snapshot));
        }
    }
}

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
fn workspace_git_snapshot_and_one_shot_cached_and_fresh_lists() {
    use std::process::Command;

    let daemon = Embedded::new();
    let home = daemon.home.path();
    seed(home);
    let repo = home.join("git-project");
    fs::create_dir(&repo).unwrap();
    let run = |args: &[&str]| {
        assert!(
            Command::new("/usr/bin/git")
                .current_dir(&repo)
                .env_clear()
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .arg("--no-optional-locks")
                .args(args)
                .status()
                .unwrap()
                .success()
        );
    };
    run(&["init", "-q", "--template=", "-b", "topic"]);
    fs::write(repo.join("new\nfile"), b"one\ntwo\n").unwrap();
    run(&["add", "."]);

    let mut client = Client::open(home).unwrap();
    // SAFETY: the workspace and each borrowed pointer live across the call.
    unsafe {
        let (_, id, _) = client.command(|ws, request| {
            anyone_workspace_add_project(ws, AnyoneText::borrowed(repo.to_str().unwrap()), request)
        });
        let snapshot = client.snapshot(|s| s.git.iter().any(|p| p.0 == id));
        assert_eq!(
            snapshot.git,
            vec![(id, AnyoneGitState::AnyoneGitUnknown, None, 0, 0, 0)]
        );
        let first = client.enqueue(|ws, out| anyone_workspace_cached_changes(ws, id, out));
        assert!(
            matches!(client.wait(|e| matches!(e, Seen::Changes(r, ..) if *r == first)), Seen::Changes(_, p, None) if p == id)
        );
        client.command(|ws, out| anyone_workspace_refresh_git(ws, &id, 1, out));
        let snapshot =
            client.snapshot(|s| s.git.iter().any(|p| p.1 == AnyoneGitState::AnyoneGitReady));
        assert_eq!(
            snapshot.git,
            vec![(
                id,
                AnyoneGitState::AnyoneGitReady,
                Some("topic".into()),
                1,
                2,
                0
            )]
        );
        fs::write(repo.join("untracked"), b"does not count\n").unwrap();
        let cached = client.enqueue(|ws, out| anyone_workspace_cached_changes(ws, id, out));
        let fresh = client.enqueue(|ws, out| anyone_workspace_list_changes(ws, id, out));
        let expected = (
            b"new\nfile".to_vec(),
            AnyoneGitChangeKind::AnyoneGitAdded,
            2,
            0,
            false,
            true,
        );
        let list = |client: &mut Client, request| {
            let Seen::Changes(_, p, Some(list)) =
                client.wait(|e| matches!(e, Seen::Changes(r, ..) if *r == request))
            else {
                panic!("missing Git list")
            };
            assert_eq!(p, id);
            list
        };
        let earlier = list(&mut client, cached);
        let current = list(&mut client, fresh);
        assert!(earlier.revision > 0 && current.revision > earlier.revision);
        assert_eq!(
            earlier,
            CopiedChanges {
                revision: earlier.revision,
                cwd: repo.to_str().unwrap().into(),
                worktree: repo.canonicalize().unwrap().to_str().unwrap().into(),
                branch: "topic".into(),
                has_head: false,
                total: 1,
                entries: vec![expected.clone()]
            }
        );
        assert_eq!(
            current,
            CopiedChanges {
                revision: current.revision,
                cwd: earlier.cwd.clone(),
                worktree: earlier.worktree.clone(),
                branch: earlier.branch.clone(),
                has_head: false,
                total: 2,
                entries: vec![
                    expected,
                    (
                        b"untracked".to_vec(),
                        AnyoneGitChangeKind::AnyoneGitUntracked,
                        0,
                        0,
                        false,
                        true
                    )
                ],
            }
        );
        assert!(
            !client
                .queued
                .iter()
                .chain(client.rx.try_iter().collect::<Vec<_>>().iter())
                .any(|e| matches!(e, Seen::Changes(r, ..) if [first, cached, fresh].contains(r)))
        );

        let read_preview = |client: &mut Client, revision, bytes: &[u8], source, previous| {
            let command = client.enqueue(|ws, out| {
                anyone_workspace_preview_change(
                    ws,
                    id,
                    revision,
                    bytes.as_ptr(),
                    bytes.len(),
                    source,
                    previous,
                    out,
                )
            });
            let Seen::Preview(_, issue, mode, rows) =
                client.wait(|e| matches!(e, Seen::Preview(r, ..) if *r == command))
            else {
                unreachable!()
            };
            (command, issue, mode, rows)
        };
        use AnyonePreviewIssue::*;
        use AnyonePreviewMode::*;
        assert_eq!(
            read_preview(&mut client, earlier.revision, b"new\nfile", false, 0).1,
            AnyonePreviewChanged
        );
        let (token, issue, mode, rows) =
            read_preview(&mut client, current.revision, b"new\nfile", false, 0);
        assert_eq!((issue, mode), (AnyonePreviewOK, AnyonePreviewDiff));
        assert_eq!(rows.len(), 3);
        assert_eq!(
            rows[2],
            (AnyonePreviewLineKind::AnyoneLineAdded, 0, 2, "two".into())
        );
        let (_, issue, mode, rows) =
            read_preview(&mut client, current.revision, b"new\nfile", true, token);
        assert_eq!((issue, mode), (AnyonePreviewOK, AnyonePreviewSource));
        assert_eq!(rows.len(), 2);
        assert_eq!(
            read_preview(&mut client, current.revision, b"untracked", true, token).1,
            AnyonePreviewChanged
        );
        assert_eq!(
            read_preview(&mut client, current.revision, b"new\\nfile", true, 0).1,
            AnyonePreviewMissing
        );

        // The fresh list just completed. A new request waits for the cooldown.
        let pending = client.enqueue(|ws, out| anyone_workspace_list_changes(ws, id, out));
        let barrier = client.enqueue(|ws, out| anyone_workspace_cached_changes(ws, id, out));
        assert_eq!(list(&mut client, barrier).total, 2);
        let check = |client: &mut Client, version, bytes: &[u8]| {
            let request = client.enqueue(|ws, out| {
                anyone_workspace_check_change(ws, id, version, bytes.as_ptr(), bytes.len(), out)
            });
            let Seen::Result(_, result, ..) =
                client.wait(|event| matches!(event, Seen::Result(r, ..) if *r == request))
            else {
                unreachable!()
            };
            result
        };
        use AnyoneStatus::{AnyoneDirectoryUnverified, AnyoneOk};
        assert_eq!(
            check(&mut client, earlier.revision, b"new\nfile"),
            AnyoneDirectoryUnverified
        );
        assert_eq!(check(&mut client, current.revision, b"new\nfile"), AnyoneOk);
        assert_eq!(
            check(&mut client, current.revision, b"new\\nfile"),
            AnyoneDirectoryUnverified
        );
        assert_eq!(
            check(&mut client, current.revision, b"/etc/hosts"),
            AnyoneDirectoryUnverified
        );
        fs::rename(repo.join("untracked"), repo.join("old")).unwrap();
        fs::write(repo.join("untracked"), b"new").unwrap();
        assert_eq!(
            check(&mut client, current.revision, b"untracked"),
            AnyoneDirectoryUnverified
        );
        client.close();
        assert!(!client.queued.iter().chain(client.rx.try_iter().collect::<Vec<_>>().iter())
            .any(|event| matches!(event, Seen::Changes(request, ..) | Seen::Result(request, ..) if *request == pending)));
    }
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
    let shell = s.profiles.iter().find(|p| p.id == profile).unwrap();
    assert_eq!(
        shell.fields,
        vec![
            Some("shell".into()),
            Some("终端".into()),
            Some(String::new()),
            None
        ]
    );
    assert!(shell.is_default);
    assert_eq!(shell.alt, AnyoneOptionAsAlt::AnyoneAltRight);
    assert_eq!(shell.args, EXTRA_ARG);
    assert_eq!(shell.env, format!("M2_B4_SECRET={SECRET}"));
    assert_eq!(shell.order, 4);
    for kind in ["claude", "codex", "agy", "pi", "shell"] {
        assert_eq!(
            s.profiles
                .iter()
                .filter(|p| p.is_default && p.fields[0].as_deref() == Some(kind))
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
        for count in [0, 1, usize::MAX] {
            request = u64::MAX;
            assert_eq!(
                anyone_workspace_finish_exited(
                    client.ws,
                    std::ptr::null(),
                    count,
                    false,
                    &mut request
                ),
                AnyoneInvalidArgument
            );
            assert_eq!(request, 0);
        }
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
        assert_eq!(s.running, 0);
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
        let focused = client.snapshot(|s| {
            s.focused == Some(uuid)
                && s.sessions[0].visible
                && s.sessions[0].strings[4].as_deref() == Some("")
        });
        let session = &focused.sessions[0];
        assert!(session.run_us > 0 && session.read_version > 0);
        let reading = AnyoneReading {
            uuid,
            core_id: core,
            run_us: session.run_us,
            version: session.read_version,
        };
        client.command(|ws, out| anyone_workspace_set_window_visible(ws, true, out));
        client.command(|ws, out| {
            anyone_workspace_set_reader_at(ws, &reading, anyone_workspace_event_time(), out)
        });
        client.command(|ws, out| {
            anyone_workspace_set_reader_at(ws, ptr::null(), anyone_workspace_event_time(), out)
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
        let restored = reopened.snapshot(|s| s.sessions.iter().any(|row| row.core != 0));
        assert_eq!(restored.sessions[0].id, uuid);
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

#[test]
fn workspace_abi_copies_real_subcall_and_follows_its_log() {
    let daemon = Embedded::new();
    let home = daemon.home.path().canonicalize().unwrap();
    let dir = home.to_str().unwrap();
    let fake = home.join("codex");
    fs::write(
        &fake,
        r#"#!/bin/sh
./agy --add-dir '-p' -p '--model=SECRET' --effort=SECRET &
printf 'first result\n' > result
printf 'ERROR: not logged in.\n' >&2
printf '%s\n' "$$" > ready
while [ ! -e finish ]; do /bin/sleep .025; done
"#,
    )
    .unwrap();
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o700)).unwrap();
    for kind in ["claude", "agy"] {
        let path = home.join(kind);
        fs::write(
            &path,
            format!(
                "#!/bin/sh\n: > ready-{kind}\nwhile [ ! -e finish ]; do /bin/sleep .025; done\n"
            ),
        )
        .unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let runtime = daemon.runtime(Box::new(|_, _| {}));
    let uuid = crate::test_support::uuid();
    let spawned = runtime.spawn_resolved(uuid, crate::agents::LaunchSpec {
        argv: ["/bin/sh", "-c", r#"
            ./codex exec --ephemeral -m gpt-sol -c model_reasoning_effort=high -o result </dev/null >stdout 2>stderr &
            ./claude -p --resume --system-prompt '--model=SECRET' \
                --resume --system-prompt '--model=gpt-SECRET' --from-pr --append-system-prompt '-m SECRET' \
                --settings '--effort=SECRET' --mcp-config '--model=SECRET' \
                -- 'literal --model=SECRET -m SECRET --effort=SECRET' &
            wait
        "#]
            .map(Into::into).to_vec(),
        cwd: home.clone(),
        env: vec![],
        ignored_env: vec![],
    }, state::Size { cols: 80, rows: 24, cell_w: 8, cell_h: 16 }, Default::default()).unwrap();
    let started = crate::observe::start_time(spawned.pid).unwrap().unwrap();
    let (mut db, _) = store::Store::open_at(&home).unwrap();
    let project_id = db
        .insert_project(&store::ProjectFields {
            key: dir.into(),
            name: "subcall".into(),
            root_path: dir.into(),
            git_common_dir: None,
            sort_order: 0,
            created_at: 0,
        })
        .unwrap();
    let profile = db
        .load()
        .unwrap()
        .profiles
        .into_iter()
        .find(|p| p.fields.agent_kind == "codex")
        .unwrap();
    let id = std::str::from_utf8(uuid.as_bytes()).unwrap();
    db.insert_session_with_fingerprint(
        &store::NewSession {
            id,
            project_id,
            cwd: dir,
            launch: store::SessionLaunch::Profile(profile.id),
            status: store::SessionStatus {
                state: "Ready",
                unread: false,
                last_active_at: 1,
            },
            created_at: 1,
        },
        Some((spawned.pid as u32, started)),
    )
    .unwrap();
    drop(db);
    drop(runtime);
    let mut pid = None;
    eventually(|| {
        pid = fs::read_to_string(home.join("ready"))
            .ok()
            .and_then(|s| s.trim().parse::<i32>().ok());
        pid.is_some() && home.join("ready-claude").exists() && home.join("ready-agy").exists()
    });
    let pid = pid.unwrap();
    let mut client = Client::open(&home).unwrap();
    let snapshot = client.snapshot(|s| s.subcalls.len() == 3);
    // The callback copied the complete snapshot, including every subcall text field.
    assert!(!format!("{snapshot:?}").contains("SECRET"));
    for kind in ["claude", "agy"] {
        let call = snapshot
            .subcalls
            .iter()
            .find(|c| c.strings[0].as_deref() == Some(kind))
            .unwrap();
        assert_eq!(call.strings[1..3], [None, None]);
    }
    let call = snapshot.subcalls.iter().find(|c| c.pid == pid).unwrap();
    assert_ne!(call.id, 0);
    assert_eq!(call.parent_id, 0);
    for other in &snapshot.subcalls {
        let nested = other.strings[0].as_deref() == Some("agy");
        assert_eq!(other.parent_id, if nested { call.id } else { 0 });
    }
    assert_eq!(call.session, uuid.into());
    assert_eq!(call.pid, pid);
    assert_eq!(
        call.started_at_ms,
        crate::observe::start_time(pid).unwrap().unwrap() / 1000
    );
    assert_eq!(call.ended_at_ms, 0);
    assert_eq!(call.stdin, AnyoneSubcallStdin::AnyoneSubcallStdinDevNull);
    assert_eq!(call.warning, AnyoneSubcallWarning::AnyoneSubcallWarningLog);
    assert_ne!(call.pending_warning, 0);
    assert_eq!(call.warning_keyword.as_deref(), Some("not logged in"));
    assert_eq!(
        call.strings,
        [
            Some("codex".into()),
            Some("gpt-sol".into()),
            Some("high".into()),
            Some(dir.into()),
            Some(format!("{dir}/stdout")),
            Some(format!("{dir}/stderr")),
            Some(format!("{dir}/result")),
            Some("ERROR: not logged in.".into()),
        ]
    );
    assert_eq!(snapshot.sessions[0].extra_running_subcalls, 0);

    // SAFETY: Client owns the workspace and lends exclusive request storage.
    unsafe {
        let mut request = u64::MAX;
        assert_eq!(
            anyone_workspace_follow_subcall_log(client.ws, call.id, u32::MAX, &mut request),
            AnyoneStatus::AnyoneInvalidArgument
        );
        assert_eq!(request, 0);
        client.command(|ws, out| anyone_workspace_set_app_active(ws, true, out));
        client.command(|ws, out| anyone_workspace_set_window_visible(ws, true, out));
        client.command(|ws, out| {
            anyone_workspace_read_subcall_warning(
                ws,
                call.session,
                snapshot.sessions[0].run_us,
                call.id,
                call.pending_warning,
                out,
            )
        });
        let seen = client.snapshot(|s| {
            s.subcalls
                .iter()
                .any(|c| c.id == call.id && c.pending_warning == 0)
        });
        let evidence = seen.subcalls.iter().find(|c| c.id == call.id).unwrap();
        assert_eq!(evidence.warning, call.warning);
        assert_eq!(evidence.strings[7], call.strings[7]);
        assert_eq!(seen.focused, snapshot.focused);
        client.command(|ws, out| {
            anyone_workspace_follow_subcall_log(
                ws,
                call.id,
                AnyoneSubcallStream::AnyoneSubcallResult as u32,
                out,
            )
        });
        let log = client.wait(|e| matches!(e, Seen::SubcallLog(..)));
        let Seen::SubcallLog(id, stream, reset, text, stop_reason) = log else {
            unreachable!()
        };
        assert_eq!(
            (id, stream, reset, text.as_str(), stop_reason),
            (
                call.id,
                AnyoneSubcallStream::AnyoneSubcallResult,
                true,
                "first result\n",
                0,
            )
        );
        client.command(|ws, out| anyone_workspace_follow_subcall_timeline(ws, call.id, 73, out));
        let timeline = client.wait(|e| matches!(e, Seen::Timeline(..)));
        assert!(matches!(timeline,
            Seen::Timeline(id, 73, AnyoneTimelineStatus::AnyoneTimelineUnavailable, items)
                if id == call.id && items.is_empty()));
        client.command(|ws, out| anyone_workspace_stop_subcall_log(ws, out));
    }

    fs::write(home.join("finish"), b"").unwrap();
    let done = client.snapshot(|s| {
        s.subcalls
            .iter()
            .any(|c| c.id == call.id && c.ended_at_ms > 0)
    });
    let ended = done.subcalls.iter().find(|c| c.id == call.id).unwrap();
    assert_eq!(ended.warning, AnyoneSubcallWarning::AnyoneSubcallWarningLog);
    assert_eq!(ended.pending_warning, 0);
}

#[test]
fn notification_samples_preserve_dispatch_and_subcall_in_the_callback() {
    let (tx, rx) = mpsc::channel();
    let mut ctx = Context {
        tx,
        handle: AtomicPtr::new(ptr::null_mut()),
        home: PathBuf::new(),
    };
    let owner = Uuid::new(*b"00000001-0000-4000-8000-000000000001").unwrap();
    for (variant, run, id, title, body) in [
        (
            4,
            9_007_199_254_740_993,
            0,
            "会话提醒",
            "claude · 等你确认权限",
        ),
        (5, i64::MAX, u64::MAX, "子调用提醒", "codex · 日志中有告警"),
    ] {
        assert!(emit_sample(
            variant,
            receive,
            ptr::from_mut(&mut ctx).cast()
        ));
        let Seen::Notification(uuid, run_us, subcall, heading, message) = rx.try_recv().unwrap()
        else {
            panic!("missing notification");
        };
        assert_eq!((uuid, run_us, subcall), (Some(owner.into()), run, id));
        assert_eq!((heading.as_str(), message.as_str()), (title, body));
    }
}

#[test]
fn timeline_rows_are_borrowed_only_for_the_callback() {
    let (tx, rx) = mpsc::channel();
    let mut ctx = Context {
        tx,
        handle: AtomicPtr::new(ptr::null_mut()),
        home: PathBuf::new(),
    };
    let callback = ForeignCallback {
        function: receive,
        ctx: ptr::from_mut(&mut ctx).cast(),
    };
    callback.emit(state::Event::SubcallTimeline(state::TimelineSnapshot {
        id: 19,
        subscription: 3,
        status: state::TimelineStatus::Complete,
        model: Some("sol"),
        effort: Some("high"),
        tokens: Some(18),
        omitted: 0,
        items: &[
            state::TimelineItem {
                sequence: 1,
                kind: state::TimelineKind::Command,
                text: "command".to_owned(),
                exit_code: Some(7),
                succeeded: Some(false),
            },
            state::TimelineItem {
                sequence: 2,
                kind: state::TimelineKind::Reply,
                text: "完成".to_owned(),
                exit_code: None,
                succeeded: None,
            },
        ]
        .into(),
    }));
    assert!(matches!(rx.try_recv().unwrap(),
        Seen::Timeline(19, 3, AnyoneTimelineStatus::AnyoneTimelineComplete, items)
            if items == ["command", "完成"]));
}

#[test]
fn subcall_log_stop_reason_is_forwarded_without_text_or_reset() {
    let (tx, rx) = mpsc::channel();
    let mut ctx = Context {
        tx,
        handle: AtomicPtr::new(ptr::null_mut()),
        home: PathBuf::new(),
    };
    let callback = ForeignCallback {
        function: receive,
        ctx: ptr::from_mut(&mut ctx).cast(),
    };
    callback.emit(state::Event::SubcallLog(state::SubcallLog {
        id: 42,
        stream: state::SubcallStream::Stderr,
        reset: false,
        text: "",
        stop_reason: state::SubcallLogStopReason::FileReplaced,
    }));
    assert!(matches!(
        rx.try_recv().unwrap(),
        Seen::SubcallLog(42, AnyoneSubcallStream::AnyoneSubcallStderr, false, text, 1)
            if text.is_empty()
    ));
}

#[test]
fn history_commands_copy_rows_and_return_session_ids_and_status() {
    let temp = temp();
    let home = temp.path();
    fs::set_permissions(home, fs::Permissions::from_mode(0o700)).unwrap();
    let uuid = crate::test_support::uuid();
    let id = std::str::from_utf8(uuid.as_bytes()).unwrap();
    let (mut store, _) = store::Store::open_at(home).unwrap();
    let project = crate::test_support::project(&mut store, home, "history", "项目");
    store
        .insert_session(&store::NewSession {
            id,
            project_id: project,
            cwd: home.to_str().unwrap(),
            launch: store::SessionLaunch::Profile(2),
            status: store::SessionStatus {
                state: "Exited",
                unread: false,
                last_active_at: 1,
            },
            created_at: 1,
        })
        .unwrap();
    store
        .set_session_title(id, Some("中文 Topic"), true)
        .unwrap();
    store.archive_session(id, 123).unwrap();
    drop(store);
    let mut client = Client::open(home).unwrap();

    // SAFETY: the client owns the live handle, and all argument buffers live through each call.
    unsafe {
        let mut filter = String::from("中文 tOpIc");
        let request = client.enqueue(|ws, out| {
            anyone_workspace_list_history(ws, project, AnyoneText::borrowed(&filter), out)
        });
        filter.clear();
        let Seen::History(_, rows) =
            client.wait(|e| matches!(e, Seen::History(id, _) if *id == request))
        else {
            unreachable!()
        };
        assert_eq!(
            rows,
            [CopiedHistoryRow {
                id: uuid.into(),
                project,
                project_name: "项目".into(),
                agent: "codex".into(),
                title: Some("中文 Topic".into()),
                model: Some("gpt-6.2-sol".into()),
                effort: Some("high".into()),
                created_at: 1,
                archived_at: 123,
                cwd: home.to_str().unwrap().to_owned(),
                recovery: AnyoneRecoveryPlan::AnyoneRecoveryFresh,
            }]
        );
        assert_eq!(
            client.command(|ws, out| anyone_workspace_reopen_session(ws, ptr::null(), out)),
            (
                AnyoneWorkspaceOutcome::AnyoneWorkspaceSessionId,
                0,
                Some(uuid.into())
            )
        );
        assert_eq!(
            client.command(|ws, out| anyone_workspace_reopen_session(ws, &uuid.into(), out)),
            (
                AnyoneWorkspaceOutcome::AnyoneWorkspaceSessionId,
                0,
                Some(uuid.into())
            )
        );
        let request =
            client.enqueue(|ws, out| anyone_workspace_list_history(ws, 0, optional(None), out));
        let Seen::History(_, rows) =
            client.wait(|e| matches!(e, Seen::History(id, _) if *id == request))
        else {
            unreachable!()
        };
        assert!(rows.is_empty());
        let request = client
            .enqueue(|ws, out| anyone_workspace_reopen_session(ws, &AnyoneUuid::default(), out));
        assert!(matches!(
            client.wait(|e| matches!(e, Seen::Result(id, ..) if *id == request)),
            Seen::Result(_, AnyoneStatus::AnyoneWorkspaceNotFound, _, _, None),
        ));
        let bad_filter = [0xff];
        let mut out = 42;
        assert_eq!(
            anyone_workspace_list_history(
                client.ws,
                0,
                AnyoneText {
                    ptr: bad_filter.as_ptr(),
                    len: 1
                },
                &mut out
            ),
            AnyoneStatus::AnyoneInvalidArgument
        );
        assert_eq!(out, 0);
        assert_eq!(
            AnyoneStatus::from(state::Error::DaemonUpdating),
            AnyoneStatus::AnyoneDaemonUpdating
        );
    }
}

#[test]
fn c_workspace_layout_matches_rust_and_compiles_with_stdio_in_either_order() {
    use std::io::Write;
    use std::mem::{offset_of, size_of};
    use std::process::{Command, Stdio};

    let include = Path::new(env!("CARGO_MANIFEST_DIR")).join("include");
    for headers in [
        "#include <stdio.h>\n#include \"anyone_core.h\"",
        "#include \"anyone_core.h\"\n#include <stdio.h>",
    ] {
        let mut compiler = Command::new("/usr/bin/cc")
            .args(["-std=c11", "-Wall", "-Werror", "-fsyntax-only", "-I"])
            .arg(&include)
            .args(["-x", "c", "-"])
            .stdin(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = compiler.stdin.take().unwrap();
        writeln!(
            input,
            "{headers}\nAnyoneSubcallStdin f(AnyoneSubcallSnapshot s) {{ return s.stdin_kind; }}"
        )
        .unwrap();
        macro_rules! layout {
            ($ty:ident, $($field:ident),+ $(,)?) => {{
                writeln!(input, "_Static_assert(sizeof({}) == {}, \"size\");", stringify!($ty), size_of::<$ty>()).unwrap();
                $(writeln!(input, "_Static_assert(offsetof({}, {}) == {}, \"offset\");", stringify!($ty), stringify!($field), offset_of!($ty, $field)).unwrap();)+
            }};
        }
        layout!(
            AnyoneQuotaSnapshot,
            agent_kind,
            account_id,
            window,
            used_percent,
            resets_at_ms,
            observed_at_ms,
            expires_at_ms
        );
        layout!(
            AnyoneWorkspaceSession,
            run_us,
            read_version,
            quota_account_id,
            quota_pool,
            cost_usd,
            observed_effort,
            shell_agent,
            shell_status
        );
        layout!(
            AnyoneProjectSnapshot,
            git_cwd,
            worktree,
            git_refreshing,
            git_revision
        );
        layout!(
            AnyoneGitChangeList,
            files,
            file_count,
            total_count,
            revision,
            cwd,
            worktree,
            branch,
            has_head
        );
        layout!(AnyoneReading, uuid, core_id, run_us, version);
        layout!(AnyoneFrame, missing_count, at_live_edge);
        layout!(
            AnyoneSubcallSnapshot,
            warning_line,
            warning_keyword,
            pending_warning,
            automatic_log
        );
        layout!(AnyoneWorkspaceSnapshot, quotas, quota_count);
        layout!(
            AnyoneWorkspaceSnapshot,
            has_archived_sessions,
            history_revision
        );
        layout!(
            AnyoneWorkspaceEvent,
            changes,
            history,
            recovery,
            worktree,
            branch,
            notification_subcall_id,
            notification_run_us
        );
        layout!(AnyoneHistoryList, sessions, session_count);
        layout!(
            AnyoneArchivedSession,
            uuid,
            project_id,
            project_name,
            title,
            created_at,
            archived_at,
            cwd,
            recovery
        );
        drop(input);
        let result = compiler.wait_with_output().unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
    }
}

#[test]
fn workspace_session_exposes_observed_usage_during_callback() {
    let uuid = crate::test_support::uuid();
    let mut snapshot = state::WorkspaceSnapshot {
        companion: state::CompanionSnapshot {
            today: 12,
            yesterday: 4,
            event: Some(state::CompanionEvent::Finished(uuid, 720)),
        },
        projects: Vec::new(),
        profiles: Vec::new(),
        fallback_profile: None,
        sessions: vec![state::SessionSnapshot {
            uuid,
            project_id: 1,
            cwd: "/tmp".into(),
            agent_kind: "claude".into(),
            profile_id: None,
            model: Some("configured".into()),
            effort: None,
            option_as_alt: "none".into(),
            title: None,
            title_is_manual: false,
            shell_agent: None,
            shell_status: None,
            lifecycle: state::Lifecycle::Ready,
            unread: false,
            run_us: 7,
            read_version: 0,
            core_id: None,
            pid: None,
            pid_started_at: None,
            finished_run: None,
            exit_screen_empty: false,
            remaining_processes: false,
            verifying_exit: false,
            replay_truncated: None,
            last_exit_code: None,
            last_exit_signal: None,
            last_error: None,
            recovery_confirmation: false,
            adopted: false,
            can_excerpt: false,
            visible: false,
            displaced: false,
            created_at: 1,
            last_active_at: 2,
            extra_running_subcalls: 0,
            observed_model: Some("observed".into()),
            tokens_input: 11,
            tokens_cache_read: 22,
            tokens_cache_write: 33,
            tokens_output: 444,
            tokens_reasoning: 55,
            context_tokens: 66,
            output_tokens_per_second: 111.25,
            quota_account_id: 4,
            cost_usd: Some(0.75),
            observed_effort: Some("high".into()),
        }],
        subcalls: Vec::new(),
        running_count: 0,
        daemon_outdated: false,
        daemon_updating: false,
        daemon_alive_sessions: 0,
        daemon_generation: 0,
        daemon_alive_sessions_valid: false,
        prevent_sleep: false,
        focused: None,
        app_active: true,
        environment_refresh: None,
        system_cpu_percent: 19.5,
        system_cpu_history: vec![11.0, 19.5],
        system_mem_used_bytes: 512,
        system_mem_total_bytes: 1024,
        system_network: Some([5_200, 180]),
        has_archived_sessions: true,
        history_revision: 7,
        quotas: vec![
            state::QuotaSnapshot {
                agent_kind: "claude".into(),
                account_id: 4,
                window: "5h",
                used_percent: 11.25,
                resets_at_ms: Some(1017),
                observed_at_ms: 1016,
            },
            state::QuotaSnapshot {
                agent_kind: "claude".into(),
                account_id: 4,
                window: "7d",
                used_percent: 22.5,
                resets_at_ms: None,
                observed_at_ms: 1016,
            },
        ],
    };
    let mut copied = Vec::new();
    with_snapshot(&snapshot, |snapshot| {
        assert_eq!(snapshot.session_count, 1);
        assert_eq!(snapshot.quota_count, 2);
        assert_eq!(snapshot.system_cpu_percent, 19.5);
        assert_eq!(snapshot.system_mem_used_bytes, 512);
        assert_eq!(snapshot.system_mem_total_bytes, 1024);
        assert!(snapshot.system_network_valid);
        assert_eq!(snapshot.system_network, [5_200, 180]);
        assert!(snapshot.has_archived_sessions);
        assert_eq!(snapshot.history_revision, 7);
        let hint = snapshot.companion;
        assert_eq!((hint.today, hint.yesterday), (12, 4));
        assert_eq!(hint.kind, AnyoneCompanionKind::AnyoneCompanionFinished);
        assert_eq!(hint.session, uuid.into());
        assert_eq!(hint.elapsed_seconds, 720);
        // SAFETY: the array and all its text buffers are live during this callback.
        unsafe {
            let history = input(
                snapshot.system_cpu_history,
                snapshot.system_cpu_history_count,
            )
            .unwrap();
            assert_eq!(history, [11.0, 19.5]);
            let row = &*snapshot.sessions;
            assert_eq!(row.quota_account_id, 4);
            assert_eq!(row.quota_pool, AnyoneQuotaPool::AnyoneQuotaPrimary);
            assert_eq!(row.cost_usd, 0.75);
            copied.push(text(row.observed_effort).unwrap().to_owned());
            let quotas = std::slice::from_raw_parts(snapshot.quotas, snapshot.quota_count);
            for quota in quotas {
                assert_eq!(text(quota.agent_kind).unwrap(), "claude");
                assert_eq!(quota.account_id, row.quota_account_id);
                assert_eq!(quota.observed_at_ms, 1016);
                copied.push(text(quota.window).unwrap().to_owned());
            }
            assert_eq!(
                (quotas[0].used_percent, quotas[0].resets_at_ms),
                (11.25, 1017)
            );
            assert_eq!(quotas[0].expires_at_ms, 1017);
            assert_eq!(quotas[1].expires_at_ms, 1016 + 7 * 86_400_000);
            assert_eq!((quotas[1].used_percent, quotas[1].resets_at_ms), (22.5, 0));
            assert_eq!(text(row.model).unwrap(), "configured");
            assert_eq!(text(row.observed_model).unwrap(), "observed");
            assert_eq!(
                [
                    row.tokens_input,
                    row.tokens_cache_read,
                    row.tokens_cache_write,
                    row.tokens_output,
                    row.tokens_reasoning,
                    row.context_tokens
                ],
                [11, 22, 33, 444, 55, 66]
            );
            assert_eq!(row.output_tokens_per_second, 111.25);
        }
    });
    // A different reported model supersedes the preset, even when unknown.
    use AnyoneQuotaPool::*;
    snapshot.sessions[0].model = Some("gemini-4-neon-high".into());
    for (kind, account, observed, pool) in [
        ("agy", 4, None, AnyoneQuotaPrimary),
        ("agy", 4, Some("Gemini 4 Argon"), AnyoneQuotaPrimary),
        ("agy", 4, Some("GEMINI"), AnyoneQuotaPrimary),
        ("agy", 4, Some("3P-other"), AnyoneQuotaPartner),
        ("agy", 4, Some("3p-"), AnyoneQuotaUnknown),
        ("agy", 4, Some("geminix"), AnyoneQuotaUnknown),
        ("agy", 4, Some("未知模型"), AnyoneQuotaUnknown),
        ("agy", 0, Some("3p-other"), AnyoneQuotaUnknown),
        ("shell", 4, Some("gemini"), AnyoneQuotaUnknown),
        ("pi", 4, None, AnyoneQuotaUnknown),
        ("codex", 4, None, AnyoneQuotaPrimary),
    ] {
        let row = &mut snapshot.sessions[0];
        row.agent_kind = kind.into();
        row.quota_account_id = account;
        row.observed_model = observed.map(str::to_owned);
        with_snapshot(&snapshot, |view| {
            // SAFETY: the session is borrowed for this callback.
            assert_eq!(unsafe { (*view.sessions).quota_pool }, pool);
        });
    }
    snapshot.sessions[0].observed_model = None;
    snapshot.sessions[0].context_tokens = 0;
    snapshot.sessions[0].output_tokens_per_second = 0.0;
    snapshot.sessions[0].cost_usd = None;
    snapshot.sessions[0].observed_effort = None;
    snapshot.quotas.clear();
    snapshot.system_cpu_percent = -1.0;
    snapshot.system_cpu_history.clear();
    snapshot.system_mem_used_bytes = 0;
    snapshot.system_mem_total_bytes = 0;
    with_snapshot(&snapshot, |snapshot| {
        // SAFETY: snapshot still owns a live, nonempty array during the callback.
        let row = unsafe { &*snapshot.sessions };
        assert!(row.observed_model.ptr.is_null());
        assert_eq!(row.observed_model.len, 0);
        assert_eq!(row.context_tokens, 0);
        assert_eq!(row.output_tokens_per_second, 0.0);
        assert!(row.cost_usd < 0.0);
        assert!(row.observed_effort.ptr.is_null());
        assert_eq!(snapshot.quota_count, 0);
        assert!(snapshot.quotas.is_null());
        assert_eq!(snapshot.system_cpu_percent, -1.0);
        assert_eq!(snapshot.system_cpu_history_count, 0);
        assert!(snapshot.system_cpu_history.is_null());
        assert_eq!(snapshot.system_mem_used_bytes, 0);
        assert_eq!(snapshot.system_mem_total_bytes, 0);
    });
    drop(snapshot);
    assert_eq!(copied, ["high", "5h", "7d"]);
}

#[test]
fn visible_window_can_opt_into_system_sampling_without_app_activation() {
    let daemon = Embedded::new();
    let mut client = Client::open(daemon.home.path()).unwrap();
    assert_eq!(client.snapshot(|_| true).system_memory, 0);
    // SAFETY: Client retains the live workspace and supplies the writable output.
    unsafe {
        assert_eq!(
            client
                .command(|ws, out| anyone_workspace_set_window_visible(ws, true, out))
                .0,
            AnyoneWorkspaceOutcome::AnyoneWorkspaceDone
        );
        assert_eq!(
            client
                .command(|ws, out| anyone_workspace_set_system_metrics(ws, true, out))
                .0,
            AnyoneWorkspaceOutcome::AnyoneWorkspaceDone
        );
        assert!(!client.snapshot(|s| s.system_memory > 0).active);
        assert_eq!(
            client
                .command(|ws, out| anyone_workspace_set_system_metrics(ws, false, out))
                .0,
            AnyoneWorkspaceOutcome::AnyoneWorkspaceDone
        );
        assert_eq!(
            client
                .command(|ws, out| anyone_workspace_set_window_visible(ws, false, out))
                .0,
            AnyoneWorkspaceOutcome::AnyoneWorkspaceDone
        );
    }
}

use super::*;
use crate::{env, git};
use anyoned::protocol::Uuid;
use std::{cell::Cell, ffi::c_void, os::unix::ffi::OsStrExt, path::PathBuf, ptr};

impl From<state::RecoveryPlan> for AnyoneRecoveryPlan {
    fn from(plan: state::RecoveryPlan) -> Self {
        use state::RecoveryPlan::*;
        match plan {
            Resume => Self::AnyoneRecoveryResume,
            Fresh => Self::AnyoneRecoveryFresh,
            Shell => Self::AnyoneRecoveryShell,
            ChoosePreset => Self::AnyoneRecoveryChoosePreset,
            DirectoryUnavailable => Self::AnyoneRecoveryMissingDirectory,
            DataDirectoryChanged => Self::AnyoneRecoveryDataDirectoryChanged,
            PermissionDenied => Self::AnyoneRecoveryPermissionDenied,
            Unverified => Self::AnyoneRecoveryUnverified,
        }
    }
}

impl From<state::Error> for AnyoneStatus {
    fn from(error: state::Error) -> Self {
        use state::Error::*;
        match error {
            System(_) => Self::AnyoneSystemError,
            Store(_) | DaemonReconcile(_) => Self::AnyoneStoreError,
            Runtime(error) => error.into(),
            SpawnUncertain => Self::AnyoneSpawnUncertain,
            Stopped => Self::AnyoneStopped,
            AlreadyRunning => Self::AnyoneAlreadyRunning,
            HomeConflict => Self::AnyoneHomeConflict,
            NotFound => Self::AnyoneWorkspaceNotFound,
            MissingTerminalProfile => Self::AnyoneMissingTerminalProfile,
            DirectoryUnverified => Self::AnyoneDirectoryUnverified,
            Invalid | InvalidProfile(_) => Self::AnyoneInvalidArgument,
            ProjectInUse => Self::AnyoneProjectInUse,
            AdoptionUnavailable(_) => Self::AnyoneAdoptionUnavailable,
            ProcessWatchUnavailable(_) => Self::AnyoneProcessWatchUnavailable,
            OldProcessRunning => Self::AnyoneOldProcessRunning,
            OldProcessUnavailable | RecoveryConfirmationRequired => {
                Self::AnyoneOldProcessUnavailable
            }
            DaemonUpdating => Self::AnyoneDaemonUpdating,
            DaemonRestartTimedOut => Self::AnyoneDaemonRestartTimedOut,
            DaemonAdoptionPending => Self::AnyoneDaemonAdoptionPending,
            Detached | SessionDisplaced(_) => Self::AnyoneWorkspaceDetached,
            Launch(crate::agents::LaunchError::CwdUnavailable) => {
                Self::AnyoneRecoveryCwdUnavailable
            }
            Launch(_) => Self::AnyoneLaunchError,
        }
    }
}

impl From<Uuid> for AnyoneUuid {
    fn from(uuid: Uuid) -> Self {
        let mut digits = uuid.as_bytes().iter().filter(|&&b| b != b'-');
        let mut next = || (*digits.next().unwrap() as char).to_digit(16).unwrap() as u8;
        Self {
            bytes: std::array::from_fn(|_| (next() << 4) | next()),
        }
    }
}

impl From<AnyoneUuid> for Uuid {
    fn from(uuid: AnyoneUuid) -> Self {
        let mut text = [b'-'; 36];
        let mut digits = uuid.bytes.into_iter().flat_map(|b| [b >> 4, b & 0xf]);
        for i in (0..36).filter(|i| !matches!(i, 8 | 13 | 18 | 23)) {
            text[i] = b"0123456789abcdef"[usize::from(digits.next().unwrap())];
        }
        Uuid::new(text).unwrap()
    }
}

impl From<&str> for AnyoneOptionAsAlt {
    fn from(value: &str) -> Self {
        match value {
            "false" => Self::AnyoneAltNone,
            "left" => Self::AnyoneAltLeft,
            "right" => Self::AnyoneAltRight,
            _ => Self::AnyoneAltBoth,
        }
    }
}

impl From<state::Lifecycle> for AnyoneLifecycle {
    fn from(value: state::Lifecycle) -> Self {
        use state::{Lifecycle::*, WaitingKind};
        match value {
            Starting => Self::AnyoneStarting,
            Running => Self::AnyoneRunning,
            WaitingInput(WaitingKind::Permission) => Self::AnyoneWaitingPermission,
            WaitingInput(WaitingKind::Question) => Self::AnyoneWaitingQuestion,
            WaitingInput(WaitingKind::Auth) => Self::AnyoneWaitingAuth,
            Ready => Self::AnyoneReady,
            Error => Self::AnyoneError,
            Exited => Self::AnyoneExited,
            Dormant => Self::AnyoneDormant,
            Closing => Self::AnyoneClosing,
        }
    }
}

fn optional(value: Option<&str>) -> AnyoneText {
    value.map_or(
        AnyoneText {
            ptr: ptr::null(),
            len: 0,
        },
        AnyoneText::borrowed,
    )
}

fn array<T>(items: &[T]) -> *const T {
    if items.is_empty() {
        ptr::null()
    } else {
        items.as_ptr()
    }
}

impl From<git::ChangeKind> for AnyoneGitChangeKind {
    fn from(value: git::ChangeKind) -> Self {
        use git::ChangeKind::*;
        match value {
            Added => Self::AnyoneGitAdded,
            Copied => Self::AnyoneGitCopied,
            Deleted => Self::AnyoneGitDeleted,
            Modified => Self::AnyoneGitModified,
            Renamed => Self::AnyoneGitRenamed,
            Conflicted => Self::AnyoneGitConflicted,
            Untracked => Self::AnyoneGitUntracked,
        }
    }
}

fn with_changes(summary: &git::GitSummary, revision: u64, emit: impl FnOnce(&AnyoneGitChangeList)) {
    let files: Vec<_> = summary
        .files
        .iter()
        .map(|file| {
            let path = file.path.as_os_str().as_bytes();
            let (lines_added, lines_removed) = file.lines.unwrap_or_default();
            AnyoneGitChange {
                path: path.as_ptr(),
                path_len: path.len(),
                kind: file.kind.into(),
                lines_added,
                lines_removed,
                binary: file.lines.is_none(),
                available: file.available,
            }
        })
        .collect();
    emit(&AnyoneGitChangeList {
        files: array(&files),
        file_count: files.len(),
        total_count: summary.changed_files,
        revision,
        cwd: optional(summary.cwd().to_str()),
        worktree: optional(summary.worktree().to_str()),
        branch: AnyoneText::borrowed(&summary.branch),
        has_head: summary.has_head(),
    });
}

fn with_file_preview(
    result: Result<&git::preview::Document, git::preview::Problem>,
    emit: impl FnOnce(&AnyoneFilePreview),
) {
    use git::preview::{LineKind, Mode, Problem};
    let mut value = AnyoneFilePreview {
        issue: AnyonePreviewIssue::AnyonePreviewOK,
        mode: AnyonePreviewMode::AnyonePreviewSource,
        head: optional(None),
        previous_path: ptr::null(),
        previous_len: 0,
        allows_diff: false,
        truncated: false,
        lines: ptr::null(),
        line_count: 0,
    };
    let document = match result {
        Ok(document) => document,
        Err(reason) => {
            use AnyonePreviewIssue::*;
            value.issue = match reason {
                Problem::Changed => AnyonePreviewChanged,
                Problem::Missing => AnyonePreviewMissing,
                Problem::Unsafe => AnyonePreviewUnsafe,
                Problem::Denied => AnyonePreviewDenied,
                Problem::Conflict => AnyonePreviewConflict,
                Problem::Binary => AnyonePreviewBinary,
                Problem::Encoding => AnyonePreviewEncoding,
                Problem::Unavailable => AnyonePreviewUnavailable,
            };
            return emit(&value);
        }
    };
    let lines: Vec<_> = document
        .lines
        .iter()
        .map(|line| {
            use AnyonePreviewLineKind::*;
            AnyonePreviewLine {
                kind: match line.kind {
                    LineKind::Text => AnyoneLineText,
                    LineKind::Context => AnyoneLineContext,
                    LineKind::Added => AnyoneLineAdded,
                    LineKind::Removed => AnyoneLineRemoved,
                    LineKind::Hunk => AnyoneLineHunk,
                    LineKind::Note => AnyoneLineNote,
                },
                old_line: line.old,
                new_line: line.new,
                text: AnyoneText::borrowed(&line.text),
            }
        })
        .collect();
    value.mode = match document.mode {
        Mode::Diff => AnyonePreviewMode::AnyonePreviewDiff,
        Mode::Source => AnyonePreviewMode::AnyonePreviewSource,
        Mode::Base => AnyonePreviewMode::AnyonePreviewBase,
    };
    if let Some(previous) = &document.previous_path {
        let bytes = previous.as_os_str().as_bytes();
        value.previous_path = bytes.as_ptr();
        value.previous_len = bytes.len();
    }
    value.head = optional(document.head.as_deref());
    value.allows_diff = document.allows_diff;
    value.truncated = document.truncated;
    value.lines = array(&lines);
    value.line_count = lines.len();
    emit(&value);
}

fn subcall_snapshot(call: &state::SubcallSnapshot) -> AnyoneSubcallSnapshot {
    use state::{StdinKind, SubcallWarning};
    let warning = match call.warning {
        SubcallWarning::None => AnyoneSubcallWarning::AnyoneSubcallNoWarning,
        SubcallWarning::Log => AnyoneSubcallWarning::AnyoneSubcallWarningLog,
        SubcallWarning::WaitingStdin => AnyoneSubcallWarning::AnyoneSubcallWarningWaitingStdin,
        SubcallWarning::NoFinalOutput => AnyoneSubcallWarning::AnyoneSubcallWarningNoFinalOutput,
    };
    let stdin = match call.stdin {
        StdinKind::Other => AnyoneSubcallStdin::AnyoneSubcallStdinOther,
        StdinKind::Terminal => AnyoneSubcallStdin::AnyoneSubcallStdinTerminal,
        StdinKind::PipeOpen => AnyoneSubcallStdin::AnyoneSubcallStdinPipeOpen,
        StdinKind::PipeClosed => AnyoneSubcallStdin::AnyoneSubcallStdinPipeClosed,
        StdinKind::File => AnyoneSubcallStdin::AnyoneSubcallStdinFile,
        StdinKind::DevNull => AnyoneSubcallStdin::AnyoneSubcallStdinDevNull,
    };
    AnyoneSubcallSnapshot {
        id: call.id,
        parent_id: call.parent_id.unwrap_or_default(),
        event_log: call.event_log,
        session: call.session.into(),
        pid: call.pid,
        agent_kind: AnyoneText::borrowed(call.agent_kind.as_str()),
        model: optional(call.model.as_deref()),
        effort: optional(call.effort.as_deref()),
        cwd: optional(call.cwd.as_deref()),
        started_at_ms: call.started_at_ms,
        ended_at_ms: call.ended_at_ms,
        cpu_ns: call.cpu_ns,
        stdin_kind: stdin,
        stdout_path: optional(call.stdout_path.as_deref()),
        stderr_path: optional(call.stderr_path.as_deref()),
        result_path: optional(call.result_path.as_deref()),
        warning,
        warning_line: optional(call.log_warning.as_ref().map(|(_, text)| text.as_str())),
        warning_keyword: optional(call.log_warning.as_ref().map(|(keyword, _)| *keyword)),
        pending_warning: call.pending_warning,
        timeline_candidate: call.timeline_candidate,
        automatic_log: call
            .automatic_log
            .map_or(AnyoneSubcallStream::AnyoneSubcallNoStream, Into::into),
    }
}

impl From<state::SubcallStream> for AnyoneSubcallStream {
    fn from(stream: state::SubcallStream) -> Self {
        match stream {
            state::SubcallStream::Stdout => Self::AnyoneSubcallStdout,
            state::SubcallStream::Stderr => Self::AnyoneSubcallStderr,
            state::SubcallStream::Result => Self::AnyoneSubcallResult,
        }
    }
}

pub(super) fn subcall_stream(raw: u32) -> Result<state::SubcallStream, state::Error> {
    match raw {
        n if n == AnyoneSubcallStream::AnyoneSubcallStdout as u32 => {
            Ok(state::SubcallStream::Stdout)
        }
        n if n == AnyoneSubcallStream::AnyoneSubcallStderr as u32 => {
            Ok(state::SubcallStream::Stderr)
        }
        n if n == AnyoneSubcallStream::AnyoneSubcallResult as u32 => {
            Ok(state::SubcallStream::Result)
        }
        _ => Err(state::Error::Invalid),
    }
}

impl From<state::CompanionSnapshot> for AnyoneCompanionSnapshot {
    fn from(value: state::CompanionSnapshot) -> Self {
        use AnyoneCompanionKind::*;
        use state::CompanionEvent::*;
        let mut hint = Self {
            today: value.today,
            yesterday: value.yesterday,
            ..Self::default()
        };
        hint.kind = match value.event {
            Some(Waiting(id)) => {
                hint.session = id.into();
                AnyoneCompanionWaiting
            }
            Some(Finished(id, seconds)) => {
                hint.session = id.into();
                hint.elapsed_seconds = seconds;
                AnyoneCompanionFinished
            }
            Some(Stalled(id, call)) => {
                hint.session = id.into();
                hint.subcall_id = call;
                AnyoneCompanionStalled
            }
            Some(LowQuota(index)) => {
                hint.quota_index = index;
                AnyoneCompanionLowQuota
            }
            Some(Break) => AnyoneCompanionBreak,
            Some(Recap(day)) => {
                hint.recap_day = day;
                AnyoneCompanionRecap
            }
            None => AnyoneCompanionNone,
        };
        hint
    }
}

fn with_snapshot(snapshot: &state::WorkspaceSnapshot, emit: impl FnOnce(&AnyoneWorkspaceSnapshot)) {
    let projects = snapshot
        .projects
        .iter()
        .map(|p| {
            use state::ProjectGitSnapshot::*;
            let (git_state, branch, worktree, changed_files, lines_added, lines_removed) =
                match &p.git {
                    Unknown => (AnyoneGitState::AnyoneGitUnknown, None, None, 0, 0, 0),
                    Failed => (AnyoneGitState::AnyoneGitFailed, None, None, 0, 0, 0),
                    NotRepository => (AnyoneGitState::AnyoneGitNotRepository, None, None, 0, 0, 0),
                    Ready {
                        worktree,
                        branch,
                        changed_files,
                        lines_added,
                        lines_removed,
                    } => (
                        AnyoneGitState::AnyoneGitReady,
                        Some(branch.as_str()),
                        Some(worktree.as_str()),
                        *changed_files,
                        *lines_added,
                        *lines_removed,
                    ),
                };
            AnyoneProjectSnapshot {
                id: p.id,
                name: AnyoneText::borrowed(&p.fields.name),
                root: AnyoneText::borrowed(&p.fields.root_path),
                branch: optional(branch),
                git_state,
                git_cwd: optional(p.git_cwd.as_deref()),
                git_refreshing: p.git_refreshing,
                git_revision: p.git_revision,
                worktree: optional(worktree),
                changed_files,
                lines_added,
                lines_removed,
            }
        })
        .collect::<Vec<_>>();
    let profiles = snapshot
        .profiles
        .iter()
        .map(|p| AnyoneProfileSnapshot {
            id: p.id,
            revision: p.revision,
            agent_kind: AnyoneText::borrowed(&p.agent_kind),
            name: AnyoneText::borrowed(&p.name),
            model: optional(p.model.as_deref()),
            effort: optional(p.effort.as_deref()),
            extra_args: AnyoneText::borrowed(&p.extra_args),
            extra_env: AnyoneText::borrowed(&p.extra_env),
            option_as_alt: p.option_as_alt.as_str().into(),
            is_default: p.is_default,
            launch_risks: p.launch_risks,
            sort_order: p.sort_order,
        })
        .collect::<Vec<_>>();
    let sessions = snapshot
        .sessions
        .iter()
        .map(|s| {
            let (exit_kind, exit_value) = match (s.last_exit_code, s.last_exit_signal) {
                (Some(code), _) => (AnyoneExitKind::AnyoneExitCode, code),
                (_, Some(signal)) => (AnyoneExitKind::AnyoneExitSignal, signal),
                _ => (AnyoneExitKind::AnyoneNoExit, 0),
            };
            AnyoneWorkspaceSession {
                uuid: s.uuid.into(),
                project_id: s.project_id,
                cwd: AnyoneText::borrowed(&s.cwd),
                agent_kind: AnyoneText::borrowed(&s.agent_kind),
                profile_id: s.profile_id.unwrap_or(0),
                model: optional(s.model.as_deref()),
                effort: optional(s.effort.as_deref()),
                option_as_alt: s.option_as_alt.as_str().into(),
                title: optional(s.title.as_deref()),
                lifecycle: s.lifecycle.into(),
                unread: s.unread,
                run_us: s.run_us,
                read_version: s.read_version,
                core_id: s.core_id.unwrap_or(0),
                replay: match s.replay_truncated {
                    None => AnyoneReplay::AnyoneNoReplay,
                    Some(false) => AnyoneReplay::AnyoneReplayComplete,
                    Some(true) => AnyoneReplay::AnyoneReplayTruncated,
                },
                exit_kind,
                exit_value,
                last_error: optional(s.last_error.as_deref()),
                recovery_confirmation: s.recovery_confirmation,
                adopted: s.adopted,
                can_excerpt: s.can_excerpt,
                visible: s.visible,
                displaced: s.displaced,
                created_at: s.created_at,
                last_active_at: s.last_active_at,
                finished_run_us: s.finished_run.unwrap_or(0),
                exit_screen_empty: s.exit_screen_empty,
                remaining_processes: s.remaining_processes,
                verifying_exit: s.verifying_exit,
                extra_running_subcalls: s.extra_running_subcalls,
                observed_model: optional(s.observed_model.as_deref()),
                tokens_input: s.tokens_input,
                tokens_cache_read: s.tokens_cache_read,
                tokens_cache_write: s.tokens_cache_write,
                tokens_output: s.tokens_output,
                tokens_reasoning: s.tokens_reasoning,
                context_tokens: s.context_tokens,
                output_tokens_per_second: s.output_tokens_per_second,
                quota_account_id: s.quota_account_id,
                quota_pool: match s.quota_partner() {
                    Some(false) => AnyoneQuotaPool::AnyoneQuotaPrimary,
                    Some(true) => AnyoneQuotaPool::AnyoneQuotaPartner,
                    None => AnyoneQuotaPool::AnyoneQuotaUnknown,
                },
                cost_usd: s.cost_usd.unwrap_or(-1.0),
                observed_effort: optional(s.observed_effort.as_deref()),
                shell_agent: optional(s.shell_agent),
                shell_status: s.shell_status.unwrap_or(s.lifecycle).into(),
            }
        })
        .collect::<Vec<_>>();
    let subcalls = snapshot
        .subcalls
        .iter()
        .map(subcall_snapshot)
        .collect::<Vec<_>>();
    let quotas = snapshot
        .quotas
        .iter()
        .map(|quota| AnyoneQuotaSnapshot {
            agent_kind: AnyoneText::borrowed(&quota.agent_kind),
            account_id: quota.account_id,
            window: AnyoneText::borrowed(quota.window),
            used_percent: quota.used_percent,
            resets_at_ms: quota.resets_at_ms.unwrap_or(0),
            observed_at_ms: quota.observed_at_ms,
            expires_at_ms: quota.expires_at_ms().unwrap_or(0),
        })
        .collect::<Vec<_>>();
    emit(&AnyoneWorkspaceSnapshot {
        projects: array(&projects),
        project_count: projects.len(),
        profiles: array(&profiles),
        profile_count: profiles.len(),
        fallback_profile_id: snapshot.fallback_profile.unwrap_or_default(),
        sessions: array(&sessions),
        session_count: sessions.len(),
        running_count: snapshot.running_count,
        prevent_sleep: snapshot.prevent_sleep,
        has_focused: snapshot.focused.is_some(),
        focused: snapshot.focused.map(Into::into).unwrap_or_default(),
        app_active: snapshot.app_active,
        environment_refresh_finished: snapshot.environment_refresh.is_some(),
        environment_refresh_ok: snapshot.environment_refresh.is_some_and(|(ok, _)| ok),
        environment_refresh_ms: snapshot.environment_refresh.map_or(0, |(_, ms)| ms),
        subcalls: array(&subcalls),
        subcall_count: subcalls.len(),
        daemon_outdated: snapshot.daemon_outdated,
        daemon_updating: snapshot.daemon_updating,
        daemon_alive_sessions: snapshot.daemon_alive_sessions,
        daemon_generation: snapshot.daemon_generation,
        daemon_alive_sessions_valid: snapshot.daemon_alive_sessions_valid,
        quotas: array(&quotas),
        quota_count: quotas.len(),
        system_cpu_percent: snapshot.system_cpu_percent,
        system_cpu_history: array(&snapshot.system_cpu_history),
        system_cpu_history_count: snapshot.system_cpu_history.len(),
        system_mem_used_bytes: snapshot.system_mem_used_bytes,
        system_mem_total_bytes: snapshot.system_mem_total_bytes,
        has_archived_sessions: snapshot.has_archived_sessions,
        history_revision: snapshot.history_revision,
        companion: snapshot.companion.into(),
        system_network: snapshot.system_network.unwrap_or_default(),
        system_network_valid: snapshot.system_network.is_some(),
    });
}

type Callback = unsafe extern "C" fn(*mut c_void, *const AnyoneWorkspaceEvent);
struct ForeignCallback {
    function: Callback,
    ctx: *mut c_void,
}
// SAFETY: open requires the context to support both callback threads until joined.
unsafe impl Send for ForeignCallback {}
// SAFETY: Rust never dereferences the context, and the caller synchronizes its uses.
unsafe impl Sync for ForeignCallback {}

thread_local! {
    static IN_CALLBACK: Cell<bool> = const { Cell::new(false) };
}

impl ForeignCallback {
    fn emit(&self, incoming: state::Event<'_>) {
        use AnyoneWorkspaceEventKind::*;
        use AnyoneWorkspaceOutcome::*;
        let mut event = AnyoneWorkspaceEvent {
            kind: AnyoneWorkspaceIo,
            io: ptr::null(),
            snapshot: ptr::null(),
            status: AnyoneStatus::AnyoneOk,
            request: 0,
            outcome: AnyoneWorkspaceDone,
            launch_risks: 0,
            launch_agent: optional(None),
            recovery: AnyoneRecoveryPlan::AnyoneRecoveryUnverified,
            row_id: 0,
            worktree: optional(None),
            branch: optional(None),
            has_uuid: false,
            uuid: AnyoneUuid::default(),
            notification_title: optional(None),
            notification_body: optional(None),
            subcall_log: ptr::null(),
            error_detail: optional(None),
            changes: ptr::null(),
            history: ptr::null(),
            subcall_timeline: ptr::null(),
            notification_subcall_id: 0,
            notification_run_us: 0,
            preview: ptr::null(),
            excerpt: ptr::null(),
        };
        let send = |event: &_| {
            IN_CALLBACK.with(|flag| {
                let previous = flag.replace(true);
                // SAFETY: the caller keeps ctx live and the event borrows only for this call.
                unsafe { (self.function)(self.ctx, event) };
                flag.set(previous);
            })
        };
        match incoming {
            #[cfg(test)]
            state::Event::VendorRoundDrained(_) => return,
            state::Event::Io { id, event: io } => {
                return runtime::with_io_event(id, io, |io| {
                    event.io = io;
                    send(&event);
                });
            }
            state::Event::Snapshot(snapshot) => {
                return with_snapshot(snapshot, |snapshot| {
                    event.kind = AnyoneWorkspaceUpdated;
                    event.snapshot = snapshot;
                    send(&event);
                });
            }
            state::Event::Command { request, result } => {
                event.kind = AnyoneWorkspaceCommand;
                event.request = request;
                if let Err(error) = &result {
                    crate::diag::report(crate::diag::Stage::Command, error, None);
                }
                match result {
                    Ok(state::Outcome::Done) => (),
                    Ok(state::Outcome::Project(id)) => {
                        event.outcome = AnyoneWorkspaceProject;
                        event.row_id = id;
                    }
                    Ok(state::Outcome::Directory { worktree, branch }) => {
                        event.outcome = AnyoneWorkspaceDirectory;
                        event.worktree = optional(worktree.as_deref());
                        event.branch = optional(branch.as_deref());
                        send(&event);
                        return;
                    }
                    Ok(state::Outcome::Profile(id)) => {
                        event.outcome = AnyoneWorkspaceProfile;
                        event.row_id = id;
                    }
                    Ok(state::Outcome::Session(uuid)) => {
                        event.outcome = AnyoneWorkspaceSessionId;
                        event.has_uuid = true;
                        event.uuid = uuid.into();
                    }
                    Ok(state::Outcome::Recovery(plan)) => {
                        event.outcome = AnyoneWorkspaceRecoveryPlan;
                        event.recovery = plan.into();
                    }
                    Ok(state::Outcome::LaunchReview {
                        agent,
                        risks,
                        recovery,
                    }) => {
                        event.outcome = AnyoneWorkspaceLaunchReview;
                        event.launch_agent = AnyoneText::borrowed(agent.as_str());
                        event.launch_risks = risks;
                        if let Some(uuid) = recovery {
                            event.has_uuid = true;
                            event.uuid = uuid.into();
                        }
                    }
                    Err(state::Error::Launch(error)) => {
                        let detail = error.to_string();
                        event.status = state::Error::Launch(error).into();
                        event.error_detail = AnyoneText::borrowed(&detail);
                        send(&event);
                        return;
                    }
                    Err(state::Error::InvalidProfile(error)) => {
                        event.status = AnyoneStatus::AnyoneInvalidArgument;
                        event.error_detail = AnyoneText::borrowed(&error.reason);
                        send(&event);
                        return;
                    }
                    Err(state::Error::DaemonReconcile(detail)) => {
                        event.status = AnyoneStatus::AnyoneStoreError;
                        event.error_detail = AnyoneText::borrowed(&detail);
                        send(&event);
                        return;
                    }
                    Err(state::Error::Runtime(io::Error::DaemonStartup(detail))) => {
                        event.status = AnyoneStatus::AnyoneLaunchError;
                        event.error_detail = AnyoneText::borrowed(&detail);
                        send(&event);
                        return;
                    }
                    Err(error) => event.status = error.into(),
                }
            }
            state::Event::History { request, sessions } => {
                let rows: Vec<_> = sessions
                    .iter()
                    .map(|session| AnyoneArchivedSession {
                        uuid: session.uuid.into(),
                        project_id: session.project_id,
                        project_name: AnyoneText::borrowed(&session.project_name),
                        agent_kind: AnyoneText::borrowed(&session.agent_kind),
                        title: optional(session.title.as_deref()),
                        model: optional(session.model.as_deref()),
                        effort: optional(session.effort.as_deref()),
                        created_at: session.created_at,
                        archived_at: session.archived_at,
                        cwd: AnyoneText::borrowed(&session.cwd),
                        recovery: session.recovery.into(),
                    })
                    .collect();
                let list = AnyoneHistoryList {
                    sessions: array(&rows),
                    session_count: rows.len(),
                };
                event.kind = AnyoneWorkspaceCommand;
                event.outcome = AnyoneWorkspaceHistory;
                event.request = request;
                event.history = &list;
                send(&event);
                return;
            }
            state::Event::Changes {
                request,
                project,
                revision,
                summary,
            } => {
                event.kind = AnyoneWorkspaceCommand;
                event.request = request;
                event.outcome = AnyoneWorkspaceChanges;
                event.row_id = project;
                if let Some(summary) = summary {
                    return with_changes(summary, revision, |changes| {
                        event.changes = changes;
                        send(&event);
                    });
                }
            }
            state::Event::Excerpt { request, result } => {
                use AnyoneExcerptStatus::*;
                use state::ExcerptProblem::*;
                let mut rows = Vec::new();
                let status = match result {
                    Ok(turns) => {
                        rows.extend(turns.iter().map(|turn| AnyoneExcerptTurn {
                            time_ms: turn.time_ms.unwrap_or_default(),
                            prompt: AnyoneText::borrowed(&turn.prompt),
                            reply: optional(turn.reply.as_deref()),
                        }));
                        AnyoneExcerptReady
                    }
                    Err(Missing) => AnyoneExcerptMissing,
                    Err(Denied) => AnyoneExcerptDenied,
                    Err(Changed | Cancelled) => AnyoneExcerptChanged,
                    Err(Invalid) => AnyoneExcerptInvalid,
                    Err(TooLong) => AnyoneExcerptTooLong,
                    Err(Unavailable) => AnyoneExcerptUnavailable,
                };
                let borrowed = AnyoneExcerpt {
                    status,
                    turns: if rows.is_empty() {
                        ptr::null()
                    } else {
                        rows.as_ptr()
                    },
                    count: rows.len(),
                };
                event.kind = AnyoneWorkspaceExcerpt;
                event.request = request;
                event.excerpt = &borrowed;
                return send(&event);
            }
            state::Event::FilePreview { request, result } => {
                event.kind = AnyoneWorkspaceCommand;
                event.request = request;
                event.outcome = AnyoneWorkspaceFilePreview;
                return with_file_preview(result, |value| {
                    event.preview = value;
                    send(&event);
                });
            }
            state::Event::Warning(error) => {
                crate::diag::report(crate::diag::Stage::Workspace, &error, None);
                event.kind = AnyoneWorkspaceWarning;
                if let state::Error::AdoptionUnavailable(uuid)
                | state::Error::ProcessWatchUnavailable(uuid)
                | state::Error::SessionDisplaced(uuid) = error
                {
                    event.has_uuid = true;
                    event.uuid = uuid.into();
                }
                event.status = error.into();
            }
            state::Event::StoreRebuilt => event.kind = AnyoneWorkspaceStoreRebuilt,
            state::Event::DaemonDisconnected => event.kind = AnyoneWorkspaceDaemonDisconnected,
            state::Event::Notification {
                uuid,
                run_us,
                note,
                subcall,
            } => {
                event.notification_run_us = run_us;
                event.notification_subcall_id = subcall.unwrap_or_default();
                event.kind = AnyoneWorkspaceNotification;
                event.has_uuid = true;
                event.uuid = uuid.into();
                event.notification_title = AnyoneText::borrowed(&note.title);
                event.notification_body = AnyoneText::borrowed(&note.body);
                send(&event);
                return;
            }
            state::Event::SubcallTimeline(snapshot) => {
                let items: Vec<_> = snapshot
                    .items
                    .iter()
                    .map(|item| AnyoneTimelineItem {
                        sequence: item.sequence,
                        kind: match item.kind {
                            state::TimelineKind::Task => AnyoneTimelineKind::AnyoneTimelineTask,
                            state::TimelineKind::Message => {
                                AnyoneTimelineKind::AnyoneTimelineMessage
                            }
                            state::TimelineKind::Command => {
                                AnyoneTimelineKind::AnyoneTimelineCommand
                            }
                            state::TimelineKind::Reply => AnyoneTimelineKind::AnyoneTimelineReply,
                            state::TimelineKind::Files => AnyoneTimelineKind::AnyoneTimelineFiles,
                            state::TimelineKind::Tool => AnyoneTimelineKind::AnyoneTimelineTool,
                        },
                        text: AnyoneText::borrowed(&item.text),
                        has_exit_code: item.exit_code.is_some(),
                        exit_code: item.exit_code.unwrap_or_default(),
                        has_result: item.succeeded.is_some(),
                        succeeded: item.succeeded.unwrap_or_default(),
                    })
                    .collect();
                let timeline = AnyoneSubcallTimeline {
                    id: snapshot.id,
                    subscription: snapshot.subscription,
                    status: match snapshot.status {
                        state::TimelineStatus::Waiting => {
                            AnyoneTimelineStatus::AnyoneTimelineWaiting
                        }
                        state::TimelineStatus::Reading => {
                            AnyoneTimelineStatus::AnyoneTimelineReading
                        }
                        state::TimelineStatus::Complete => {
                            AnyoneTimelineStatus::AnyoneTimelineComplete
                        }
                        state::TimelineStatus::Incomplete => {
                            AnyoneTimelineStatus::AnyoneTimelineIncomplete
                        }
                        state::TimelineStatus::Unavailable => {
                            AnyoneTimelineStatus::AnyoneTimelineUnavailable
                        }
                        state::TimelineStatus::Conflict => {
                            AnyoneTimelineStatus::AnyoneTimelineConflict
                        }
                        state::TimelineStatus::Replaced => {
                            AnyoneTimelineStatus::AnyoneTimelineReplaced
                        }
                    },
                    model: optional(snapshot.model),
                    effort: optional(snapshot.effort),
                    has_tokens: snapshot.tokens.is_some(),
                    tokens: snapshot.tokens.unwrap_or_default(),
                    omitted: snapshot.omitted,
                    items: array(&items),
                    item_count: items.len(),
                };
                event.kind = AnyoneWorkspaceSubcallTimeline;
                event.subcall_timeline = &timeline;
                send(&event);
                return;
            }
            state::Event::SubcallLog(log) => {
                let log = AnyoneSubcallLog {
                    id: log.id,
                    stream: log.stream.into(),
                    reset: log.reset,
                    text: AnyoneText::borrowed(log.text),
                    stop_reason: match log.stop_reason {
                        state::SubcallLogStopReason::Following => {
                            AnyoneSubcallLogStopReason::AnyoneSubcallLogFollowing
                        }
                        state::SubcallLogStopReason::FileReplaced => {
                            AnyoneSubcallLogStopReason::AnyoneSubcallLogFileReplaced
                        }
                    },
                };
                event.kind = AnyoneWorkspaceSubcallLog;
                event.subcall_log = &log;
                send(&event);
                return;
            }
        }
        send(&event);
    }
}

/// Sends a fixed bridge sample through the same conversion and callback path
/// as a live workspace, on the calling thread. False for an unknown variant.
pub(super) fn emit_sample(variant: usize, function: Callback, ctx: *mut c_void) -> bool {
    sample::emit(variant, ForeignCallback { function, ctx })
}

mod sample;
#[cfg(test)]
mod tests;

pub(super) unsafe fn open(
    home: AnyoneText,
    daemon_path: AnyoneText,
    callback: Option<Callback>,
    ctx: *mut c_void,
    out: *mut *mut AnyoneWorkspace,
    refresh_environment: bool,
    auto_archive: bool,
) -> AnyoneStatus {
    use AnyoneStatus::*;
    // No workspace escapes until it has opened successfully.
    boundary(
        AnyoneSystemError,
        AssertUnwindSafe(|| {
            if out.is_null() || !out.is_aligned() {
                return AnyoneInvalidArgument;
            }
            // SAFETY: caller supplies exclusive, writable storage.
            unsafe { out.write(ptr::null_mut()) };
            if IN_CALLBACK.get() {
                return AnyoneWouldBlock;
            }
            let result = (|| {
                // SAFETY: caller lends both text ranges for this call.
                let (home, daemon) = unsafe { paths(home, daemon_path)? };
                let home = match home {
                    Some(home) => home,
                    None if refresh_environment => env::home().map_err(|error| {
                        crate::diag::report(
                            crate::diag::Stage::Home,
                            &format_args!("{error:?}"),
                            None,
                        );
                        match error {
                            env::Error::HomeConflict => state::Error::HomeConflict,
                            _ => state::Error::Invalid,
                        }
                    })?,
                    None => return Err(state::Error::Invalid),
                };
                let callback = callback.map(|function| ForeignCallback { function, ctx });
                let forward = move |event: state::Event<'_>| {
                    if let Some(callback) = &callback {
                        callback.emit(event);
                    }
                };
                state::Workspace::open_configured(
                    home,
                    daemon,
                    forward,
                    refresh_environment,
                    auto_archive,
                )
            })();
            match result {
                Ok(workspace) => {
                    let runtime = AnyoneRuntime::borrowed(workspace.runtime());
                    // SAFETY: caller supplies exclusive, writable storage.
                    unsafe {
                        out.write(Box::into_raw(Box::new(AnyoneWorkspace {
                            workspace,
                            runtime,
                        })))
                    };
                    AnyoneOk
                }
                Err(error) => {
                    // Another instance holding the lock is the normal hand-off path.
                    if matches!(error, state::Error::AlreadyRunning) {
                        crate::diag::note(crate::diag::Stage::WorkspaceOpen, &error);
                    } else {
                        crate::diag::report(crate::diag::Stage::WorkspaceOpen, &error, None);
                    }
                    error.into()
                }
            }
        }),
    )
}

pub(super) unsafe fn shutdown(ws: *mut AnyoneWorkspace, free: bool) -> AnyoneStatus {
    use AnyoneStatus::*;
    boundary(
        AnyoneSystemError,
        AssertUnwindSafe(|| {
            if ws.is_null() {
                return AnyoneOk;
            }
            if IN_CALLBACK.get() {
                return AnyoneWouldBlock;
            }
            if !ws.is_aligned() {
                return AnyoneInvalidArgument;
            }
            // SAFETY: caller owns the live allocation and excludes concurrent uses;
            // the worker callbacks don't borrow it and cannot recursively close/free.
            unsafe {
                if free {
                    drop(Box::from_raw(ws));
                } else {
                    (*ws).workspace.close();
                }
            }
            AnyoneOk
        }),
    )
}

pub(super) unsafe fn text<'a>(value: AnyoneText) -> Result<&'a str, state::Error> {
    // SAFETY: caller keeps the bytes readable for the requested lifetime.
    let bytes = unsafe { input(value.ptr, value.len) }.map_err(state::Error::Runtime)?;
    std::str::from_utf8(bytes).map_err(|_| state::Error::Invalid)
}

pub(super) unsafe fn path(value: AnyoneText) -> Result<PathBuf, state::Error> {
    // SAFETY: the caller loans the range until it is validated and copied here.
    let text = unsafe { text(value)? };
    if !text.is_empty() && (!text.starts_with('/') || text.contains('\0')) {
        return Err(state::Error::Invalid);
    }
    Ok(text.into())
}

pub(super) unsafe fn paths(
    home: AnyoneText,
    daemon_path: AnyoneText,
) -> Result<(Option<PathBuf>, Option<PathBuf>), state::Error> {
    // SAFETY: caller loans both text ranges for this call.
    let (home, daemon) = unsafe { (path(home)?, path(daemon_path)?) };
    let nonempty = |p: PathBuf| (!p.as_os_str().is_empty()).then_some(p);
    Ok((nonempty(home), nonempty(daemon)))
}

pub(super) unsafe fn submit(
    ws: *const AnyoneWorkspace,
    request: *mut u64,
    queue: impl FnOnce(&state::Workspace) -> Result<u64, state::Error> + UnwindSafe,
) -> AnyoneStatus {
    use AnyoneStatus::*;
    boundary(
        AnyoneSystemError,
        AssertUnwindSafe(|| {
            if ws.is_null() || !ws.is_aligned() || request.is_null() || !request.is_aligned() {
                return AnyoneInvalidArgument;
            }
            // SAFETY: the caller keeps the workspace live and the output exclusive.
            unsafe {
                match queue(&(*ws).workspace) {
                    Ok(id) => {
                        request.write(id);
                        AnyoneOk
                    }
                    Err(error) => {
                        request.write(0);
                        error.into()
                    }
                }
            }
        }),
    )
}

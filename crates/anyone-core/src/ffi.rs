//! C entry points used by the macOS shell. Preset editing exposes only the
//! environment overrides saved in the preset, never the hydrated environment.

mod detect;
mod input;
mod profile;
mod render;
mod runtime;
mod session;
mod workspace;

use crate::{io, state};
use std::panic::{AssertUnwindSafe, UnwindSafe, catch_unwind};
use std::{mem, slice};

pub use detect::*;
pub use input::*;
pub use profile::*;
pub use render::*;
pub use runtime::*;
pub use session::*;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct AnyoneText {
    pub ptr: *const u8,
    pub len: usize,
}

impl AnyoneText {
    fn borrowed(text: &str) -> Self {
        Self {
            ptr: text.as_ptr(),
            len: text.len(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum AnyoneStatus {
    AnyoneOk = 0,
    AnyoneInvalidArgument = 1,
    AnyoneUnknownSession = 2,
    AnyoneQueueFull = 3,
    AnyoneNotRunning = 4,
    AnyoneStopped = 5,
    AnyoneWouldBlock = 6,
    AnyoneSystemError = 7,
    AnyoneUnsafe = 8,
    AnyoneSelectionTooLarge = 9,
    AnyoneDaemonIncompatible = 10,
    AnyoneAlreadyRunning = 11,
    AnyoneWorkspaceNotFound = 12,
    AnyoneProjectInUse = 13,
    AnyoneNeedsRecovery = 14,
    AnyoneWorkspaceDetached = 15,
    AnyoneStoreError = 16,
    AnyoneLaunchError = 17,
    AnyoneSpawnUncertain = 18,
    AnyoneAdoptionUnavailable = 19,
    AnyoneProcessWatchUnavailable = 20,
    AnyoneOldProcessRunning = 21,
    AnyoneOldProcessUnavailable = 22,
    AnyoneRecoveryCwdUnavailable = 23,
    AnyoneDaemonUpdating = 24,
    AnyoneDaemonProcessUnavailable = 25,
    AnyoneDaemonRestartTimedOut = 26,
    AnyoneDaemonChanged = 27,
    AnyoneDaemonExecutableUnavailable = 28,
    AnyoneDaemonAdoptionPending = 29,
    AnyoneHomeConflict = 30,
    AnyoneMissingTerminalProfile = 31,
    AnyoneDirectoryUnverified = 32,
}

impl From<io::Error> for AnyoneStatus {
    fn from(error: io::Error) -> Self {
        use io::Error::*;
        match error {
            Invalid => Self::AnyoneInvalidArgument,
            Unknown => Self::AnyoneUnknownSession,
            QueueFull => Self::AnyoneQueueFull,
            NotRunning => Self::AnyoneNotRunning,
            Stopped => Self::AnyoneStopped,
            WouldBlock => Self::AnyoneWouldBlock,
            System => Self::AnyoneSystemError,
            Unsafe => Self::AnyoneUnsafe,
            SelectionTooLarge => Self::AnyoneSelectionTooLarge,
            DaemonIncompatible => Self::AnyoneDaemonIncompatible,
            DaemonChanged => Self::AnyoneDaemonChanged,
            DaemonExecutableUnavailable => Self::AnyoneDaemonExecutableUnavailable,
            DaemonProcessUnavailable => Self::AnyoneDaemonProcessUnavailable,
            DaemonStartup(_) => Self::AnyoneLaunchError,
        }
    }
}

fn boundary<T>(fallback: T, f: impl FnOnce() -> T + UnwindSafe) -> T {
    match catch_unwind(f) {
        Ok(result) => result,
        Err(payload) => {
            // A user-supplied panic payload may itself panic on drop.
            std::mem::forget(payload);
            fallback
        }
    }
}

fn result_status(result: Result<(), io::Error>) -> AnyoneStatus {
    result.map_or_else(Into::into, |_| AnyoneStatus::AnyoneOk)
}

/// Receives one diagnostic line: a stage, an error class and an optional
/// errno, without paths, input, session IDs or environment values. `error` is
/// false for an expected skip worth noting. `text` is UTF-8 and borrowed only
/// during the call.
pub type AnyoneDiagnosticCallback = Option<unsafe extern "C" fn(error: bool, text: AnyoneText)>;

/// Installs the process-wide diagnostic receiver, replacing any earlier one.
/// NULL removes it. A call already in progress on another thread may still
/// reach the previous function, so it must stay callable for the life of the
/// process. It may run on any core thread, must return quickly, must not
/// unwind and must not call back into the core.
///
/// # Safety
/// The callback must be safe to call concurrently from any thread with any
/// UTF-8 text borrowed for the call, for the rest of the process.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_set_diagnostic_handler(callback: AnyoneDiagnosticCallback) {
    crate::diag::set_sink(callback.map(|callback| {
        std::sync::Arc::new(move |level, text: &str| {
            let error = level == crate::diag::Level::Error;
            // SAFETY: the function stays valid for the process; text lives for this call.
            unsafe { callback(error, AnyoneText::borrowed(text)) }
        }) as _
    }));
}

unsafe fn runtime<'a>(rt: *const AnyoneRuntime) -> Result<&'a io::Runtime, io::Error> {
    if rt.is_null() || !rt.is_aligned() {
        return Err(io::Error::Invalid);
    }
    // SAFETY: the FFI caller keeps the runtime live for the operation.
    Ok(unsafe { &(*rt).0 })
}

unsafe fn input<'a, T>(ptr: *const T, len: usize) -> Result<&'a [T], io::Error> {
    if len == 0 {
        return Ok(&[]);
    }
    let bytes = len
        .checked_mul(mem::size_of::<T>())
        .filter(|&n| n <= isize::MAX as usize);
    if ptr.is_null() || !ptr.is_aligned() || bytes.and_then(|n| ptr.addr().checked_add(n)).is_none()
    {
        return Err(io::Error::Invalid);
    }
    // SAFETY: caller provides initialized, readable storage for this borrow.
    Ok(unsafe { slice::from_raw_parts(ptr, len) })
}

/// Owned workspace. Use only a handle from anyone_workspace_open.
pub struct AnyoneWorkspace {
    workspace: state::Workspace,
    runtime: AnyoneRuntime,
}

/// Borrows the workspace's runtime until workspace_free. Do not pass it to
/// anyone_runtime_free or anyone_runtime_request_stop. Use workspace commands
/// for lifetime, visibility and other workspace session management.
///
/// # Safety
/// Pass NULL or a live workspace; exclude concurrent close/free.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_workspace_runtime(
    ws: *const AnyoneWorkspace,
) -> *const AnyoneRuntime {
    if ws.is_null() || !ws.is_aligned() {
        return std::ptr::null();
    }
    // SAFETY: the workspace is kept alive by the caller through all borrows.
    unsafe { &raw const (*ws).runtime }
}

/// UUID in standard byte order (e.g. Swift UUID.uuid), not ASCII.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AnyoneUuid {
    pub bytes: [u8; 16],
}

#[repr(u32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AnyoneOptionAsAlt {
    AnyoneAltNone = 0,
    #[default]
    AnyoneAltBoth = 1,
    AnyoneAltLeft = 2,
    AnyoneAltRight = 3,
}

#[repr(u32)]
pub enum AnyoneLifecycle {
    AnyoneStarting = 0,
    AnyoneLive = 1,
    AnyoneExited = 2,
    AnyoneDormant = 3,
    AnyoneClosing = 4,
    AnyoneRunning = 5,
    AnyoneWaitingPermission = 6,
    AnyoneWaitingQuestion = 7,
    AnyoneWaitingAuth = 8,
    AnyoneReady = 9,
    AnyoneError = 10,
}

#[repr(C)]
pub struct AnyoneProjectSnapshot {
    pub id: i64,
    pub name: AnyoneText,
    pub root: AnyoneText,
    pub branch: AnyoneText,
    pub git_state: AnyoneGitState,
    pub changed_files: usize,
    pub lines_added: u64,
    pub lines_removed: u64,
    /// Original launch directory; NULL means the project root is the fallback.
    pub git_cwd: AnyoneText,
    pub worktree: AnyoneText,
    pub git_revision: u64,
    pub git_refreshing: bool,
}

#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnyoneGitState {
    AnyoneGitUnknown = 0,
    AnyoneGitNotRepository = 1,
    AnyoneGitReady = 2,
    AnyoneGitFailed = 3,
}

#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnyoneGitChangeKind {
    AnyoneGitAdded = 0,
    AnyoneGitCopied = 1,
    AnyoneGitDeleted = 2,
    AnyoneGitModified = 3,
    AnyoneGitRenamed = 4,
    AnyoneGitConflicted = 5,
    AnyoneGitUntracked = 6,
}

#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnyonePreviewIssue {
    AnyonePreviewOK = 0,
    AnyonePreviewChanged = 1,
    AnyonePreviewMissing = 2,
    AnyonePreviewUnsafe = 3,
    AnyonePreviewDenied = 4,
    AnyonePreviewConflict = 5,
    AnyonePreviewBinary = 6,
    AnyonePreviewEncoding = 7,
    AnyonePreviewUnavailable = 8,
}

#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnyonePreviewMode {
    AnyonePreviewDiff = 0,
    AnyonePreviewSource = 1,
    AnyonePreviewBase = 2,
}

#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnyonePreviewLineKind {
    AnyoneLineText = 0,
    AnyoneLineContext = 1,
    AnyoneLineAdded = 2,
    AnyoneLineRemoved = 3,
    AnyoneLineHunk = 4,
    AnyoneLineNote = 5,
}

#[repr(C)]
pub struct AnyonePreviewLine {
    pub kind: AnyonePreviewLineKind,
    /// One-based. An absent side has line number zero.
    pub old_line: usize,
    pub new_line: usize,
    pub text: AnyoneText,
}

/// On failure only issue is meaningful. No document data is retained.
#[repr(C)]
pub struct AnyoneFilePreview {
    pub issue: AnyonePreviewIssue,
    pub mode: AnyonePreviewMode,
    pub head: AnyoneText,
    /// Original relative filesystem bytes for a rename or copy.
    pub previous_path: *const u8,
    pub previous_len: usize,
    pub allows_diff: bool,
    pub truncated: bool,
    pub lines: *const AnyonePreviewLine,
    pub line_count: usize,
}

#[repr(C)]
pub struct AnyoneGitChange {
    /// Relative filesystem path bytes, not NUL terminated. May be non-UTF-8.
    pub path: *const u8,
    pub path_len: usize,
    pub kind: AnyoneGitChangeKind,
    pub lines_added: u64,
    pub lines_removed: u64,
    pub binary: bool,
    pub available: bool,
}

/// Files and paths are borrowed only for the duration of the callback.
#[repr(C)]
pub struct AnyoneGitChangeList {
    pub files: *const AnyoneGitChange,
    pub file_count: usize,
    pub total_count: usize,
    pub revision: u64,
    pub cwd: AnyoneText,
    pub worktree: AnyoneText,
    pub branch: AnyoneText,
    pub has_head: bool,
}

/// Effects of explicit CLI options. These flags do not describe the user's
/// global CLI settings or grant permission to launch anything.
pub const ANYONE_LAUNCH_BYPASS: u32 = 1;
pub const ANYONE_LAUNCH_NO_SANDBOX: u32 = 2;
pub const ANYONE_LAUNCH_NO_PROMPT: u32 = 4;
pub const ANYONE_LAUNCH_AUTO_REVIEW: u32 = 8;
pub const ANYONE_LAUNCH_TRUST_HOOKS: u32 = 16;
pub const ANYONE_LAUNCH_TRUST_PROJECT: u32 = 32;
pub const ANYONE_LAUNCH_ACCEPT_EDITS: u32 = 64;
pub const ANYONE_LAUNCH_ALLOW_TOOLS: u32 = 128;

#[repr(C)]
pub struct AnyoneProfileSnapshot {
    pub id: i64,
    /// Workspace-local version of the preset list, for the session picker only.
    pub revision: u64,
    pub agent_kind: AnyoneText,
    pub name: AnyoneText,
    pub model: AnyoneText,
    pub effort: AnyoneText,
    pub extra_args: AnyoneText,
    /// Preset overrides may contain secrets. Do not log.
    pub extra_env: AnyoneText,
    pub option_as_alt: AnyoneOptionAsAlt,
    pub is_default: bool,
    pub launch_risks: u32,
    pub sort_order: i64,
}

#[repr(C)]
pub struct AnyoneFinishedRun {
    pub uuid: AnyoneUuid,
    /// Identity from the last exit snapshot, in Unix microseconds.
    pub started_us: i64,
}

#[repr(C)]
pub struct AnyoneReading {
    pub uuid: AnyoneUuid,
    pub core_id: u64,
    pub run_us: i64,
    pub version: u64,
}

#[repr(u32)]
pub enum AnyoneReplay {
    AnyoneNoReplay = 0,
    AnyoneReplayComplete = 1,
    AnyoneReplayTruncated = 2,
}

#[repr(u32)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AnyoneQuotaPool {
    AnyoneQuotaUnknown = 0,
    AnyoneQuotaPrimary = 1,
    AnyoneQuotaPartner = 2,
}

#[repr(C)]
pub struct AnyoneWorkspaceSession {
    pub uuid: AnyoneUuid,
    pub project_id: i64,
    pub cwd: AnyoneText,
    pub agent_kind: AnyoneText,
    /// Zero when no profile is associated.
    pub profile_id: i64,
    pub model: AnyoneText,
    pub effort: AnyoneText,
    pub option_as_alt: AnyoneOptionAsAlt,
    pub title: AnyoneText,
    pub lifecycle: AnyoneLifecycle,
    pub unread: bool,
    /// Stable identity of the current dispatch, in Unix microseconds.
    pub run_us: i64,
    /// Zero until this attachment or end page can receive a read receipt.
    pub read_version: u64,
    /// Zero when not attached to the core runtime.
    pub core_id: u64,
    /// Result of the completed replay, scoped to core_id. Never persisted.
    pub replay: AnyoneReplay,
    pub exit_kind: AnyoneExitKind,
    pub exit_value: i32,
    pub last_error: AnyoneText,
    pub recovery_confirmation: bool,
    /// The process was attached without a verifiable launch snapshot.
    pub adopted: bool,
    /// Only a capability. No excerpt, vendor path or vendor ID is in the snapshot.
    pub can_excerpt: bool,
    pub visible: bool,
    pub displaced: bool,
    /// Unix epoch milliseconds.
    pub created_at: i64,
    pub last_active_at: i64,
    /// Dispatch time in Unix microseconds. Zero unless the process ended.
    pub finished_run_us: i64,
    /// Presentation only. Never a lifecycle or readiness signal.
    pub exit_screen_empty: bool,
    /// An exited leader still has a live group or a writer on its PTY.
    pub remaining_processes: bool,
    /// A first exit snapshot may precede the drain/ownership check.
    pub verifying_exit: bool,
    /// Running calls beyond the eight retained entries for this session.
    pub extra_running_subcalls: usize,
    /// Model reported by the main transcript. Empty when unknown.
    pub observed_model: AnyoneText,
    /// Uncached input over the session's transcripts.
    pub tokens_input: u64,
    pub tokens_cache_read: u64,
    pub tokens_cache_write: u64,
    /// Includes reasoning tokens.
    pub tokens_output: u64,
    pub tokens_reasoning: u64,
    /// Input including caches for the latest main response. Zero when unknown.
    pub context_tokens: u64,
    /// Recent main-transcript output tokens per second. Zero when unknown.
    pub output_tokens_per_second: f64,
    /// Zero for agents without a quota source. Otherwise stable for this workspace lifetime.
    pub quota_account_id: u32,
    pub quota_pool: AnyoneQuotaPool,
    /// Reported or measured session cost in US dollars. Negative when unknown.
    pub cost_usd: f64,
    /// Effort reported by the agent. NULL when unknown.
    pub observed_effort: AnyoneText,
    /// Verified foreground identity in a shell, or NULL. Display only.
    pub shell_agent: AnyoneText,
    /// Valid only while shell_agent is present. lifecycle remains the shell's.
    pub shell_status: AnyoneLifecycle,
}

#[repr(C)]
pub struct AnyoneQuotaSnapshot {
    pub agent_kind: AnyoneText,
    /// Nonzero, stable for this workspace lifetime.
    pub account_id: u32,
    /// "5h" or "7d" for the default pool. "3p-5h" or "3p-7d" for agy partner models.
    pub window: AnyoneText,
    pub used_percent: f64,
    /// Unix epoch milliseconds. Zero when unknown.
    pub resets_at_ms: i64,
    /// Unix epoch milliseconds.
    pub observed_at_ms: i64,
    /// Observation cutoff in Unix milliseconds. Never infer a reset from this value.
    pub expires_at_ms: i64,
}

#[repr(u32)]
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub enum AnyoneSubcallStdin {
    #[default]
    AnyoneSubcallStdinOther = 0,
    AnyoneSubcallStdinTerminal = 1,
    AnyoneSubcallStdinPipeOpen = 2,
    AnyoneSubcallStdinPipeClosed = 3,
    AnyoneSubcallStdinFile = 4,
    AnyoneSubcallStdinDevNull = 5,
}

#[repr(u32)]
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub enum AnyoneSubcallWarning {
    #[default]
    AnyoneSubcallNoWarning = 0,
    AnyoneSubcallWarningLog = 1,
    AnyoneSubcallWarningWaitingStdin = 2,
    AnyoneSubcallWarningNoFinalOutput = 3,
}

#[repr(C)]
pub struct AnyoneSubcallSnapshot {
    /// Nonzero, stable for this workspace lifetime.
    pub id: u64,
    /// Closest verified parent call in this session. Zero for a top-level row.
    pub parent_id: u64,
    pub session: AnyoneUuid,
    pub pid: i32,
    pub agent_kind: AnyoneText,
    pub model: AnyoneText,
    pub effort: AnyoneText,
    pub cwd: AnyoneText,
    /// Unix epoch milliseconds.
    pub started_at_ms: i64,
    /// Unix epoch milliseconds. Zero while running.
    pub ended_at_ms: i64,
    /// Sampled process user + system CPU time, in nanoseconds.
    pub cpu_ns: u64,
    pub stdin_kind: AnyoneSubcallStdin,
    pub stdout_path: AnyoneText,
    pub stderr_path: AnyoneText,
    pub result_path: AnyoneText,
    pub warning: AnyoneSubcallWarning,
    pub warning_line: AnyoneText,
    /// Literal from the core's fixed keyword list, independent of the log excerpt.
    pub warning_keyword: AnyoneText,
    /// The version awaiting a visible drawer. Zero for no warning or an acknowledged one.
    pub pending_warning: u64,
    /// An independently verified native event log can be opened after exit.
    pub event_log: bool,
    /// A live or still-seeking source exists for automatic presentation.
    pub timeline_candidate: bool,
    /// Preferred sampled file for automatic details. Manual paths stay independent.
    pub automatic_log: AnyoneSubcallStream,
}

#[repr(u32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AnyoneCompanionKind {
    #[default]
    AnyoneCompanionNone = 0,
    AnyoneCompanionWaiting = 1,
    AnyoneCompanionFinished = 2,
    AnyoneCompanionStalled = 3,
    AnyoneCompanionLowQuota = 4,
    AnyoneCompanionBreak = 5,
    AnyoneCompanionRecap = 6,
}

/// Counts are durable. A hint is an edge, consumed with this snapshot only.
/// No terminal text, titles, paths, or account names cross this boundary.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct AnyoneCompanionSnapshot {
    pub today: u32,
    pub yesterday: u32,
    pub kind: AnyoneCompanionKind,
    /// Local calendar day of the recap offer. Echo only after presentation.
    pub recap_day: u32,
    pub session: AnyoneUuid,
    pub elapsed_seconds: u64,
    pub subcall_id: u64,
    /// Valid only for AnyoneCompanionLowQuota, relative to the enclosing snapshot.
    pub quota_index: usize,
}

/// Arrays and UTF-8 slices (NULL = absent; non-NULL with length zero = empty)
/// are owned by the core and only valid until the callback returns.
#[repr(C)]
pub struct AnyoneWorkspaceSnapshot {
    pub projects: *const AnyoneProjectSnapshot,
    pub project_count: usize,
    pub profiles: *const AnyoneProfileSnapshot,
    pub profile_count: usize,
    /// The preset to use when the requested agent kind has no default: the
    /// Claude default, otherwise the first default by sort order. Zero if none.
    pub fallback_profile_id: i64,
    pub sessions: *const AnyoneWorkspaceSession,
    pub session_count: usize,
    pub running_count: usize,
    pub prevent_sleep: bool,
    pub has_focused: bool,
    pub focused: AnyoneUuid,
    pub app_active: bool,
    /// Completion of the initial environment refresh (for startup status only).
    pub environment_refresh_finished: bool,
    pub environment_refresh_ok: bool,
    pub environment_refresh_ms: u64,
    pub subcalls: *const AnyoneSubcallSnapshot,
    pub subcall_count: usize,
    pub daemon_outdated: bool,
    pub daemon_updating: bool,
    pub daemon_alive_sessions: usize,
    /// Zero if there is no daemon awaiting an update.
    pub daemon_generation: u64,
    pub daemon_alive_sessions_valid: bool,
    pub quotas: *const AnyoneQuotaSnapshot,
    pub quota_count: usize,
    /// Percent across all cores, or a negative value if unknown.
    pub system_cpu_percent: f32,
    /// At most 30 valid samples, oldest first.
    pub system_cpu_history: *const f32,
    pub system_cpu_history_count: usize,
    /// Zero if unknown.
    pub system_mem_used_bytes: u64,
    /// Zero if unknown.
    pub system_mem_total_bytes: u64,
    pub has_archived_sessions: bool,
    /// Changes when sessions enter or leave history.
    pub history_revision: u64,
    pub companion: AnyoneCompanionSnapshot,
    /// Receive and transmit bytes per second on this Mac's enN interfaces.
    pub system_network: [u64; 2],
    pub system_network_valid: bool,
}

/// A read-only assessment. Dispatch always rechecks the actual binding.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum AnyoneRecoveryPlan {
    AnyoneRecoveryUnverified = 0,
    AnyoneRecoveryResume = 1,
    AnyoneRecoveryFresh = 2,
    AnyoneRecoveryShell = 3,
    AnyoneRecoveryChoosePreset = 4,
    AnyoneRecoveryMissingDirectory = 5,
    AnyoneRecoveryDataDirectoryChanged = 6,
    AnyoneRecoveryPermissionDenied = 7,
}

#[repr(C)]
pub struct AnyoneArchivedSession {
    pub uuid: AnyoneUuid,
    pub project_id: i64,
    pub project_name: AnyoneText,
    pub agent_kind: AnyoneText,
    pub title: AnyoneText,
    pub model: AnyoneText,
    pub effort: AnyoneText,
    pub created_at: i64,
    pub archived_at: i64,
    pub cwd: AnyoneText,
    pub recovery: AnyoneRecoveryPlan,
}

/// Rows and their UTF-8 slices are borrowed until the callback returns.
#[repr(C)]
pub struct AnyoneHistoryList {
    pub sessions: *const AnyoneArchivedSession,
    pub session_count: usize,
}

#[repr(u32)]
#[derive(Clone, Copy, Default)]
pub enum AnyoneWorkspaceEventKind {
    #[default]
    AnyoneWorkspaceIo = 0,
    AnyoneWorkspaceUpdated = 1,
    AnyoneWorkspaceCommand = 2,
    AnyoneWorkspaceWarning = 3,
    AnyoneWorkspaceStoreRebuilt = 4,
    AnyoneWorkspaceDaemonDisconnected = 5,
    AnyoneWorkspaceNotification = 6,
    AnyoneWorkspaceSubcallLog = 7,
    AnyoneWorkspaceSubcallTimeline = 8,
    AnyoneWorkspaceExcerpt = 9,
}

#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnyoneExcerptStatus {
    AnyoneExcerptReady = 0,
    AnyoneExcerptMissing = 1,
    AnyoneExcerptDenied = 2,
    AnyoneExcerptChanged = 3,
    AnyoneExcerptInvalid = 4,
    AnyoneExcerptTooLong = 5,
    AnyoneExcerptUnavailable = 6,
}

#[repr(C)]
pub struct AnyoneExcerptTurn {
    /// Unix milliseconds, or zero if the transcript supplied no time.
    pub time_ms: i64,
    pub prompt: AnyoneText,
    /// Empty for a question without a verified visible reply.
    pub reply: AnyoneText,
}

#[repr(C)]
pub struct AnyoneExcerpt {
    pub status: AnyoneExcerptStatus,
    /// Newest first. A non-ready status always revokes the displayed body.
    pub turns: *const AnyoneExcerptTurn,
    pub count: usize,
}

#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnyoneSubcallStream {
    AnyoneSubcallStdout = 0,
    AnyoneSubcallStderr = 1,
    AnyoneSubcallResult = 2,
    /// No automatic candidate. Not a valid follow request.
    AnyoneSubcallNoStream = 3,
}

#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnyoneSubcallLogStopReason {
    AnyoneSubcallLogFollowing = 0,
    AnyoneSubcallLogFileReplaced = 1,
}

/// Borrowed until the callback returns. When stop_reason is zero, a reset
/// replaces the previous text (even if empty); otherwise append the text.
/// A nonzero stop_reason marks the last event for this follow: text is empty
/// and reset is false.
#[repr(C)]
pub struct AnyoneSubcallLog {
    pub id: u64,
    pub stream: AnyoneSubcallStream,
    pub reset: bool,
    pub text: AnyoneText,
    pub stop_reason: AnyoneSubcallLogStopReason,
}

#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnyoneTimelineStatus {
    AnyoneTimelineWaiting = 0,
    AnyoneTimelineReading = 1,
    AnyoneTimelineComplete = 2,
    AnyoneTimelineIncomplete = 3,
    AnyoneTimelineUnavailable = 4,
    AnyoneTimelineConflict = 5,
    AnyoneTimelineReplaced = 6,
}

#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnyoneTimelineKind {
    AnyoneTimelineTask = 0,
    AnyoneTimelineMessage = 1,
    AnyoneTimelineCommand = 2,
    AnyoneTimelineReply = 3,
    AnyoneTimelineFiles = 4,
    AnyoneTimelineTool = 5,
}

#[repr(C)]
pub struct AnyoneTimelineItem {
    pub sequence: u64,
    pub kind: AnyoneTimelineKind,
    pub text: AnyoneText,
    pub has_exit_code: bool,
    pub exit_code: i32,
    pub has_result: bool,
    pub succeeded: bool,
}

/// Replaces the previous view for this subscription. All storage is borrowed
/// until callback return. Not part of the workspace snapshot or persistence.
#[repr(C)]
pub struct AnyoneSubcallTimeline {
    pub id: u64,
    pub subscription: u64,
    pub status: AnyoneTimelineStatus,
    pub model: AnyoneText,
    pub effort: AnyoneText,
    pub has_tokens: bool,
    pub tokens: u64,
    pub omitted: u64,
    pub items: *const AnyoneTimelineItem,
    pub item_count: usize,
}

#[repr(u32)]
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub enum AnyoneWorkspaceOutcome {
    #[default]
    AnyoneWorkspaceDone = 0,
    AnyoneWorkspaceProject = 1,
    AnyoneWorkspaceProfile = 2,
    AnyoneWorkspaceSessionId = 3,
    AnyoneWorkspaceChanges = 4,
    AnyoneWorkspaceHistory = 5,
    AnyoneWorkspaceLaunchReview = 6,
    AnyoneWorkspaceRecoveryPlan = 7,
    AnyoneWorkspaceDirectory = 8,
    AnyoneWorkspaceFilePreview = 9,
}

/// All pointers are valid only for the callback. Inactive fields are zero/NULL.
#[repr(C)]
pub struct AnyoneWorkspaceEvent {
    pub kind: AnyoneWorkspaceEventKind,
    pub io: *const AnyoneEvent,
    pub snapshot: *const AnyoneWorkspaceSnapshot,
    /// Command and warning status/category.
    pub status: AnyoneStatus,
    /// Command or excerpt. A result can arrive before the enqueuing call returns.
    pub request: u64,
    pub outcome: AnyoneWorkspaceOutcome,
    /// LaunchReview only. Reply to this request once with resolve_launch.
    pub launch_risks: u32,
    pub launch_agent: AnyoneText,
    /// RecoveryPlan result only.
    pub recovery: AnyoneRecoveryPlan,
    /// Project or profile ID, according to outcome. Changes use the project ID.
    pub row_id: i64,
    /// Directory outcome. Both are absent outside a Git worktree.
    pub worktree: AnyoneText,
    pub branch: AnyoneText,
    /// Session outcome, notification, or session-specific warning.
    pub has_uuid: bool,
    pub uuid: AnyoneUuid,
    pub notification_title: AnyoneText,
    pub notification_body: AnyoneText,
    pub subcall_log: *const AnyoneSubcallLog,
    /// Optional command error detail, borrowed only during this callback.
    pub error_detail: AnyoneText,
    /// Changes outcome only. NULL when there is no summary. A clean repository
    /// has a non-NULL list with zero total_count.
    pub changes: *const AnyoneGitChangeList,
    /// History outcome only. An empty history has a non-NULL list with zero rows.
    pub history: *const AnyoneHistoryList,
    pub subcall_timeline: *const AnyoneSubcallTimeline,
    /// A workspace-local subcall ID for a notification, zero for session-only delivery.
    pub notification_subcall_id: u64,
    /// Notification only. Matches the parent session's run_us at emission.
    pub notification_run_us: i64,
    /// FilePreview command only. All nested data is borrowed for this callback.
    pub preview: *const AnyoneFilePreview,
    /// Only for AnyoneWorkspaceExcerpt. Borrowed by this callback only.
    pub excerpt: *const AnyoneExcerpt,
}

/// True for an explicit, nonempty ANYONE_HOME. No file or process queries.
#[unsafe(no_mangle)]
pub extern "C" fn anyone_uses_custom_home() -> bool {
    boundary(true, || crate::env::custom_home().is_some())
}

/// After AnyoneAlreadyRunning, check a candidate's open files against the
/// instance lock. Blocking; call on a background thread.
#[unsafe(no_mangle)]
pub extern "C" fn anyone_has_open_app_lock(pid: i32) -> bool {
    boundary(false, || {
        crate::env::home().is_ok_and(|home| state::has_open_app_lock(&home, pid))
    })
}

/// Opens a workspace and takes the single-instance lock. Blocking; do not
/// call on main. From a workspace callback returns AnyoneWouldBlock.
/// Empty home follows ANYONE_HOME/~/.anyone.
/// Nonempty paths are absolute. Empty daemon_path disables daemon launching.
/// auto_archive applies before the first inventory, not to earlier recorded exits.
/// A NULL callback is allowed. Callbacks may start before open returns and
/// run concurrently on the IO and state threads. Copy event data and return
/// promptly; do not unwind, wait for a worker, or close/free from a callback.
///
/// # Safety
/// out is exclusive writable storage (set to NULL on failure). Lend readable
/// UTF-8 ranges for the call. Keep callback/context valid on both workers
/// through close/free (or until open returns on failure).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_workspace_open(
    home: AnyoneText,
    daemon_path: AnyoneText,
    auto_archive: bool,
    callback: Option<
        unsafe extern "C" fn(ctx: *mut std::ffi::c_void, event: *const AnyoneWorkspaceEvent),
    >,
    ctx: *mut std::ffi::c_void,
    out: *mut *mut AnyoneWorkspace,
) -> AnyoneStatus {
    // SAFETY: caller lends both paths and writable storage for this call.
    unsafe { workspace::open(home, daemon_path, callback, ctx, out, true, auto_archive) }
}

/// Synchronously calls back once with a fixed snapshot (variants 0 to 3)
/// or session/subcall notification (4 or 5), file preview (6 or 7),
/// or excerpt (8 ready, 9 withdrawn, 10 empty).
/// No I/O or workspace state;
/// checks that the Swift side decodes this header's layout. As for a live
/// update, the event, its arrays and all nested strings are borrowed only
/// until the callback returns. An unknown variant is an invalid argument.
///
/// # Safety
/// The callback must not unwind, and ctx must be valid for it during this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_workspace_sample(
    variant: u32,
    callback: Option<
        unsafe extern "C" fn(ctx: *mut std::ffi::c_void, event: *const AnyoneWorkspaceEvent),
    >,
    ctx: *mut std::ffi::c_void,
) -> AnyoneStatus {
    let Some(callback) = callback else {
        return AnyoneStatus::AnyoneInvalidArgument;
    };
    let ctx = AssertUnwindSafe(ctx);
    boundary(AnyoneStatus::AnyoneSystemError, move || {
        if workspace::emit_sample(variant as usize, callback, *ctx) {
            AnyoneStatus::AnyoneOk
        } else {
            AnyoneStatus::AnyoneInvalidArgument
        }
    })
}

/// Like anyone_workspace_open, but uses only the preloaded environment cache;
/// never starts a shell for hydration. Requires a nonempty, explicit home.
///
/// # Safety
/// Same pointer and callback lifetimes as anyone_workspace_open.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_workspace_open_cached(
    home: AnyoneText,
    daemon_path: AnyoneText,
    auto_archive: bool,
    callback: Option<
        unsafe extern "C" fn(ctx: *mut std::ffi::c_void, event: *const AnyoneWorkspaceEvent),
    >,
    ctx: *mut std::ffi::c_void,
    out: *mut *mut AnyoneWorkspace,
) -> AnyoneStatus {
    // SAFETY: caller lends both paths and writable storage for this call.
    unsafe { workspace::open(home, daemon_path, callback, ctx, out, false, auto_archive) }
}

/// Disconnects and joins both workers without closing any daemon session.
/// Repeated close or NULL is OK. Do not call on main. From a workspace
/// callback returns AnyoneWouldBlock without accessing the handle.
///
/// # Safety
/// Pass a live workspace or NULL. Exclude concurrent uses of the handle and
/// its borrowed runtime while closing (callbacks may still finish).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_workspace_close(ws: *mut AnyoneWorkspace) -> AnyoneStatus {
    // SAFETY: caller keeps the handle live and excludes concurrent uses.
    unsafe { workspace::shutdown(ws, false) }
}

/// Closes if necessary and frees. Do not call on main. NULL is OK. From a
/// workspace callback returns AnyoneWouldBlock without accessing the handle.
///
/// # Safety
/// Pass NULL or transfer a live handle exactly once (except AnyoneWouldBlock).
/// Exclude concurrent use, including all uses of the borrowed runtime.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_workspace_free(ws: *mut AnyoneWorkspace) -> AnyoneStatus {
    // SAFETY: caller transfers the handle and excludes concurrent uses.
    unsafe { workspace::shutdown(ws, true) }
}

// Control calls below only validate/copy their arguments and enqueue. On
// success they return a request ID; completion is AnyoneWorkspaceCommand.

/// Queues project discovery and insertion. Empty paths are rejected.
///
/// # Safety
/// Pass a live workspace or NULL, writable request output and a readable path.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_workspace_add_project(
    ws: *const AnyoneWorkspace,
    path: AnyoneText,
    request: *mut u64,
) -> AnyoneStatus {
    // SAFETY: caller lends the handle, request output and text for this call.
    unsafe {
        workspace::submit(ws, request, |ws| {
            if path.len == 0 {
                return Err(state::Error::Invalid);
            }
            ws.add_project(workspace::path(path)?)
        })
    }
}

/// Queues project removal.
///
/// # Safety
/// Pass a live workspace or NULL and writable request output.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_workspace_remove_project(
    ws: *const AnyoneWorkspace,
    id: i64,
    request: *mut u64,
) -> AnyoneStatus {
    // SAFETY: caller lends the handle and request output for this call.
    unsafe { workspace::submit(ws, request, |ws| ws.remove_project(id)) }
}

/// Requests a background summary for each of the supplied projects.
///
/// # Safety
/// Pass a live workspace or NULL, writable request output and a readable
/// project ID array for this call (which may be NULL if count is zero).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_workspace_refresh_git(
    ws: *const AnyoneWorkspace,
    projects: *const i64,
    count: usize,
    request: *mut u64,
) -> AnyoneStatus {
    // SAFETY: caller lends the handle, project IDs, and request output.
    unsafe {
        workspace::submit(ws, request, |ws| {
            let projects = if count == 0 {
                Vec::new()
            } else {
                if projects.is_null()
                    || !projects.is_aligned()
                    || count > isize::MAX as usize / std::mem::size_of::<i64>()
                {
                    return Err(state::Error::Invalid);
                }
                std::slice::from_raw_parts(projects, count).to_vec()
            };
            ws.refresh_git(projects)
        })
    }
}

/// Queues file collection and replies once with the changes outcome.
/// Closing the workspace cancels pending requests without a callback.
///
/// # Safety
/// Pass a live workspace or NULL and writable request output.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_workspace_list_changes(
    ws: *const AnyoneWorkspace,
    project_id: i64,
    request: *mut u64,
) -> AnyoneStatus {
    // SAFETY: caller lends the handle and request output.
    unsafe { workspace::submit(ws, request, |ws| ws.list_changes(project_id, false)) }
}

/// Replies once with the last available changes for a project without collecting.
/// Closing the workspace cancels pending requests without a callback.
///
/// # Safety
/// Pass a live workspace or NULL and writable request output.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_workspace_cached_changes(
    ws: *const AnyoneWorkspace,
    project_id: i64,
    request: *mut u64,
) -> AnyoneStatus {
    // SAFETY: caller lends the handle and request output.
    unsafe { workspace::submit(ws, request, |ws| ws.list_changes(project_id, true)) }
}

/// Verify the original bytes of a listed file against the same checkout and
/// revision immediately before opening it. Never reconstruct a displayed path.
///
/// # Safety
/// Pass a live workspace or NULL, a readable path range and writable request.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_workspace_check_change(
    ws: *const AnyoneWorkspace,
    project_id: i64,
    revision: u64,
    path: *const u8,
    len: usize,
    request: *mut u64,
) -> AnyoneStatus {
    use std::os::unix::ffi::OsStrExt;
    // SAFETY: the caller lends the range for this call. The command owns its path.
    unsafe {
        workspace::submit(ws, request, |ws| {
            let bytes = input(path, len).map_err(state::Error::Runtime)?;
            if bytes.is_empty() || bytes.contains(&0) || revision == 0 {
                return Err(state::Error::Invalid);
            }
            ws.check_change(
                project_id,
                revision,
                std::ffi::OsStr::from_bytes(bytes).into(),
            )
        })
    }
}

/// Preview a raw path from a specific change list. Use source to request
/// the current text instead of a diff. Pass the previous successful command
/// ID to restore a reading position only if the file identity still matches.
/// Pass zero on an explicit fresh read. Replies once unless the workspace closes.
///
/// # Safety
/// Pass a live workspace or NULL, readable path bytes and writable request.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_workspace_preview_change(
    ws: *const AnyoneWorkspace,
    project_id: i64,
    revision: u64,
    path: *const u8,
    len: usize,
    source: bool,
    previous: u64,
    request: *mut u64,
) -> AnyoneStatus {
    use crate::git::preview::Mode;
    use std::os::unix::ffi::OsStrExt;
    // SAFETY: the caller lends the path only for this call. Queue an owned copy.
    unsafe {
        workspace::submit(ws, request, |ws| {
            let bytes = input(path, len).map_err(state::Error::Runtime)?;
            if bytes.is_empty() || bytes.contains(&0) || revision == 0 {
                return Err(state::Error::Invalid);
            }
            let mode = if source { Mode::Source } else { Mode::Diff };
            ws.preview_change(
                project_id,
                revision,
                std::ffi::OsStr::from_bytes(bytes).into(),
                mode,
                previous,
            )
        })
    }
}

/// Verify a launch folder without creating a project or session. A project
/// ID of zero discovers the folder for a first launch.
///
/// # Safety
/// Pass a live workspace or NULL, writable output and readable path bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_workspace_validate_directory(
    ws: *const AnyoneWorkspace,
    project_id: i64,
    cwd: AnyoneText,
    request: *mut u64,
) -> AnyoneStatus {
    // SAFETY: caller lends the handle, path and writable request output.
    unsafe {
        workspace::submit(ws, request, |ws| {
            ws.validate_directory(project_id, workspace::path(cwd)?)
        })
    }
}

/// Request a bounded excerpt of the current primary run. A successful
/// delivery can be followed by a revocation with the same request ID.
/// A new request replaces any previous read for this workspace.
///
/// # Safety
/// Pass a live workspace or NULL and writable request output.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_workspace_read_excerpt(
    ws: *const AnyoneWorkspace,
    uuid: AnyoneUuid,
    run_us: i64,
    core_id: u64,
    request: *mut u64,
) -> AnyoneStatus {
    // SAFETY: the caller lends the handle and writable output for this call.
    unsafe {
        workspace::submit(ws, request, |ws| {
            if run_us <= 0 || core_id == 0 {
                return Err(state::Error::Invalid);
            }
            ws.read_excerpt(uuid.into(), run_us, core_id)
        })
    }
}

/// Lock-free final check before showing or copying a delivered body.
///
/// # Safety
/// Pass a live workspace or NULL, excluding concurrent close/free.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_workspace_excerpt_current(
    ws: *const AnyoneWorkspace,
    request: u64,
) -> bool {
    if ws.is_null() || !ws.is_aligned() {
        return false;
    }
    // SAFETY: the handle is live and immutably borrowed for this call.
    unsafe { &(*ws).workspace }.excerpt_is_current(request)
}

/// Withdraw a particular read and its file watch. An older ID cannot
/// withdraw a newer request. Discard late callbacks on the receiving side.
///
/// # Safety
/// Pass a live workspace or NULL, excluding concurrent close/free.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_workspace_withdraw_excerpt(
    ws: *const AnyoneWorkspace,
    request: u64,
) {
    boundary(
        (),
        AssertUnwindSafe(|| {
            if !ws.is_null() && ws.is_aligned() {
                // SAFETY: the caller keeps this checked handle alive for the call.
                unsafe { &(*ws).workspace }.withdraw_excerpt(request);
            }
        }),
    );
}

/// Searches archived sessions by project, title, agent or launch model.
/// A zero preferred project
/// leaves the groups in most recently closed order.
///
/// # Safety
/// Pass a live workspace or NULL, writable request output and a readable filter.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_workspace_list_history(
    ws: *const AnyoneWorkspace,
    preferred_project: i64,
    filter: AnyoneText,
    request: *mut u64,
) -> AnyoneStatus {
    // SAFETY: caller lends the handle, request output and filter for this call.
    unsafe {
        workspace::submit(ws, request, |ws| {
            ws.list_history(
                (preferred_project != 0).then_some(preferred_project),
                workspace::text(filter)?.to_owned(),
            )
        })
    }
}

/// Check the selected finished run without launching or releasing it.
///
/// # Safety
/// Pass a live workspace or NULL and writable request output.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_workspace_inspect_recovery(
    ws: *const AnyoneWorkspace,
    run: AnyoneFinishedRun,
    request: *mut u64,
) -> AnyoneStatus {
    // SAFETY: caller lends the handle and request output for this call.
    unsafe {
        workspace::submit(ws, request, |ws| {
            ws.inspect_recovery(run.uuid.into(), run.started_us)
        })
    }
}

/// Queues reopening a session without launching it. If uuid is NULL, choose
/// the latest archive across all projects. The result includes the session UUID.
///
/// # Safety
/// Pass a live workspace or NULL, writable request output and a readable UUID or NULL.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_workspace_reopen_session(
    ws: *const AnyoneWorkspace,
    uuid: *const AnyoneUuid,
    request: *mut u64,
) -> AnyoneStatus {
    // SAFETY: caller lends the handle, request output and optional UUID for this call.
    unsafe {
        workspace::submit(ws, request, |ws| {
            ws.reopen_session(uuid.as_ref().copied().map(Into::into))
        })
    }
}

/// Queues session creation. Empty cwd uses the project's root directory.
///
/// # Safety
/// Pass a live workspace or NULL, writable request output and a readable cwd.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_workspace_create_session(
    ws: *const AnyoneWorkspace,
    project_id: i64,
    cwd: AnyoneText,
    profile_id: i64,
    request: *mut u64,
) -> AnyoneStatus {
    // SAFETY: caller lends the handle, request output and text for this call.
    unsafe {
        workspace::submit(ws, request, |ws| {
            ws.queue_session(project_id, workspace::path(cwd)?, profile_id)
        })
    }
}

/// Queues a session using the previewed preset plus one-time model and effort.
/// Empty values request CLI defaults. A nonzero directory_request must
/// match the last validated folder. Project zero discovers a new project
/// only after any required launch review. This never edits the preset.
///
/// # Safety
/// Pass a live workspace or NULL, writable request output and readable text ranges.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_workspace_create_picked_session(
    ws: *const AnyoneWorkspace,
    project_id: i64,
    cwd: AnyoneText,
    profile_id: i64,
    revision: u64,
    directory_request: u64,
    model: AnyoneText,
    effort: AnyoneText,
    request: *mut u64,
) -> AnyoneStatus {
    // SAFETY: the inputs are borrowed only until the command owns its data.
    unsafe {
        workspace::submit(ws, request, |ws| {
            ws.queue_picked_session(
                project_id,
                workspace::path(cwd)?,
                profile_id,
                revision,
                directory_request,
                (
                    workspace::text(model)?.to_owned(),
                    workspace::text(effort)?.to_owned(),
                ),
            )
        })
    }
}

/// Resolve a launch review. No launch is dispatched on cancellation.
///
/// # Safety
/// Pass a live workspace or NULL and writable request output.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_workspace_resolve_launch(
    ws: *const AnyoneWorkspace,
    proposal: u64,
    accept: bool,
    request: *mut u64,
) -> AnyoneStatus {
    // SAFETY: caller lends the handle and request output for this call.
    unsafe { workspace::submit(ws, request, |ws| ws.resolve_launch(proposal, accept)) }
}

/// Queues a new session with the current default shell profile only.
/// Empty cwd uses the project's root. Without a default shell, reports
/// AnyoneMissingTerminalProfile. Resolve that request with resolve_launch
/// to rebuild or cancel without replacing the selected directory.
///
/// # Safety
/// Pass a live workspace or NULL, writable request output and a readable cwd.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_workspace_create_terminal(
    ws: *const AnyoneWorkspace,
    project_id: i64,
    cwd: AnyoneText,
    request: *mut u64,
) -> AnyoneStatus {
    // SAFETY: caller lends the handle, request output and text for this call.
    unsafe {
        workspace::submit(ws, request, |ws| {
            ws.queue_terminal(project_id, workspace::path(cwd)?)
        })
    }
}

/// Queues focus and on-demand attachment.
///
/// # Safety
/// Pass a live workspace or NULL and writable request output.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_workspace_focus(
    ws: *const AnyoneWorkspace,
    uuid: AnyoneUuid,
    request: *mut u64,
) -> AnyoneStatus {
    // SAFETY: caller lends the handle and request output for this call.
    unsafe { workspace::submit(ws, request, |ws| ws.focus(uuid.into())) }
}

fn workspace_clock_origin() -> std::time::Instant {
    static ORIGIN: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    *ORIGIN.get_or_init(std::time::Instant::now)
}

fn workspace_event_time(nanos: u64) -> Result<std::time::Instant, crate::state::Error> {
    workspace_clock_origin()
        .checked_add(std::time::Duration::from_nanos(nanos))
        .filter(|at| *at <= std::time::Instant::now())
        .ok_or(crate::state::Error::Invalid)
}

/// Capture an event time in the same monotonic clock as PTY reports, in ns.
#[unsafe(no_mangle)]
pub extern "C" fn anyone_workspace_event_time() -> u64 {
    workspace_clock_origin()
        .elapsed()
        .as_nanos()
        .try_into()
        .unwrap_or(u64::MAX)
}

/// Acknowledge a presented event or clear reading focus with NULL.
/// Reading never starts or attaches a session.
///
/// # Safety
/// Pass a live workspace or NULL, an optional readable snapshot identity,
/// a timestamp from anyone_workspace_event_time and writable request output.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_workspace_set_reader_at(
    ws: *const AnyoneWorkspace,
    reading: *const AnyoneReading,
    event_time: u64,
    request: *mut u64,
) -> AnyoneStatus {
    // SAFETY: the handle, request and optional reading are live for this call.
    unsafe {
        workspace::submit(ws, request, |ws| {
            let reader = reading.as_ref().map(|r| state::Reading {
                uuid: r.uuid.into(),
                core_id: (r.core_id != 0).then_some(r.core_id),
                run_us: r.run_us,
                version: r.version,
            });
            ws.set_reader_at(reader, workspace_event_time(event_time)?)
        })
    }
}

/// Queues focus with a timestamp from anyone_workspace_event_time.
///
/// # Safety
/// Pass a live workspace or NULL and writable request output.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_workspace_focus_at(
    ws: *const AnyoneWorkspace,
    uuid: AnyoneUuid,
    event_time: u64,
    request: *mut u64,
) -> AnyoneStatus {
    // SAFETY: caller lends the handle and request output for this call.
    unsafe {
        workspace::submit(ws, request, |ws| {
            ws.focus_at(uuid.into(), workspace_event_time(event_time)?)
        })
    }
}

/// Focuses an existing session without launching a dormant one. The timestamp
/// must come from anyone_workspace_event_time.
///
/// # Safety
/// Pass a live workspace or NULL and writable request output.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_workspace_focus_existing_at(
    ws: *const AnyoneWorkspace,
    uuid: AnyoneUuid,
    event_time: u64,
    request: *mut u64,
) -> AnyoneStatus {
    // SAFETY: caller lends the handle and request output for this call.
    unsafe {
        workspace::submit(ws, request, |ws| {
            ws.focus_existing_at(uuid.into(), workspace_event_time(event_time)?)
        })
    }
}

/// Checks an exact notification target after inventory reconciliation. Zero
/// subcall_id focuses that dispatch without recovery; otherwise only validate.
/// Success follows a current workspace snapshot, including any required attach.
///
/// # Safety
/// Pass a live workspace or NULL and writable request output.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_workspace_visit_notification_at(
    ws: *const AnyoneWorkspace,
    uuid: AnyoneUuid,
    run_us: i64,
    subcall_id: u64,
    event_time: u64,
    request: *mut u64,
) -> AnyoneStatus {
    // SAFETY: caller lends the handle and request output for this call.
    unsafe {
        workspace::submit(ws, request, |ws| {
            if run_us <= 0 {
                return Err(state::Error::Invalid);
            }
            let target = state::NotificationTarget {
                uuid: uuid.into(),
                run_us,
                subcall: (subcall_id != 0).then_some(subcall_id),
            };
            ws.visit_notification_at(target, workspace_event_time(event_time)?)
        })
    }
}

/// Withdraws an unconsumed notification visit by request ID. Never launches a
/// session or overrides newer focus. Safe if the visit has already failed.
///
/// # Safety
/// Pass a live workspace or NULL and writable request output.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_workspace_withdraw_notification(
    ws: *const AnyoneWorkspace,
    visit: u64,
    request: *mut u64,
) -> AnyoneStatus {
    // SAFETY: caller lends the handle and request output for this call.
    unsafe { workspace::submit(ws, request, |ws| ws.withdraw_notification(visit)) }
}

/// Confirms the displayed recovery prompt for the currently focused session.
///
/// # Safety
/// Pass a live workspace or NULL and writable request output.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_workspace_confirm_recovery(
    ws: *const AnyoneWorkspace,
    uuid: AnyoneUuid,
    request: *mut u64,
) -> AnyoneStatus {
    // SAFETY: caller lends the handle and request output for this call.
    unsafe { workspace::submit(ws, request, |ws| ws.confirm_recovery(uuid.into())) }
}

/// Queues replacement of a compatible, outdated daemon. Completion is asynchronous.
///
/// # Safety
/// Pass a live workspace or NULL and writable request output.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_workspace_restart_daemon(
    ws: *const AnyoneWorkspace,
    generation: u64,
    alive_sessions: usize,
    request: *mut u64,
) -> AnyoneStatus {
    // SAFETY: caller lends the handle and request output for this call.
    unsafe {
        workspace::submit(ws, request, |ws| {
            ws.restart_daemon(generation, alive_sessions)
        })
    }
}

/// Queues a session visibility change.
///
/// # Safety
/// Pass a live workspace or NULL and writable request output.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_workspace_set_visible(
    ws: *const AnyoneWorkspace,
    uuid: AnyoneUuid,
    visible: bool,
    request: *mut u64,
) -> AnyoneStatus {
    // SAFETY: caller lends the handle and request output for this call.
    unsafe { workspace::submit(ws, request, |ws| ws.set_visible(uuid.into(), visible)) }
}

/// Queues an explicit session close (as opposed to disconnecting the App).
///
/// # Safety
/// Pass a live workspace or NULL and writable request output.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_workspace_close_session(
    ws: *const AnyoneWorkspace,
    uuid: AnyoneUuid,
    request: *mut u64,
) -> AnyoneStatus {
    // SAFETY: caller lends the handle and request output for this call.
    unsafe { workspace::submit(ws, request, |ws| ws.close_session(uuid.into())) }
}

/// Apply only to future direct Agent exits. Disabling cancels queued
/// automatic requests without changing user-initiated actions.
///
/// # Safety
/// Pass a live workspace or NULL and writable request output.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_workspace_set_auto_archive(
    ws: *const AnyoneWorkspace,
    enabled: bool,
    request: *mut u64,
) -> AnyoneStatus {
    // SAFETY: caller lends the handle and request output for this call.
    unsafe { workspace::submit(ws, request, |ws| ws.set_auto_archive(enabled)) }
}

/// Archive the confirmed, finished runs in a single project. With reopen,
/// accept only one direct agent and reply after it is dormant again.
///
/// # Safety
/// Pass a live workspace or NULL, an initialized array of count runs, and
/// writable request output. The array is copied during this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_workspace_finish_exited(
    ws: *const AnyoneWorkspace,
    runs: *const AnyoneFinishedRun,
    count: usize,
    reopen: bool,
    request: *mut u64,
) -> AnyoneStatus {
    // SAFETY: the caller lends the handle, array and output for this call.
    unsafe {
        workspace::submit(ws, request, |ws| {
            if count == 0
                || (reopen && count != 1)
                || runs.is_null()
                || !runs.is_aligned()
                || count > isize::MAX as usize / std::mem::size_of::<AnyoneFinishedRun>()
            {
                return Err(state::Error::Invalid);
            }
            let runs = std::slice::from_raw_parts(runs, count)
                .iter()
                .map(|run| (run.uuid.into(), run.started_us))
                .collect();
            ws.finish_exited(runs, reopen)
        })
    }
}

/// Queues a manual session title update.
///
/// # Safety
/// Pass a live workspace or NULL, writable request output and a readable title.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_workspace_rename_session(
    ws: *const AnyoneWorkspace,
    uuid: AnyoneUuid,
    title: AnyoneText,
    request: *mut u64,
) -> AnyoneStatus {
    // SAFETY: caller lends the handle, request output and text for this call.
    unsafe {
        workspace::submit(ws, request, |ws| {
            ws.rename_session(uuid.into(), workspace::text(title)?.into())
        })
    }
}

/// Acknowledge the exact warning displayed in a focused subcall drawer.
///
/// # Safety
/// Pass a live workspace or NULL and writable request output.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_workspace_read_subcall_warning(
    ws: *const AnyoneWorkspace,
    owner: AnyoneUuid,
    run_us: i64,
    id: u64,
    version: u64,
    request: *mut u64,
) -> AnyoneStatus {
    // SAFETY: the caller keeps both pointers live for the submission.
    unsafe {
        workspace::submit(ws, request, |ws| {
            ws.read_subcall_warning(owner.into(), run_us, id, version)
        })
    }
}

/// Opt in to one background notification per subcall and warning category.
///
/// # Safety
/// Pass a live workspace or NULL and writable request output.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_workspace_set_subcall_alerts(
    ws: *const AnyoneWorkspace,
    enabled: bool,
    request: *mut u64,
) -> AnyoneStatus {
    // SAFETY: caller keeps both pointers live through this submission.
    unsafe { workspace::submit(ws, request, |ws| ws.set_subcall_alerts(enabled)) }
}

/// Queues App foreground/background state.
///
/// # Safety
/// Pass a live workspace or NULL and writable request output.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_workspace_set_app_active(
    ws: *const AnyoneWorkspace,
    active: bool,
    request: *mut u64,
) -> AnyoneStatus {
    // SAFETY: caller lends the handle and request output for this call.
    unsafe { workspace::submit(ws, request, |ws| ws.set_app_active(active)) }
}

/// Queues foreground/background state with a timestamp from anyone_workspace_event_time.
///
/// # Safety
/// Pass a live workspace or NULL and writable request output.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_workspace_set_app_active_at(
    ws: *const AnyoneWorkspace,
    active: bool,
    event_time: u64,
    request: *mut u64,
) -> AnyoneStatus {
    // SAFETY: caller lends the handle and request output for this call.
    unsafe {
        workspace::submit(ws, request, |ws| {
            ws.set_app_active_at(active, workspace_event_time(event_time)?)
        })
    }
}

/// Queues main-window visibility for subcall details and system telemetry.
///
/// # Safety
/// Pass a live workspace or NULL and writable request output.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_workspace_set_window_visible(
    ws: *const AnyoneWorkspace,
    visible: bool,
    request: *mut u64,
) -> AnyoneStatus {
    // SAFETY: caller lends the handle and request output for this call.
    unsafe { workspace::submit(ws, request, |ws| ws.set_window_visible(visible)) }
}

/// Enables the system sampler only while its metrics are shown. Disabled by
/// default. This setting never pauses subcall details in a visible window.
///
/// # Safety
/// Pass a live workspace or NULL and writable request output.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_workspace_set_system_metrics(
    ws: *const AnyoneWorkspace,
    enabled: bool,
    request: *mut u64,
) -> AnyoneStatus {
    // SAFETY: caller lends the handle and request output for this call.
    unsafe { workspace::submit(ws, request, |ws| ws.set_system_metrics(enabled)) }
}

/// Enable or drop the companion observer. A remaining-percent threshold of
/// zero disables quota reminders. No extra worker or polling is involved.
///
/// # Safety
/// Pass a live workspace or NULL and writable request output.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_workspace_set_companion(
    ws: *const AnyoneWorkspace,
    enabled: bool,
    threshold: u8,
    breaks: bool,
    recap: bool,
    request: *mut u64,
) -> AnyoneStatus {
    // SAFETY: caller lends the handle and request output for this call.
    unsafe {
        workspace::submit(ws, request, |ws| {
            if threshold > 100 {
                return Err(state::Error::Invalid);
            }
            ws.set_companion(enabled.then_some(state::CompanionSettings {
                threshold,
                breaks,
                recap,
            }))
        })
    }
}

/// Acknowledge a visible recap. Stale or repeated confirmations are ignored.
///
/// # Safety
/// Pass a live workspace or NULL and writable request output.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_workspace_companion_recap_shown(
    ws: *const AnyoneWorkspace,
    day: u32,
    request: *mut u64,
) -> AnyoneStatus {
    // SAFETY: caller lends the handle and request output for this call.
    unsafe { workspace::submit(ws, request, |ws| ws.companion_recap_shown(day)) }
}

/// Queues following a log stream (AnyoneSubcallStream value). Replaces any
/// previous follow. Completion precedes the first AnyoneWorkspaceSubcallLog.
///
/// # Safety
/// Keep ws live for this call and lend exclusive writable request storage.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_workspace_follow_subcall_log(
    ws: *const AnyoneWorkspace,
    id: u64,
    stream: u32,
    request: *mut u64,
) -> AnyoneStatus {
    // SAFETY: the caller keeps the handle live and request writable and exclusive.
    unsafe {
        workspace::submit(ws, request, |ws| {
            let stream = workspace::subcall_stream(stream)?;
            ws.follow_subcall_log(Some((id, stream)))
        })
    }
}

/// Follow one Codex invocation's turn. Replaces the active log or timeline
/// subscription. The caller's subscription number is echoed on each update.
///
/// # Safety
/// Keep ws live for this call and lend exclusive writable request storage.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_workspace_follow_subcall_timeline(
    ws: *const AnyoneWorkspace,
    id: u64,
    subscription: u64,
    request: *mut u64,
) -> AnyoneStatus {
    // SAFETY: the caller keeps the handle live and request writable and exclusive.
    unsafe {
        workspace::submit(ws, request, |ws| {
            ws.follow_subcall_timeline(id, subscription)
        })
    }
}

/// Queues stopping the workspace's current log or timeline follow, if any.
///
/// # Safety
/// Keep ws live for this call and lend exclusive writable request storage.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_workspace_stop_subcall_log(
    ws: *const AnyoneWorkspace,
    request: *mut u64,
) -> AnyoneStatus {
    // SAFETY: the caller keeps the handle live and request writable and exclusive.
    unsafe { workspace::submit(ws, request, |ws| ws.follow_subcall_log(None)) }
}

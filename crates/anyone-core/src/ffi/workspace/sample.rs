//! A fixed workspace snapshot for checking the Swift side of the bridge.
//!
//! Rows come from three templates: ordinary distinct values, extremes, and
//! absent values (zero, NULL, or empty). Each numeric field in a row has its own
//! value, and each Boolean field of a row type has its own pattern across the
//! three rows, so a stale layout, a swapped field, or a wrong array stride reads
//! something else. Four variants give every top-level Boolean and every array
//! length its own pattern too. The Swift bridge test mirrors these values;
//! change both together.

use super::*;
use crate::agents::AgentKind;
use crate::store::ProjectFields;
use state::{
    CompanionEvent, CompanionSnapshot, Lifecycle, ProfileSnapshot, ProjectGitSnapshot,
    ProjectSnapshot, QuotaSnapshot, SessionSnapshot, StdinKind, SubcallSnapshot, SubcallStream,
    SubcallWarning, WaitingKind, WorkspaceSnapshot,
};

/// Multibyte text longer than 255 bytes.
fn long(label: &str) -> String {
    format!("{label}/项目/👩‍💻/").repeat(12)
}

fn uuid(row: u8) -> Uuid {
    let text = format!("{row:08x}-0000-4000-8000-{row:012x}");
    let mut bytes = [0; 36];
    bytes.copy_from_slice(text.as_bytes());
    Uuid::new(bytes).expect("sample UUID")
}

fn project(row: u8) -> ProjectSnapshot {
    let (id, name, git) = match row {
        0 => (
            11,
            "one".to_owned(),
            ProjectGitSnapshot::Ready {
                branch: "main".into(),
                worktree: "/projects/one".into(),
                changed_files: 12,
                lines_added: 13,
                lines_removed: 14,
            },
        ),
        1 => (
            i64::MAX,
            long("name"),
            ProjectGitSnapshot::Ready {
                branch: long("branch"),
                worktree: long("/checkout"),
                changed_files: usize::MAX,
                lines_added: u64::MAX,
                lines_removed: u64::MAX - 1,
            },
        ),
        _ => (i64::MIN, String::new(), ProjectGitSnapshot::NotRepository),
    };
    ProjectSnapshot {
        id,
        git_cwd: (row == 1).then(|| long("/checkout/sub")),
        git_refreshing: row == 1,
        git_revision: if row == 0 { 1 } else { u64::MAX },
        fields: ProjectFields {
            key: String::new(),
            root_path: match row {
                0 => "/projects/one".into(),
                1 => long("/root"),
                _ => String::new(),
            },
            name,
            git_common_dir: None,
            sort_order: 0,
            created_at: 0,
        },
        git,
    }
}

fn profile(row: u8) -> ProfileSnapshot {
    let text = |label: &str| match row {
        0 => format!("{label}-0"),
        1 => long(label),
        _ => String::new(),
    };
    ProfileSnapshot {
        id: [21, i64::MAX, i64::MIN][row as usize],
        revision: [22, u64::MAX, 0][row as usize],
        launch_risks: [3, 1, 0][row as usize],
        agent_kind: ["codex", "claude", ""][row as usize].into(),
        name: text("profile"),
        model: (row < 2).then(|| text("model")),
        effort: (row < 2).then(|| text("effort")),
        extra_args: text("args"),
        extra_env: text("env"),
        option_as_alt: ["left", "right", "false"][row as usize].into(),
        is_default: row == 0,
        sort_order: [23, i64::MAX, i64::MIN][row as usize],
    }
}

fn session(row: u8, variant: usize) -> SessionSnapshot {
    let text = |label: &str| match row {
        0 => Some(format!("{label}-0")),
        1 => Some(long(label)),
        _ => None,
    };
    let (lifecycle, shell_agent, shell_status) = match row {
        0 => (Lifecycle::Running, Some("claude"), Some(Lifecycle::Ready)),
        1 => (Lifecycle::WaitingInput(WaitingKind::Auth), None, None),
        _ => (Lifecycle::Closing, None, None),
    };
    // One distinct three-row pattern per Boolean field.
    let bit = |pattern: [bool; 3]| pattern[row as usize];
    let ordinary = row == 0;
    let extreme = row == 1;
    SessionSnapshot {
        uuid: uuid(row + 1),
        project_id: [31, i64::MAX, i64::MIN][row as usize],
        cwd: text("cwd").unwrap_or_default(),
        agent_kind: ["shell", "agy", ""][row as usize].into(),
        profile_id: [Some(32), Some(i64::MAX), None][row as usize],
        model: text("model"),
        effort: text("effort"),
        option_as_alt: ["right", "left", "both"][row as usize].into(),
        // Row 2 keeps an empty title apart from an absent one.
        title: text("title").or_else(|| Some(String::new())),
        title_is_manual: false,
        lifecycle,
        shell_agent,
        shell_status,
        unread: bit([true, false, false]),
        run_us: [34, i64::MAX, 1][row as usize],
        read_version: [42, u64::MAX, 0][row as usize],
        core_id: [Some(33), Some(u64::MAX), None][row as usize],
        replay_truncated: [Some(false), Some(true), None][row as usize],
        pid: None,
        pid_started_at: None,
        finished_run: [Some(34), Some(i64::MAX), None][row as usize],
        exit_screen_empty: bit([true, false, true]),
        remaining_processes: bit([false, true, true]),
        // Constant across rows within a variant, so variant 2 flips row 1.
        verifying_exit: bit([true, true, true]) && (variant, row) != (2, 1),
        last_exit_code: ordinary.then_some(35),
        last_exit_signal: extreme.then_some(i32::MAX),
        last_error: text("error"),
        recovery_confirmation: bit([false, true, false]),
        adopted: bit([true, false, false]),
        can_excerpt: (variant, row) == (2, 1),
        visible: bit([false, false, true]),
        displaced: bit([true, true, false]),
        created_at: [1_700_000_000_036, i64::MAX, i64::MIN][row as usize],
        last_active_at: [1_700_000_000_037, i64::MAX - 1, 0][row as usize],
        extra_running_subcalls: [38, usize::MAX, 0][row as usize],
        observed_model: if (variant, row) == (2, 1) {
            Some("3p-sample".into())
        } else {
            text("observed-model")
        },
        tokens_input: [39, u64::MAX, 0][row as usize],
        tokens_cache_read: [40, u64::MAX - 1, 0][row as usize],
        tokens_cache_write: [41, u64::MAX - 2, 0][row as usize],
        tokens_output: [42, u64::MAX - 3, 0][row as usize],
        tokens_reasoning: [43, u64::MAX - 4, 0][row as usize],
        context_tokens: [44, u64::MAX - 5, 0][row as usize],
        output_tokens_per_second: [45.5, f64::MAX, 0.0][row as usize],
        quota_account_id: [46, u32::MAX, 0][row as usize],
        cost_usd: [Some(47.25), Some(0.0), None][row as usize],
        observed_effort: text("observed-effort"),
    }
}

fn subcall(row: u8) -> SubcallSnapshot {
    let text = |label: &str| match row {
        0 => Some(format!("{label}-0")),
        1 => Some(long(label)),
        _ => None,
    };
    SubcallSnapshot {
        id: [51, u64::MAX, 1][row as usize],
        parent_id: [Some(52), Some(u64::MAX - 1), None][row as usize],
        session: uuid(row + 1),
        pid: [53, i32::MAX, i32::MIN][row as usize],
        agent_kind: [AgentKind::Codex, AgentKind::Agy, AgentKind::Pi][row as usize],
        model: text("model"),
        effort: text("effort"),
        cwd: text("cwd"),
        started_at_ms: [1_700_000_000_054, i64::MAX, i64::MIN][row as usize],
        ended_at_ms: [1_700_000_000_055, i64::MAX - 1, 0][row as usize],
        cpu_ns: [56, u64::MAX, 0][row as usize],
        stdin: [StdinKind::PipeClosed, StdinKind::DevNull, StdinKind::Other][row as usize],
        stdout_path: text("stdout"),
        stderr_path: text("stderr"),
        result_path: text("result"),
        warning: match row {
            0 => SubcallWarning::Log,
            1 => SubcallWarning::NoFinalOutput,
            _ => SubcallWarning::None,
        },
        log_warning: (row == 0).then(|| ("usage limit", "warning-0".into())),
        pending_warning: [57, u64::MAX, 0][row as usize],
        event_log: row == 0,
        timeline_candidate: row == 1,
        automatic_log: [
            Some(SubcallStream::Result),
            Some(SubcallStream::Stderr),
            None,
        ][row as usize],
    }
}

fn quota(row: u8) -> QuotaSnapshot {
    QuotaSnapshot {
        agent_kind: ["claude", "agy", ""][row as usize].into(),
        account_id: [61, u32::MAX, 0][row as usize],
        window: ["5h", "3p-7d", ""][row as usize],
        used_percent: [62.5, f64::MAX, 0.0][row as usize],
        resets_at_ms: [Some(1_700_000_000_063), Some(i64::MAX), None][row as usize],
        observed_at_ms: [1_700_000_000_064, i64::MAX - 1, i64::MIN][row as usize],
    }
}

/// Top-level Booleans by variant, one row per field as labeled.
/// Variant 0 is the first column; no two fields share a pattern.
const FLAGS: [[bool; 4]; 10] = [
    [true, false, false, false], // daemon_outdated
    [false, true, false, false], // daemon_updating
    [true, true, false, false],  // daemon_alive_sessions_valid
    [true, false, true, false],  // prevent_sleep
    [true, false, false, true],  // focused is set
    [false, false, true, false], // app_active
    [true, true, true, false],   // environment refresh finished
    [false, true, true, false],  // environment refresh ok
    [true, true, false, true],   // has_archived_sessions
    [true, false, true, true],   // system_network is set
];

/// Array lengths by variant: projects, profiles, sessions, subcalls, quotas,
/// CPU history. No two arrays share a pattern.
const LENGTHS: [[usize; 4]; 6] = [
    [3, 1, 0, 2],
    [3, 2, 1, 0],
    [3, 0, 2, 1],
    [3, 2, 0, 1],
    [3, 1, 2, 0],
    [3, 0, 1, 2],
];

pub(super) fn emit(variant: usize, callback: ForeignCallback) -> bool {
    match variant {
        0..=3 => callback.emit(state::Event::Snapshot(&snapshot(variant))),
        // Same UUID, different dispatches. Neither identity fits exactly in a Double.
        4 | 5 => {
            let (run_us, subcall, title, body) = if variant == 4 {
                (
                    9_007_199_254_740_993,
                    None,
                    "会话提醒",
                    "claude · 等你确认权限",
                )
            } else {
                (
                    i64::MAX,
                    Some(u64::MAX),
                    "子调用提醒",
                    "codex · 日志中有告警",
                )
            };
            callback.emit(state::Event::Notification {
                uuid: uuid(1),
                run_us,
                note: &state::Notification {
                    title: title.into(),
                    body: body.into(),
                },
                subcall,
            });
        }
        6 => {
            use git::preview::{Document, Line, LineKind, Mode};
            let mut doc = Document::new(
                Mode::Diff,
                Some("1a2b3c4".into()),
                Some(PathBuf::from(std::ffi::OsStr::from_bytes(b"src/old\xff"))),
                true,
            );
            doc.lines = [
                (LineKind::Hunk, 0, 0, "@@ -3,2 +8,2 @@"),
                (LineKind::Context, 3, 8, "中文 🧭"),
                (LineKind::Removed, 4, 0, ""),
                (LineKind::Added, 0, 9, "新增"),
                (LineKind::Note, 0, 0, "说明"),
            ]
            .into_iter()
            .map(|(kind, old, new, text)| Line {
                kind,
                old,
                new,
                text: text.into(),
            })
            .collect();
            callback.emit(state::Event::FilePreview {
                request: u64::MAX - 7,
                result: Ok(&doc),
            });
        }
        7 => callback.emit(state::Event::FilePreview {
            request: 81,
            result: Err(git::preview::Problem::Changed),
        }),
        8 => callback.emit(state::Event::Excerpt {
            request: u64::MAX - 9,
            result: Ok(&[
                state::ExcerptTurn {
                    time_ms: None,
                    prompt: "  原文\n第二行  ".into(),
                    reply: None,
                },
                state::ExcerptTurn {
                    time_ms: Some(1_800_000_001_000),
                    prompt: "test".into(),
                    reply: Some("答复".into()),
                },
            ]),
        }),
        9 => callback.emit(state::Event::Excerpt {
            request: u64::MAX - 9,
            result: Err(state::ExcerptProblem::Changed),
        }),
        10 => callback.emit(state::Event::Excerpt {
            request: 82,
            result: Ok(&[]),
        }),
        _ => return false,
    }
    true
}

fn snapshot(variant: usize) -> WorkspaceSnapshot {
    let flag = |field: usize| FLAGS[field][variant];
    let rows = |array: usize| 0..LENGTHS[array][variant] as u8;
    let companion = [
        Some(CompanionEvent::LowQuota(2)),
        Some(CompanionEvent::LowQuota(0)),
        Some(CompanionEvent::Finished(uuid(2), 9)),
        None,
    ][variant];
    WorkspaceSnapshot {
        projects: rows(0).map(project).collect(),
        profiles: rows(1).map(profile).collect(),
        fallback_profile: [Some(80), None, Some(i64::MAX), Some(81)][variant],
        sessions: rows(2).map(|row| session(row, variant)).collect(),
        subcalls: rows(3).map(subcall).collect(),
        quotas: rows(4).map(quota).collect(),
        running_count: 71,
        daemon_outdated: flag(0),
        daemon_updating: flag(1),
        daemon_alive_sessions: 72,
        daemon_generation: u64::MAX,
        daemon_alive_sessions_valid: flag(2),
        prevent_sleep: flag(3),
        focused: flag(4).then(|| uuid(2)),
        app_active: flag(5),
        environment_refresh: flag(6).then_some((flag(7), 73)),
        system_cpu_percent: 74.5,
        system_cpu_history: [75.0, 0.0, f32::MAX][..LENGTHS[5][variant]].to_vec(),
        system_mem_used_bytes: 76,
        system_mem_total_bytes: u64::MAX,
        system_network: flag(9).then_some([77, u64::MAX]),
        has_archived_sessions: flag(8),
        history_revision: 78,
        companion: CompanionSnapshot {
            today: 79,
            yesterday: u32::MAX,
            event: companion,
        },
    }
}

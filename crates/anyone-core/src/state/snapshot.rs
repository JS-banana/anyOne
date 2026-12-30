use super::*;
use crate::{profile, store::quotas};
use std::{collections::BTreeMap, time::Duration};

const INTERVAL: Duration = Duration::from_millis(250);

#[cfg_attr(test, derive(Default))]
#[derive(Clone, Debug)]
pub struct WorkspaceSnapshot {
    pub projects: Vec<ProjectSnapshot>,
    pub profiles: Vec<ProfileSnapshot>,
    /// The preset to use when the requested agent kind has no default.
    pub fallback_profile: Option<i64>,
    pub sessions: Vec<SessionSnapshot>,
    pub subcalls: Vec<SubcallSnapshot>,
    pub running_count: usize,
    pub daemon_outdated: bool,
    pub daemon_updating: bool,
    pub daemon_alive_sessions: usize,
    pub daemon_generation: u64,
    pub daemon_alive_sessions_valid: bool,
    pub prevent_sleep: bool,
    pub focused: Option<Uuid>,
    pub app_active: bool,
    pub environment_refresh: Option<(bool, u64)>,
    pub quotas: Vec<QuotaSnapshot>,
    pub system_cpu_percent: f32,
    pub system_cpu_history: Vec<f32>,
    pub system_mem_used_bytes: u64,
    pub system_mem_total_bytes: u64,
    pub system_network: Option<[u64; 2]>,
    pub has_archived_sessions: bool,
    pub history_revision: u64,
    pub companion: CompanionSnapshot,
}

#[derive(Clone, Debug)]
pub struct QuotaSnapshot {
    pub agent_kind: String,
    pub account_id: u32,
    pub window: &'static str,
    pub used_percent: f64,
    pub resets_at_ms: Option<i64>,
    pub observed_at_ms: i64,
}

impl QuotaSnapshot {
    // An observation can become stale without a vendor-supplied reset date.
    pub(crate) fn expires_at_ms(&self) -> Option<i64> {
        let hours = match self.window {
            "5h" | "3p-5h" => 5,
            "7d" | "3p-7d" => 7 * 24,
            _ => return None,
        };
        Some(
            self.resets_at_ms
                .unwrap_or_else(|| self.observed_at_ms.saturating_add(hours * 3_600_000)),
        )
    }
}

#[derive(Clone, Debug)]
pub struct ProjectSnapshot {
    pub id: i64,
    pub fields: store::ProjectFields,
    pub git: ProjectGitSnapshot,
    pub git_cwd: Option<String>,
    pub git_refreshing: bool,
    pub git_revision: u64,
}

#[derive(Clone, Debug, Default)]
pub enum ProjectGitSnapshot {
    #[default]
    Unknown,
    NotRepository,
    Failed,
    Ready {
        worktree: String,
        branch: String,
        changed_files: usize,
        lines_added: u64,
        lines_removed: u64,
    },
}

#[derive(Clone)]
pub struct ProfileSnapshot {
    pub id: i64,
    pub revision: u64,
    pub launch_risks: u32,
    pub agent_kind: String,
    pub name: String,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub extra_args: String,
    pub extra_env: String,
    pub option_as_alt: String,
    pub is_default: bool,
    pub sort_order: i64,
}

impl std::fmt::Debug for ProfileSnapshot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProfileSnapshot")
            .field("id", &self.id)
            .field("agent_kind", &self.agent_kind)
            .field("name", &self.name)
            .field("is_default", &self.is_default)
            .field("sort_order", &self.sort_order)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Debug)]
pub struct SessionSnapshot {
    pub uuid: Uuid,
    pub project_id: i64,
    pub cwd: String,
    pub agent_kind: String,
    pub profile_id: Option<i64>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub option_as_alt: String,
    pub title: Option<String>,
    pub title_is_manual: bool,
    pub lifecycle: Lifecycle,
    pub shell_agent: Option<&'static str>,
    pub shell_status: Option<Lifecycle>,
    pub unread: bool,
    pub run_us: i64,
    pub read_version: u64,
    pub core_id: Option<u64>,
    pub replay_truncated: Option<bool>,
    pub pid: Option<u32>,
    pub pid_started_at: Option<i64>,
    pub finished_run: Option<i64>,
    pub exit_screen_empty: bool,
    pub remaining_processes: bool,
    pub verifying_exit: bool,
    pub last_exit_code: Option<i32>,
    pub last_exit_signal: Option<i32>,
    pub last_error: Option<String>,
    pub recovery_confirmation: bool,
    pub adopted: bool,
    pub can_excerpt: bool,
    pub visible: bool,
    pub displaced: bool,
    pub created_at: i64,
    pub last_active_at: i64,
    pub extra_running_subcalls: usize,
    pub observed_model: Option<String>,
    pub tokens_input: u64,
    pub tokens_cache_read: u64,
    pub tokens_cache_write: u64,
    pub tokens_output: u64,
    pub tokens_reasoning: u64,
    pub context_tokens: u64,
    pub output_tokens_per_second: f64,
    pub quota_account_id: u32,
    pub cost_usd: Option<f64>,
    pub observed_effort: Option<String>,
}

impl SessionSnapshot {
    /// None means the active configuration or model cannot identify a pool.
    pub(crate) fn quota_partner(&self) -> Option<bool> {
        if self.quota_account_id == 0 {
            return None;
        }
        match self.agent_kind.as_str() {
            "claude" | "codex" => Some(false),
            "agy" => {
                let model = self
                    .observed_model
                    .as_deref()
                    .filter(|m| !m.is_empty())
                    .or(self.model.as_deref())?;
                if model.len() > 3 && model.as_bytes()[..3].eq_ignore_ascii_case(b"3p-") {
                    Some(true)
                } else if model
                    .as_bytes()
                    .get(..6)
                    .is_some_and(|s| s.eq_ignore_ascii_case(b"gemini"))
                    && matches!(model.as_bytes().get(6), None | Some(b'-' | b' '))
                {
                    Some(false)
                } else {
                    None
                }
            }
            _ => None,
        }
    }
}

#[derive(Default)]
pub(super) struct Push {
    pub pending: bool,
    pub last: Option<Instant>,
    quota_accounts: BTreeMap<(String, String), u32>,
}

impl Push {
    pub fn deadline(&self) -> Option<Instant> {
        self.pending
            .then(|| self.last.map_or_else(Instant::now, |last| last + INTERVAL))
    }

    fn account_id(&mut self, kind: &str, account: &str) -> u32 {
        // Keep sessions without a known CLI data directory unmapped.
        if account.is_empty() {
            return 0;
        }
        let next = u32::try_from(self.quota_accounts.len() + 1).expect("quota account ID overflow");
        *self
            .quota_accounts
            .entry((kind.to_owned(), account.to_owned()))
            .or_insert(next)
    }
}

impl State {
    pub(super) fn push_snapshot(&mut self) {
        let profiles = self
            .profiles
            .iter()
            .map(|p| ProfileSnapshot {
                id: p.id,
                revision: self.profiles_revision,
                launch_risks: crate::agents::AgentKind::parse(&p.fields.agent_kind)
                    .and_then(|kind| crate::agents::launch_risks(kind, &p.fields.launch).ok())
                    .unwrap_or_default(),
                agent_kind: p.fields.agent_kind.clone(),
                name: p.fields.name.clone(),
                model: p.fields.launch.model.clone(),
                effort: p.fields.launch.effort.clone(),
                extra_args: profile::args_text(&p.fields.launch).unwrap_or_default(),
                extra_env: profile::env_text(&p.fields.launch).unwrap_or_default(),
                option_as_alt: p.fields.launch.option_as_alt.clone(),
                is_default: p.fields.is_default,
                sort_order: p.fields.sort_order,
            })
            .collect::<Vec<_>>();
        let fallback_profile = profile::fallback_default(
            profiles
                .iter()
                .filter(|p| p.is_default)
                .map(|p| (p.id, p.agent_kind.as_str(), p.sort_order)),
        );
        let mut running_count = 0;
        let mut prevent_sleep = false;
        let overflow = self.subcalls.overflow();
        let sessions = self
            .sessions
            .iter()
            .map(|s| {
                let row = &s.row;
                let lifecycle = s.lifecycle();
                let tokens = s.token_totals();
                let shell = s.foreground_agent();
                prevent_sleep |= lifecycle == Lifecycle::Running;
                running_count +=
                    usize::from(shell.map_or(lifecycle, |f| f.status) == Lifecycle::Running);
                SessionSnapshot {
                    uuid: s.uuid,
                    project_id: row.project_id,
                    cwd: row.cwd.clone(),
                    agent_kind: row.agent_kind.clone(),
                    profile_id: row.profile_id,
                    model: row.launch.model.clone(),
                    effort: row.launch.effort.clone(),
                    option_as_alt: row.launch.option_as_alt.clone(),
                    title: if shell.is_some() {
                        row.title.clone()
                    } else {
                        s.display_title().map(str::to_owned)
                    },
                    shell_agent: shell.map(|f| f.actor.agent.as_str()),
                    shell_status: shell.map(|f| f.status),
                    title_is_manual: row.title_is_manual,
                    lifecycle,
                    unread: row.unread,
                    run_us: s.run_us(),
                    read_version: if s.readable() { s.read_version } else { 0 },
                    core_id: s.core_id,
                    replay_truncated: s.core_id.and(s.replay_truncated),
                    pid: row.pid,
                    pid_started_at: row.pid_started_at,
                    finished_run: s.finished_run(),
                    remaining_processes: s.has_background_work(),
                    verifying_exit: s.check_exit_screen
                        && !s.remaining_processes
                        && s.core_id.is_some(),
                    exit_screen_empty: !s.has_background_work()
                        && s.ended()
                        && (s.exit_screen_empty || (s.core_id.is_none() && s.remote.is_none())),
                    last_exit_code: row.last_exit_code,
                    last_exit_signal: row.last_exit_signal,
                    last_error: row.last_error.clone(),
                    recovery_confirmation: s.needs_recovery_confirmation(),
                    adopted: row.adopted,
                    can_excerpt: s.excerpt_identity().is_some(),
                    visible: s.visible,
                    displaced: s.displaced,
                    created_at: row.created_at,
                    last_active_at: row.last_active_at,
                    extra_running_subcalls: overflow.get(&s.uuid).copied().unwrap_or(0),
                    observed_model: if let Some(f) = shell {
                        f.actor.model.clone()
                    } else {
                        transcripts::observed_model(row).map(str::to_owned)
                    },
                    tokens_input: tokens.input,
                    tokens_cache_read: tokens.cache_read,
                    tokens_cache_write: tokens.cache_write,
                    tokens_output: tokens.output,
                    tokens_reasoning: tokens.reasoning,
                    context_tokens: row.context_tokens.unwrap_or(0),
                    output_tokens_per_second: s.transcripts.rate(row.transcript_path.as_deref()),
                    quota_account_id: if matches!(
                        row.agent_kind.as_str(),
                        "claude" | "codex" | "agy"
                    ) {
                        self.push.account_id(
                            &row.agent_kind,
                            &quotas::account(row.vendor_data_dir.as_deref()),
                        )
                    } else {
                        0
                    },
                    cost_usd: row.cost_usd,
                    observed_effort: if let Some(f) = shell {
                        f.actor.effort.clone()
                    } else {
                        row.observed_effort.clone()
                    },
                }
            })
            .collect();
        let quotas = self
            .quotas
            .iter()
            .filter_map(|(key, value)| {
                let used_percent = value.used_percent?;
                let (agent, window) = key.source();
                Some(QuotaSnapshot {
                    agent_kind: agent.to_owned(),
                    account_id: self.push.account_id(agent, &key.account),
                    window,
                    used_percent,
                    resets_at_ms: value.resets_at_ms,
                    observed_at_ms: value.observed_at_ms,
                })
            })
            .collect();
        self.push.pending = false;
        self.git_changes.sync_running(
            self.sessions
                .iter()
                .filter(|s| s.lifecycle() == Lifecycle::Running)
                .map(|s| s.row.project_id),
            Instant::now(),
        );
        let mut snapshot = WorkspaceSnapshot {
            projects: self
                .projects
                .iter()
                .map(|project| ProjectSnapshot {
                    id: project.id,
                    fields: project.fields.clone(),
                    git: self.git_changes.snapshot(project.id),
                    git_cwd: self.git_changes.directory(project.id).map(str::to_owned),
                    git_refreshing: self.git_changes.refreshing(project.id),
                    git_revision: self.git_changes.revision(project.id),
                })
                .collect(),
            profiles,
            fallback_profile,
            sessions,
            subcalls: self.subcalls.snapshots(Instant::now(), &self.sessions),
            running_count,
            daemon_outdated: self.inventory.daemon_outdated(),
            daemon_updating: self.daemon_restart.is_some(),
            daemon_alive_sessions: self.inventory.daemon_alive_sessions.unwrap_or_default(),
            daemon_generation: self.inventory.daemon_generation.unwrap_or_default(),
            daemon_alive_sessions_valid: self.inventory.daemon_alive_sessions.is_some(),
            prevent_sleep,
            focused: self.focused,
            app_active: self.app_active,
            environment_refresh: self.environment_refresh,
            quotas,
            system_cpu_percent: self.system.sample.cpu_percent.unwrap_or(-1.0),
            system_cpu_history: self.system.cpu_history.iter().copied().collect(),
            system_mem_used_bytes: self.system.sample.mem_used_bytes,
            system_mem_total_bytes: self.system.sample.mem_total_bytes,
            system_network: self.system.sample.network,
            has_archived_sessions: self.has_archived_sessions,
            history_revision: self.history_revision,
            companion: CompanionSnapshot::default(),
        };
        snapshot.companion = self.companion_snapshot(&snapshot);
        (self.events)(Event::Snapshot(&snapshot));
        self.push.last = Some(Instant::now());
    }
}

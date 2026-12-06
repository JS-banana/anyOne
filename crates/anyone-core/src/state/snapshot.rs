use super::*;
use std::time::Duration;

const INTERVAL: Duration = Duration::from_millis(250);

#[derive(Clone, Debug)]
pub struct WorkspaceSnapshot {
    pub projects: Vec<ProjectSnapshot>,
    pub profiles: Vec<ProfileSnapshot>,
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
}

#[derive(Clone, Debug)]
pub struct ProjectSnapshot {
    pub id: i64,
    pub fields: store::ProjectFields,
    pub git: ProjectGitSnapshot,
}

#[derive(Clone, Debug, Default)]
pub enum ProjectGitSnapshot {
    #[default]
    Unknown,
    NotRepository,
    Ready {
        branch: String,
        changed_files: usize,
        lines_added: u64,
        lines_removed: u64,
    },
}

#[derive(Clone, Debug)]
pub struct ProfileSnapshot {
    pub id: i64,
    pub agent_kind: String,
    pub name: String,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub option_as_alt: String,
    pub is_default: bool,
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
    pub unread: bool,
    pub core_id: Option<u64>,
    pub pid: Option<u32>,
    pub pid_started_at: Option<i64>,
    pub last_exit_code: Option<i32>,
    pub last_exit_signal: Option<i32>,
    pub last_error: Option<String>,
    pub recovery_confirmation: bool,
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
}

#[derive(Default)]
pub(super) struct Push {
    pub pending: bool,
    pub last: Option<Instant>,
}

impl Push {
    pub fn deadline(&self) -> Option<Instant> {
        self.pending
            .then(|| self.last.map_or_else(Instant::now, |last| last + INTERVAL))
    }
}

impl State {
    pub(super) fn push_snapshot(&mut self) {
        // The presentation types don't have environment fields. Never clone
        // the persistence structs containing extra_env_json into a snapshot.
        let profiles = self
            .profiles
            .iter()
            .map(|p| ProfileSnapshot {
                id: p.id,
                agent_kind: p.fields.agent_kind.clone(),
                name: p.fields.name.clone(),
                model: p.fields.launch.model.clone(),
                effort: p.fields.launch.effort.clone(),
                option_as_alt: p.fields.launch.option_as_alt.clone(),
                is_default: p.fields.is_default,
            })
            .collect();
        let mut running_count = 0;
        let overflow = self.subcalls.overflow();
        let sessions = self
            .sessions
            .iter()
            .map(|s| {
                let row = &s.row;
                let lifecycle = s.lifecycle();
                let tokens = s.token_totals();
                running_count += usize::from(lifecycle == Lifecycle::Running);
                SessionSnapshot {
                    uuid: s.uuid,
                    project_id: row.project_id,
                    cwd: row.cwd.clone(),
                    agent_kind: row.agent_kind.clone(),
                    profile_id: row.profile_id,
                    model: row.launch.model.clone(),
                    effort: row.launch.effort.clone(),
                    option_as_alt: row.launch.option_as_alt.clone(),
                    title: s.display_title().map(str::to_owned),
                    title_is_manual: row.title_is_manual,
                    lifecycle,
                    unread: row.unread,
                    core_id: s.core_id,
                    pid: row.pid,
                    pid_started_at: row.pid_started_at,
                    last_exit_code: row.last_exit_code,
                    last_exit_signal: row.last_exit_signal,
                    last_error: row.last_error.clone(),
                    recovery_confirmation: s.needs_recovery_confirmation(),
                    visible: s.visible,
                    displaced: s.displaced,
                    created_at: row.created_at,
                    last_active_at: row.last_active_at,
                    extra_running_subcalls: overflow.get(&s.uuid).copied().unwrap_or(0),
                    observed_model: row.observed_model.clone(),
                    tokens_input: tokens.input,
                    tokens_cache_read: tokens.cache_read,
                    tokens_cache_write: tokens.cache_write,
                    tokens_output: tokens.output,
                    tokens_reasoning: tokens.reasoning,
                    context_tokens: row.context_tokens.unwrap_or(0),
                    output_tokens_per_second: s.transcripts.rate(row.transcript_path.as_deref()),
                }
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
        (self.events)(Event::Snapshot(&WorkspaceSnapshot {
            projects: self
                .projects
                .iter()
                .map(|project| ProjectSnapshot {
                    id: project.id,
                    fields: project.fields.clone(),
                    git: self.git_changes.snapshot(project.id),
                })
                .collect(),
            profiles,
            sessions,
            subcalls: self.subcalls.snapshots(Instant::now()),
            running_count,
            daemon_outdated: self.inventory.daemon_outdated(),
            daemon_updating: self.daemon_restart.is_some(),
            daemon_alive_sessions: self.inventory.daemon_alive_sessions.unwrap_or_default(),
            daemon_generation: self.inventory.daemon_generation.unwrap_or_default(),
            daemon_alive_sessions_valid: self.inventory.daemon_alive_sessions.is_some(),
            prevent_sleep: running_count != 0,
            focused: self.focused,
            app_active: self.app_active,
            environment_refresh: self.environment_refresh,
        }));
        self.push.last = Some(Instant::now());
    }
}

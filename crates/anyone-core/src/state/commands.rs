use super::{
    model::{Session, db_path, dispatch_time, now, uuid_text},
    reconcile::GitJob,
    *,
};
use crate::{
    agents::{self, AgentKind, LaunchError},
    observe, profile,
};
use std::{collections::HashSet, path::Path};

const INITIAL_SIZE: Size = Size {
    cols: 80,
    rows: 24,
    cell_w: 8,
    cell_h: 16,
};

pub(super) struct Launch {
    pub request: CommandId,
    pub uuid: Uuid,
    recovering: bool,
}

pub(super) struct DirectoryCheck {
    cwd: PathBuf,
    selected: git::DirectoryStamp,
    project: i64,
    created_at: Option<i64>,
    action: DirectoryAction,
}

enum DirectoryAction {
    Add,
    Preview,
    Create(Uuid, SessionProfile, u64),
}

// One modal decision per window. A new review supersedes an older one;
// approvals never carry arbitrary arguments back across the UI boundary.
pub(super) enum ReviewedLaunch {
    Create {
        uuid: Uuid,
        project: i64,
        created_at: Option<i64>,
        directory: Box<git::LaunchDirectory>,
        choice: SessionProfile,
        revision: u64,
    },
    Recover {
        uuid: Uuid,
        dispatched: Option<i64>,
        confirmed: bool,
    },
}

pub(super) enum SessionProfile {
    Id(i64),
    Picked {
        id: i64,
        revision: u64,
        directory_request: CommandId,
        model: String,
        effort: String,
    },
    DefaultShell,
}

pub(super) enum Action {
    AddProject(PathBuf),
    ValidateDirectory(i64, PathBuf),
    RemoveProject(i64),
    RenameProject(i64, String),
    ReorderProjects(Vec<i64>),
    RefreshGit(Vec<i64>),
    ListChanges(i64, bool),
    CheckChange(i64, u64, PathBuf),
    PreviewChange(i64, u64, PathBuf, git::preview::Mode, CommandId),
    ReadExcerpt(Uuid, i64, u64),
    Inspect(history::Query),
    ReopenSession(Option<Uuid>),
    AddProfile(String),
    UpdateProfile(i64, profile::Field, String),
    RemoveProfile(i64),
    SetDefaultProfile(i64),
    CreateSession(Option<Uuid>, i64, PathBuf, SessionProfile),
    ResolveLaunch(CommandId, bool),
    RestartDaemon {
        generation: u64,
        alive_sessions: usize,
    },
    Focus(Uuid, Instant),
    FocusExisting(Uuid, Instant),
    VisitNotification(NotificationTarget, Instant),
    WithdrawNotification(CommandId),
    ConfirmRecovery(Uuid),
    SetVisible(Uuid, bool, Instant),
    CloseSession(Uuid),
    FinishExited(Vec<(Uuid, i64)>, bool),
    SetAutoArchive(bool),
    RenameSession(Uuid, String),
    SetAppActive(bool, Instant),
    SetReader(Option<Reading>, Instant),
    ReadSubcallWarning(Uuid, i64, u64, u64),
    SetSubcallAlerts(bool),
    SetWindowVisible(bool, Instant),
    SetSystemMetrics(bool),
    SetCompanion(Option<CompanionSettings>),
    RecapShown(u32),
    FollowSubcall(Option<(u64, SubcallStream)>),
    FollowTimeline(u64, u64),
}

impl Action {
    pub(super) fn withdraws_excerpt(&self, owner: Uuid) -> bool {
        match self {
            Self::SetAppActive(false, _)
            | Self::SetWindowVisible(false, _)
            | Self::RestartDaemon { .. } => true,
            Self::SetVisible(uuid, false, _) | Self::CloseSession(uuid) => *uuid == owner,
            Self::Focus(uuid, _) | Self::FocusExisting(uuid, _) => *uuid != owner,
            Self::VisitNotification(target, _) => target.uuid != owner,
            _ => false,
        }
    }

    pub(super) fn blocked_during_daemon_update(&self) -> bool {
        matches!(
            self,
            Self::CreateSession(..)
                | Self::ResolveLaunch(..)
                | Self::Focus(..)
                | Self::FocusExisting(..)
                | Self::VisitNotification(..)
                | Self::ConfirmRecovery(..)
                | Self::RestartDaemon { .. }
                | Self::CloseSession(..)
                | Self::FinishExited(..)
                | Self::ReopenSession(..)
        )
    }
}

impl Workspace {
    pub fn resolve_launch(&self, proposal: CommandId, accept: bool) -> Result<CommandId, Error> {
        self.submit(Action::ResolveLaunch(proposal, accept))
    }

    fn submit(&self, action: Action) -> Result<CommandId, Error> {
        let request = self.next.fetch_add(1, Ordering::Relaxed);
        self.mailbox.send(Message::Command(request, action))?;
        Ok(request)
    }

    pub fn add_project(&self, path: PathBuf) -> Result<CommandId, Error> {
        self.submit(Action::AddProject(path))
    }

    pub fn validate_directory(&self, project: i64, path: PathBuf) -> Result<CommandId, Error> {
        self.submit(Action::ValidateDirectory(project, path))
    }

    pub fn remove_project(&self, id: i64) -> Result<CommandId, Error> {
        self.submit(Action::RemoveProject(id))
    }

    pub fn rename_project(&self, id: i64, name: String) -> Result<CommandId, Error> {
        self.submit(Action::RenameProject(id, name))
    }

    /// The caller supplies every project exactly once, in display order.
    pub fn reorder_projects(&self, ids: Vec<i64>) -> Result<CommandId, Error> {
        self.submit(Action::ReorderProjects(ids))
    }

    pub fn refresh_git(&self, projects: Vec<i64>) -> Result<CommandId, Error> {
        self.submit(Action::RefreshGit(projects))
    }

    pub fn list_changes(&self, project: i64, cached_only: bool) -> Result<CommandId, Error> {
        self.submit(Action::ListChanges(project, cached_only))
    }

    pub fn check_change(
        &self,
        project: i64,
        revision: u64,
        path: PathBuf,
    ) -> Result<CommandId, Error> {
        self.submit(Action::CheckChange(project, revision, path))
    }

    pub fn read_excerpt(&self, uuid: Uuid, run_us: i64, core: u64) -> Result<CommandId, Error> {
        self.submit(Action::ReadExcerpt(uuid, run_us, core))
    }

    pub fn excerpt_is_current(&self, request: CommandId) -> bool {
        request != 0 && self.mailbox.excerpt.load(Ordering::Acquire) == request
    }

    pub fn withdraw_excerpt(&self, request: CommandId) {
        if self.mailbox.expire_excerpt(request) {
            let _ = self.mailbox.send(Message::WithdrawExcerpt(request, false));
        }
    }

    pub(crate) fn preview_change(
        &self,
        project: i64,
        revision: u64,
        path: PathBuf,
        mode: git::preview::Mode,
        previous: CommandId,
    ) -> Result<CommandId, Error> {
        self.submit(Action::PreviewChange(
            project, revision, path, mode, previous,
        ))
    }

    pub fn list_history(
        &self,
        preferred_project: Option<i64>,
        filter: String,
    ) -> Result<CommandId, Error> {
        self.submit(Action::Inspect(history::Query::History(
            preferred_project,
            filter,
        )))
    }

    pub fn inspect_recovery(&self, uuid: Uuid, started_us: i64) -> Result<CommandId, Error> {
        self.submit(Action::Inspect(history::Query::Ended(uuid, started_us)))
    }

    pub fn reopen_session(&self, uuid: Option<Uuid>) -> Result<CommandId, Error> {
        self.submit(Action::ReopenSession(uuid))
    }

    pub fn add_profile(&self, kind: String) -> Result<CommandId, Error> {
        self.submit(Action::AddProfile(kind))
    }

    pub fn update_profile(
        &self,
        id: i64,
        field: profile::Field,
        value: String,
    ) -> Result<CommandId, Error> {
        self.submit(Action::UpdateProfile(id, field, value))
    }

    pub fn remove_profile(&self, id: i64) -> Result<CommandId, Error> {
        self.submit(Action::RemoveProfile(id))
    }

    pub fn set_default_profile(&self, id: i64) -> Result<CommandId, Error> {
        self.submit(Action::SetDefaultProfile(id))
    }

    /// Allocate the UUID now; the correlated result reports persistence/launch.
    pub fn create_session(
        &self,
        project_id: i64,
        cwd: PathBuf,
        profile_id: i64,
    ) -> Result<(CommandId, Uuid), Error> {
        let uuid = io::new_uuid().map_err(Error::Runtime)?;
        let request = self.submit(Action::CreateSession(
            Some(uuid),
            project_id,
            cwd,
            SessionProfile::Id(profile_id),
        ))?;
        Ok((request, uuid))
    }

    pub(crate) fn queue_session(
        &self,
        project_id: i64,
        cwd: PathBuf,
        profile_id: i64,
    ) -> Result<CommandId, Error> {
        self.submit(Action::CreateSession(
            None,
            project_id,
            cwd,
            SessionProfile::Id(profile_id),
        ))
    }

    pub(crate) fn queue_picked_session(
        &self,
        project_id: i64,
        cwd: PathBuf,
        id: i64,
        revision: u64,
        directory_request: CommandId,
        (model, effort): (String, String),
    ) -> Result<CommandId, Error> {
        self.submit(Action::CreateSession(
            None,
            project_id,
            cwd,
            SessionProfile::Picked {
                id,
                revision,
                directory_request,
                model,
                effort,
            },
        ))
    }

    pub(crate) fn queue_terminal(&self, project_id: i64, cwd: PathBuf) -> Result<CommandId, Error> {
        self.submit(Action::CreateSession(
            None,
            project_id,
            cwd,
            SessionProfile::DefaultShell,
        ))
    }

    pub fn focus(&self, uuid: Uuid) -> Result<CommandId, Error> {
        self.focus_at(uuid, Instant::now())
    }

    pub(crate) fn focus_at(&self, uuid: Uuid, at: Instant) -> Result<CommandId, Error> {
        self.submit(Action::Focus(uuid, at))
    }

    pub(crate) fn focus_existing_at(&self, uuid: Uuid, at: Instant) -> Result<CommandId, Error> {
        self.submit(Action::FocusExisting(uuid, at))
    }

    pub(crate) fn visit_notification_at(
        &self,
        target: NotificationTarget,
        at: Instant,
    ) -> Result<CommandId, Error> {
        self.submit(Action::VisitNotification(target, at))
    }

    pub(crate) fn withdraw_notification(&self, visit: CommandId) -> Result<CommandId, Error> {
        self.submit(Action::WithdrawNotification(visit))
    }

    pub fn confirm_recovery(&self, uuid: Uuid) -> Result<CommandId, Error> {
        self.submit(Action::ConfirmRecovery(uuid))
    }

    pub fn restart_daemon(
        &self,
        generation: u64,
        alive_sessions: usize,
    ) -> Result<CommandId, Error> {
        self.submit(Action::RestartDaemon {
            generation,
            alive_sessions,
        })
    }

    pub fn set_visible(&self, uuid: Uuid, visible: bool) -> Result<CommandId, Error> {
        self.submit(Action::SetVisible(uuid, visible, Instant::now()))
    }

    pub fn close_session(&self, uuid: Uuid) -> Result<CommandId, Error> {
        self.submit(Action::CloseSession(uuid))
    }

    pub fn set_auto_archive(&self, enabled: bool) -> Result<CommandId, Error> {
        self.submit(Action::SetAutoArchive(enabled))
    }

    pub fn finish_exited(&self, runs: Vec<(Uuid, i64)>, reopen: bool) -> Result<CommandId, Error> {
        self.submit(Action::FinishExited(runs, reopen))
    }

    pub fn rename_session(&self, uuid: Uuid, title: String) -> Result<CommandId, Error> {
        self.submit(Action::RenameSession(uuid, title))
    }

    pub fn set_subcall_alerts(&self, enabled: bool) -> Result<CommandId, Error> {
        self.submit(Action::SetSubcallAlerts(enabled))
    }

    pub fn set_app_active(&self, active: bool) -> Result<CommandId, Error> {
        self.set_app_active_at(active, Instant::now())
    }

    pub(crate) fn set_app_active_at(&self, active: bool, at: Instant) -> Result<CommandId, Error> {
        self.submit(Action::SetAppActive(active, at))
    }

    pub fn set_window_visible(&self, visible: bool) -> Result<CommandId, Error> {
        self.submit(Action::SetWindowVisible(visible, Instant::now()))
    }

    pub(crate) fn read_subcall_warning(
        &self,
        owner: Uuid,
        run_us: i64,
        id: u64,
        version: u64,
    ) -> Result<CommandId, Error> {
        self.submit(Action::ReadSubcallWarning(owner, run_us, id, version))
    }

    pub(crate) fn set_reader_at(
        &self,
        reader: Option<Reading>,
        at: Instant,
    ) -> Result<CommandId, Error> {
        self.submit(Action::SetReader(reader, at))
    }

    pub fn set_companion(&self, settings: Option<CompanionSettings>) -> Result<CommandId, Error> {
        self.submit(Action::SetCompanion(settings))
    }

    pub fn companion_recap_shown(&self, day: u32) -> Result<CommandId, Error> {
        self.submit(Action::RecapShown(day))
    }

    pub fn set_system_metrics(&self, enabled: bool) -> Result<CommandId, Error> {
        self.submit(Action::SetSystemMetrics(enabled))
    }

    pub fn follow_subcall_timeline(&self, id: u64, subscription: u64) -> Result<CommandId, Error> {
        self.submit(Action::FollowTimeline(id, subscription))
    }

    pub fn follow_subcall_log(
        &self,
        target: Option<(u64, SubcallStream)>,
    ) -> Result<CommandId, Error> {
        self.submit(Action::FollowSubcall(target))
    }
}

impl State {
    pub(super) fn command(&mut self, request: CommandId, action: Action) {
        let result = match action {
            Action::AddProject(path) => {
                if let Err(error) = self.resolve_directory(request, 0, path, DirectoryAction::Add) {
                    self.complete(request, Err(error));
                }
                return;
            }
            Action::ValidateDirectory(project, path) => {
                // Only the most recently opened picker may authorize a launch.
                self.directory_preview.take_if(|(id, _, _)| *id != 0);
                self.cancel_directory_checks(
                    |check| matches!(check.action, DirectoryAction::Preview),
                    || Error::DirectoryUnverified,
                );
                if let Err(error) =
                    self.resolve_directory(request, project, path, DirectoryAction::Preview)
                {
                    self.complete(request, Err(error));
                }
                return;
            }
            Action::CreateSession(uuid, project, cwd, profile) => {
                if let Err(error) = uuid
                    .map_or_else(io::new_uuid, Ok)
                    .map_err(Error::Runtime)
                    .and_then(|uuid| {
                        self.resolve_directory(
                            request,
                            project,
                            cwd,
                            DirectoryAction::Create(uuid, profile, self.profiles_revision),
                        )
                    })
                {
                    self.complete(request, Err(error));
                }
                return;
            }
            Action::ResolveLaunch(proposal, accept) => {
                if let Err(error) = self.resolve_launch(request, proposal, accept) {
                    self.complete(request, Err(error));
                }
                return;
            }
            Action::Focus(uuid, at) | Action::FocusExisting(uuid, at) => {
                self.request_focus(request, uuid, at, matches!(action, Action::Focus(..)));
                return;
            }
            Action::VisitNotification(target, at) => {
                self.visit_notification(request, target, at);
                return;
            }
            Action::WithdrawNotification(visit) => {
                self.withdraw_notification(visit);
                self.complete(request, Ok(Outcome::Done));
                return;
            }
            Action::ConfirmRecovery(uuid) => {
                self.confirm_recovery(request, uuid);
                return;
            }
            Action::RestartDaemon {
                generation,
                alive_sessions,
            } => {
                if let Err(error) = self.start_daemon_restart(request, generation, alive_sessions) {
                    self.complete(request, Err(error));
                }
                return;
            }
            Action::FinishExited(runs, reopen) => {
                self.request_finish(request, runs, reopen);
                return;
            }
            Action::SetAutoArchive(enabled) => {
                self.closing.set_auto_archive(enabled);
                self.complete(request, Ok(Outcome::Done));
                return;
            }
            Action::SetSystemMetrics(enabled) => {
                self.system.set_enabled(enabled, Instant::now());
                self.complete(request, Ok(Outcome::Done));
                return;
            }
            Action::SetWindowVisible(visible, _) => {
                if self.companion.is_some() && visible != self.system.window_visible {
                    self.push.pending = true;
                }
                self.system.set_visible(visible, Instant::now());
                self.subcalls.detail_hidden = !visible;
                self.complete(request, Ok(Outcome::Done));
                return;
            }
            Action::ReadSubcallWarning(owner, run_us, id, version) => {
                let result = self.read_subcall_warning(owner, run_us, id, version);
                self.complete(request, result.map(|()| Outcome::Done));
                return;
            }
            Action::SetReader(reader, at) => {
                let result = self.set_reader(reader, at).map(|()| Outcome::Done);
                self.complete(request, result);
                return;
            }
            Action::FollowTimeline(id, subscription) => {
                let result = self
                    .follow_timeline(id, subscription)
                    .map(|()| Outcome::Done);
                self.complete(request, result);
                return;
            }
            Action::FollowSubcall(target) => {
                let result = self.follow_subcall(target).map(|()| Outcome::Done);
                self.complete(request, result);
                return;
            }
            Action::RefreshGit(projects) => {
                let now = Instant::now();
                for id in projects {
                    if self.projects.iter().any(|p| p.id == id) {
                        self.git_changes.request(id, None, now);
                        self.push.pending = true;
                    }
                }
                self.complete(request, Ok(Outcome::Done));
                return;
            }
            Action::ListChanges(project, cached_only) => {
                self.list_changes(request, project, cached_only);
                return;
            }
            Action::CheckChange(project, revision, path) => {
                self.complete(request, self.check_change(project, revision, &path));
                return;
            }
            Action::PreviewChange(project, revision, path, mode, previous) => {
                self.queue_preview(request, project, revision, &path, mode, previous);
                return;
            }
            Action::ReadExcerpt(uuid, run_us, core) => {
                self.read_excerpt(request, uuid, run_us, core);
                return;
            }
            Action::Inspect(query) => {
                self.inspect(request, query);
                return;
            }
            Action::ReopenSession(target) => {
                if let Err(error) = self.check_archive(request, target) {
                    self.complete(request, Err(error));
                }
                return;
            }
            action => self.apply(action),
        };
        self.complete_user(request, result);
    }

    fn complete_user(&mut self, request: CommandId, result: Result<Outcome, Error>) {
        if result.is_ok() {
            self.push_snapshot();
        }
        self.complete(request, result);
    }

    fn apply(&mut self, action: Action) -> Result<Outcome, Error> {
        match action {
            Action::RemoveProject(id) => self.remove_project(id)?,
            Action::RenameProject(id, name) => {
                self.store.rename_project(id, &name)?;
                self.projects
                    .iter_mut()
                    .find(|p| p.id == id)
                    .ok_or(Error::NotFound)?
                    .fields
                    .name = name;
            }
            Action::ReorderProjects(ids) => {
                if ids.len() != self.projects.len()
                    || ids.iter().copied().collect::<HashSet<_>>().len() != ids.len()
                    || !self.projects.iter().all(|p| ids.contains(&p.id))
                {
                    return Err(Error::Invalid);
                }
                self.store.reorder_projects(&ids)?;
                self.projects
                    .sort_by_key(|p| ids.iter().position(|id| *id == p.id));
                for (order, project) in self.projects.iter_mut().enumerate() {
                    project.fields.sort_order = order as i64;
                }
            }
            Action::AddProfile(kind) => return self.add_profile(&kind).map(Outcome::Profile),
            Action::UpdateProfile(id, field, value) => {
                let profile = self
                    .profiles
                    .iter_mut()
                    .find(|p| p.id == id)
                    .ok_or(Error::NotFound)?;
                let mut fields = profile.fields.clone();
                let kind = AgentKind::parse(&fields.agent_kind).ok_or(Error::Invalid)?;
                profile::edit(kind, &mut fields, field, &value).map_err(Error::InvalidProfile)?;
                self.store.update_profile(id, &fields)?;
                profile.fields = fields;
                self.profiles_revision += 1;
            }
            Action::RemoveProfile(id) => {
                let promoted = self.store.delete_profile(id)?;
                self.profiles.retain(|p| p.id != id);
                self.profiles_revision += 1;
                if let Some(profile) = self.profiles.iter_mut().find(|p| Some(p.id) == promoted) {
                    profile.fields.is_default = true;
                }
                for session in &mut self.sessions {
                    if session.row.profile_id == Some(id) {
                        session.row.profile_id = None;
                    }
                }
            }
            Action::SetDefaultProfile(id) => {
                let kind = self
                    .profiles
                    .iter()
                    .find(|p| p.id == id)
                    .ok_or(Error::NotFound)?
                    .fields
                    .agent_kind
                    .clone();
                self.store.set_default_profile(id)?;
                self.profiles_revision += 1;
                for profile in self
                    .profiles
                    .iter_mut()
                    .filter(|p| p.fields.agent_kind == kind)
                {
                    profile.fields.is_default = profile.id == id;
                }
            }
            Action::SetVisible(uuid, visible, at) => {
                let index = self.index(uuid)?;
                if visible && !self.sessions[index].displaced {
                    self.queue_attach(index);
                }
                let s = &mut self.sessions[index];
                if let Some(id) = s.core_id {
                    self.runtime.visible(id, visible).map_err(Error::Runtime)?;
                }
                s.visible = visible;
                if !visible {
                    self.record_foreground(at);
                }
            }
            Action::CloseSession(uuid) => self.close_session(uuid)?,
            Action::RenameSession(uuid, title) => {
                let index = self.index(uuid)?;
                let s = &mut self.sessions[index];
                self.store
                    .set_session_title(&s.row.id, Some(&title), true)?;
                s.row.title = Some(title);
                s.row.title_is_manual = true;
                s.title_scan = agents::TitleScan::default();
            }
            Action::SetCompanion(settings) => self.set_companion(settings)?,
            Action::RecapShown(day) => self.recap_shown(day)?,
            Action::SetSubcallAlerts(enabled) => {
                self.subcalls.alerts_since = enabled.then(model::now).transpose()?;
            }
            Action::SetAppActive(active, at) => {
                self.app_active = active;
                self.record_foreground(at);
            }
            Action::AddProject(_)
            | Action::ValidateDirectory(..)
            | Action::RefreshGit(_)
            | Action::ListChanges(..)
            | Action::CheckChange(..)
            | Action::PreviewChange(..)
            | Action::ReadExcerpt(..)
            | Action::Inspect(..)
            | Action::ReopenSession(..)
            | Action::CreateSession(..)
            | Action::ResolveLaunch(..)
            | Action::RestartDaemon { .. }
            | Action::Focus(..)
            | Action::FocusExisting(..)
            | Action::VisitNotification(..)
            | Action::WithdrawNotification(..)
            | Action::ConfirmRecovery(..)
            | Action::FinishExited(..)
            | Action::SetWindowVisible(..)
            | Action::SetReader(..)
            | Action::ReadSubcallWarning(..)
            | Action::SetSystemMetrics(..)
            | Action::SetAutoArchive(..)
            | Action::FollowSubcall(..)
            | Action::FollowTimeline(..) => unreachable!(),
        }
        Ok(Outcome::Done)
    }

    fn add_profile(&mut self, kind: &str) -> Result<i64, Error> {
        let agent = AgentKind::parse(kind).ok_or(Error::Invalid)?;
        let same_kind = || self.profiles.iter().filter(|p| p.fields.agent_kind == kind);
        let mut fields = same_kind()
            .find(|p| p.fields.is_default)
            .map_or_else(|| profile::blank(agent), |p| p.fields.clone());
        let display_name = if agent == AgentKind::Shell {
            "终端"
        } else {
            kind
        };
        let names: HashSet<_> = self
            .profiles
            .iter()
            .map(|p| p.fields.name.as_str())
            .collect();
        fields.name = (1..)
            .map(|n| format!("{display_name} 预设 {n}"))
            .find(|name| !names.contains(name.as_str()))
            .unwrap();
        fields.is_default = same_kind().next().is_none();
        fields.sort_order = same_kind().map(|p| p.fields.sort_order).max().map_or_else(
            || profile::KINDS.iter().position(|&k| k == agent).unwrap() as i64,
            |last| last.saturating_add(1),
        );
        profile::validate_copy(agent, &mut fields).map_err(Error::InvalidProfile)?;
        let id = self.store.insert_profile(&fields)?;
        self.profiles.push(store::LaunchProfile { id, fields });
        self.profiles_revision += 1;
        self.profiles.sort_by_key(|p| (p.fields.sort_order, p.id));
        Ok(id)
    }

    fn remove_project(&mut self, id: i64) -> Result<(), Error> {
        if self.sessions.iter().any(|s| {
            s.row.project_id == id
                && (!self.inventory.known
                    || !s.ended()
                    || s.has_background_work()
                    || s.check_exit_screen
                    || s.displaced
                    || self.subcalls.has_running(s.uuid)
                    || self.closing.finishing(s.uuid))
        }) {
            return Err(Error::ProjectInUse);
        }
        self.store.delete_project(id)?;
        self.refresh_history();
        self.projects.retain(|p| p.id != id);
        self.cancel_directory_checks(|check| check.project == id, || Error::NotFound);
        self.directory_preview
            .take_if(|(_, project, _)| *project == id);
        if matches!(self.launch_review, Some((_, ReviewedLaunch::Create { project, .. })) if project == id)
        {
            self.launch_review = None;
        }
        for request in self.git_changes.remove(id) {
            self.complete(request, Err(Error::NotFound));
        }
        self.sessions.retain(|s| {
            if s.row.project_id != id {
                return true;
            }
            if s.remote.is_some() {
                let _ = self.runtime.retire_exited(s.uuid);
            }
            if let Some(id) = s.core_id {
                let _ = self.runtime.release(id);
            }
            if self.focused == Some(s.uuid) {
                self.focused = None;
            }
            false
        });
        self.record_foreground(Instant::now());
        Ok(())
    }

    // A running probe still owns its worker slot until ProjectResolved.
    // Retire its command now, so a late result cannot authorize a new run.
    fn cancel_directory_checks(
        &mut self,
        cancel: impl Fn(&DirectoryCheck) -> bool,
        error: fn() -> Error,
    ) -> bool {
        let mut requests = Vec::new();
        if let Some((job, _)) = &mut self.git_thread
            && let GitJob::Directory(request, check) = job
            && cancel(check)
        {
            requests.push(*request);
            *job = GitJob::Discarded;
        }
        self.git_pending.retain(|(job, _)| {
            if let GitJob::Directory(request, check) = job
                && cancel(check)
            {
                requests.push(*request);
                return false;
            }
            true
        });
        for &request in &requests {
            self.complete(request, Err(error()));
        }
        !requests.is_empty()
    }

    pub(super) fn cancel_launch_checks_for_update(&mut self) {
        self.launch_review = None;
        self.directory_preview = None;
        self.cancel_directory_checks(
            |check| !matches!(check.action, DirectoryAction::Add),
            || Error::DaemonUpdating,
        );
    }

    fn resolve_directory(
        &mut self,
        request: CommandId,
        project: i64,
        mut cwd: PathBuf,
        action: DirectoryAction,
    ) -> Result<(), Error> {
        let fields = if project == 0 {
            None
        } else {
            Some(
                &self
                    .projects
                    .iter()
                    .find(|p| p.id == project)
                    .ok_or(Error::NotFound)?
                    .fields,
            )
        };
        if cwd.as_os_str().is_empty() {
            cwd = PathBuf::from(&fields.ok_or(Error::Invalid)?.root_path);
        }
        if !cwd.is_absolute() {
            return Err(Error::Invalid);
        }
        if let DirectoryAction::Create(_, choice, _) = &action {
            let token = match choice {
                SessionProfile::Picked {
                    directory_request, ..
                } => *directory_request,
                _ => 0,
            };
            if let Some((_, _, directory)) =
                self.directory_preview.take_if(|(request, id, preview)| {
                    *request == token && *id == project && preview.cwd == cwd
                })
            {
                return self.complete_directory(request, project, action, directory);
            }
            if token != 0 {
                return Err(Error::DirectoryUnverified);
            }
        }
        let selected = git::DirectoryStamp::read(&cwd).map_err(|_| Error::DirectoryUnverified)?;
        let created_at = fields.map(|p| p.created_at);
        // A plain project's own root needs no external probe. It must
        // still be the selected directory and must not have become a repo.
        if fields.is_some_and(|p| {
            p.git_common_dir.is_none()
                && selected.plain_root()
                && Path::new(&p.root_path) == selected.path()
        }) {
            let directory = git::LaunchDirectory::plain(cwd, selected)
                .map_err(|_| Error::DirectoryUnverified)?;
            return self.complete_directory(request, project, action, Box::new(directory));
        }
        let path = selected.path().to_owned();
        let check = DirectoryCheck {
            cwd,
            selected,
            project,
            created_at,
            action,
        };
        self.git_pending
            .push_back((GitJob::Directory(request, Box::new(check)), path));
        self.start_git();
        Ok(())
    }

    fn complete_directory(
        &mut self,
        request: CommandId,
        project: i64,
        action: DirectoryAction,
        directory: Box<git::LaunchDirectory>,
    ) -> Result<(), Error> {
        match action {
            DirectoryAction::Add => {
                let id = self.insert_project(directory.project.clone())?;
                if self.focused.is_none() {
                    self.select_git_directory(id, db_path(&directory.cwd)?);
                }
                if self
                    .directory_preview
                    .as_ref()
                    .is_none_or(|(request, _, _)| *request == 0)
                {
                    self.directory_preview = Some((0, id, directory));
                }
                self.complete_user(request, Ok(Outcome::Project(id)));
            }
            DirectoryAction::Preview => {
                let response = Outcome::Directory {
                    worktree: directory
                        .project
                        .worktree
                        .as_deref()
                        .map(db_path)
                        .transpose()?
                        .map(str::to_owned),
                    branch: directory.project.branch.clone(),
                };
                self.directory_preview = Some((request, project, directory));
                self.complete(request, Ok(response));
            }
            DirectoryAction::Create(uuid, choice, revision) => {
                if self.daemon_restart.is_some() {
                    return Err(Error::DaemonUpdating);
                }
                if revision != self.profiles_revision {
                    return Err(Error::Invalid);
                }
                return self.create(request, uuid, project, directory, choice, false);
            }
        }
        Ok(())
    }

    pub(super) fn start_git(&mut self) {
        while self.git_thread.is_none()
            && self.git_changes.has_slot(false)
            && let Some((job, path)) = self.git_pending.pop_front()
        {
            let home = self.home.clone();
            let mailbox = Arc::clone(&self.mailbox);
            let strict = matches!(job, GitJob::Directory(..));
            match thread::Builder::new()
                .name("anyone-git".into())
                .spawn(move || {
                    let result = io::utility_qos().map_err(Error::from).and_then(|()| {
                        git::discover(&path, &env::launch_environment(&home, ""), strict)
                            .map_err(Error::from)
                    });
                    let _ = mailbox.send(Message::ProjectResolved(result));
                }) {
                Ok(thread) => self.git_thread = Some((job, thread)),
                Err(error) => self.finish_git(job, Err(error.into())),
            }
        }
    }

    pub(super) fn project_resolved(&mut self, result: Result<git::ProjectIdentity, Error>) {
        if let Some((job, thread)) = self.git_thread.take() {
            let _ = thread.join();
            self.finish_git(job, result);
        }
        self.start_git();
    }

    fn finish_git(&mut self, job: GitJob, result: Result<git::ProjectIdentity, Error>) {
        match job {
            GitJob::Discarded => (),
            GitJob::Directory(request, check) => {
                let result = result
                    .map_err(|_| Error::DirectoryUnverified)
                    .and_then(|identity| {
                        let directory =
                            git::LaunchDirectory::checked(check.cwd, check.selected, identity)
                                .map_err(|_| Error::DirectoryUnverified)?;
                        if check.project != 0 {
                            let p = &self
                                .projects
                                .iter()
                                .find(|p| p.id == check.project)
                                .ok_or(Error::NotFound)?
                                .fields;
                            if Some(p.created_at) != check.created_at
                                || !directory.belongs_to(
                                    Path::new(&p.root_path),
                                    p.git_common_dir.as_deref().map(Path::new),
                                )
                            {
                                return Err(Error::DirectoryUnverified);
                            }
                        }
                        self.complete_directory(
                            request,
                            check.project,
                            check.action,
                            Box::new(directory),
                        )
                    });
                if let Err(error) = result {
                    self.complete(request, Err(error));
                }
            }
            GitJob::Adopt {
                remote,
                started_at,
                cwd,
                kind,
            } => self.adopt_resolved(remote, started_at, cwd, kind, result),
        }
    }

    pub(super) fn insert_project(&mut self, project: git::ProjectIdentity) -> Result<i64, Error> {
        let key = db_path(&project.key)?;
        if let Some(existing) = self.projects.iter().find(|p| p.fields.key == key) {
            return Ok(existing.id);
        }
        let fields = store::ProjectFields {
            key: key.into(),
            name: project.name,
            root_path: db_path(&project.root_path)?.into(),
            git_common_dir: project
                .git_common_dir
                .as_deref()
                .map(db_path)
                .transpose()?
                .map(str::to_owned),
            sort_order: self
                .projects
                .last()
                .map_or(0, |p| p.fields.sort_order.saturating_add(1)),
            created_at: now()?,
        };
        let id = self.store.insert_project(&fields)?;
        self.projects.push(store::Project { id, fields });
        Ok(id)
    }

    fn hold_creation(
        &mut self,
        request: CommandId,
        uuid: Uuid,
        project: i64,
        directory: Box<git::LaunchDirectory>,
        choice: SessionProfile,
    ) {
        let created_at = self
            .projects
            .iter()
            .find(|p| p.id == project)
            .map(|p| p.fields.created_at);
        self.launch_review = Some((
            request,
            ReviewedLaunch::Create {
                uuid,
                project,
                created_at,
                directory,
                choice,
                revision: self.profiles_revision,
            },
        ));
    }

    fn resolve_launch(
        &mut self,
        request: CommandId,
        proposal: CommandId,
        accept: bool,
    ) -> Result<(), Error> {
        let (_, launch) = self
            .launch_review
            .take_if(|(id, _)| *id == proposal)
            .ok_or(Error::Invalid)?;
        if !accept {
            self.complete(request, Ok(Outcome::Done));
            return Ok(());
        }
        match launch {
            ReviewedLaunch::Create {
                uuid,
                project,
                created_at,
                directory,
                choice,
                revision,
            } => {
                if (revision != self.profiles_revision
                    && !matches!(choice, SessionProfile::DefaultShell))
                    || (project != 0
                        && !self
                            .projects
                            .iter()
                            .any(|p| p.id == project && Some(p.fields.created_at) == created_at))
                {
                    return Err(Error::InvalidProfile(profile::FieldError {
                        field: profile::Field::Name,
                        reason: "项目或预设已更改，请重新选择。".into(),
                    }));
                }
                self.create(request, uuid, project, directory, choice, true)
            }
            ReviewedLaunch::Recover {
                uuid,
                dispatched,
                confirmed,
            } => {
                let session = &self.sessions[self.index(uuid)?];
                if self.focused != Some(uuid)
                    || session.lifecycle() != Lifecycle::Dormant
                    || session.row.dispatched_at != dispatched
                    || session.displaced
                    || self.recovery.is_some()
                {
                    return Err(Error::Invalid);
                }
                self.queue_recovery(request, uuid, confirmed, true);
                Ok(())
            }
        }
    }

    fn create(
        &mut self,
        request: CommandId,
        uuid: Uuid,
        project_id: i64,
        directory: Box<git::LaunchDirectory>,
        choice: SessionProfile,
        approved: bool,
    ) -> Result<(), Error> {
        if !directory.current() {
            return Err(Error::DirectoryUnverified);
        }
        if project_id != 0 {
            let project = &self
                .projects
                .iter()
                .find(|p| p.id == project_id)
                .ok_or(Error::NotFound)?
                .fields;
            if !directory.belongs_to(
                Path::new(&project.root_path),
                project.git_common_dir.as_deref().map(Path::new),
            ) {
                return Err(Error::DirectoryUnverified);
            }
        }
        // A deleted ID can be reused for an agent. Resolve the shell kind here,
        // including when the user confirms after another edit created a profile.
        let profile_id = match &choice {
            SessionProfile::Id(id) | SessionProfile::Picked { id, .. } => *id,
            SessionProfile::DefaultShell => {
                match self
                    .profiles
                    .iter()
                    .find(|p| p.fields.agent_kind == "shell" && p.fields.is_default)
                {
                    Some(profile) => profile.id,
                    None if approved => {
                        let id = self.add_profile("shell")?;
                        // The preset is saved even if subsequent session creation fails.
                        self.push_snapshot();
                        id
                    }
                    None => {
                        self.hold_creation(request, uuid, project_id, directory, choice);
                        return Err(Error::MissingTerminalProfile);
                    }
                }
            }
        };
        let profile = self
            .profiles
            .iter()
            .find(|p| p.id == profile_id)
            .ok_or(Error::NotFound)?;
        let customized;
        let profile = if let SessionProfile::Picked {
            revision,
            model,
            effort,
            ..
        } = &choice
        {
            if *revision != self.profiles_revision {
                return Err(Error::InvalidProfile(profile::FieldError {
                    field: profile::Field::Name,
                    reason: "预设已更改，请重新选择。".into(),
                }));
            }
            customized =
                profile::for_session(profile, model, effort).map_err(Error::InvalidProfile)?;
            &customized
        } else {
            profile
        };
        let agent = AgentKind::parse(&profile.fields.agent_kind).ok_or(Error::Invalid)?;
        let risks = agents::launch_risks(agent, &profile.fields.launch).map_err(Error::Launch)?;
        if risks != 0 && !approved {
            self.hold_creation(request, uuid, project_id, directory, choice);
            self.complete(
                request,
                Ok(Outcome::LaunchReview {
                    agent,
                    risks,
                    recovery: None,
                }),
            );
            return Ok(());
        }
        // Folder-first and preset-first launches share this path. A cancelled
        // review cannot leave a newly discovered project behind.
        let profile = profile.clone();
        let project_id = if project_id == 0 {
            self.insert_project(directory.project.clone())?
        } else {
            project_id
        };
        let row = insert_session(
            &mut self.store,
            uuid,
            project_id,
            &directory.cwd,
            store::SessionLaunch::Snapshot(&profile),
            Lifecycle::Starting,
            None,
        )?;
        let mut session = Session::new(uuid, row);
        session.queued_launch = Some(directory);
        self.insert_ordered_session(session);
        self.push_snapshot();
        self.mailbox.send(Message::Launch(request, uuid))
    }

    pub(super) fn launch(&mut self, request: CommandId, uuid: Uuid) -> Result<(), Error> {
        let index = self.index(uuid)?;
        let s = &mut self.sessions[index];
        let directory = s.queued_launch.take().ok_or(Error::Invalid)?;
        if s.lifecycle() != Lifecycle::Starting {
            return Err(Error::Invalid);
        }
        let kind = AgentKind::parse(&s.row.agent_kind).ok_or(LaunchError::UnknownAgent);
        let spec = kind.and_then(|kind| {
            if !directory.current() {
                return Err(LaunchError::CwdUnavailable);
            }
            let hydrated = self
                .hydrated
                .as_ref()
                .ok_or(LaunchError::MissingCli(kind))?;
            agents::launch_in_environment(
                &s.row,
                &hydrated.detection,
                hydrated.for_session(&s.row.id),
                Some(agents::TapInvocation::new(
                    &self.home,
                    self.tap_executable.as_deref(),
                )),
            )
        });
        self.dispatch_spawn(request, index, spec, false)
    }

    pub(super) fn reject_launch_for_update(&mut self, request: CommandId, uuid: Uuid) {
        let result = self.index(uuid).and_then(|index| {
            self.sessions[index].queued_launch = None;
            self.fail_launch(index, "正在更新守护进程".into())?;
            Err(Error::DaemonUpdating)
        });
        self.complete(request, result);
    }

    pub(super) fn dispatch_spawn(
        &mut self,
        request: CommandId,
        index: usize,
        spec: Result<agents::LaunchSpec, LaunchError>,
        recovering: bool,
    ) -> Result<(), Error> {
        debug_assert!(self.spawning.is_none());
        let s = &self.sessions[index];
        let uuid = s.uuid;
        let option = s.row.launch.option_as_alt.as_str().into();
        let queued = spec.map_err(Error::Launch).and_then(|spec| {
            let s = &mut self.sessions[index];
            let time = dispatch_time()?;
            let directory = AgentKind::parse(&s.row.agent_kind)
                .and_then(|kind| agents::data_directory(kind, &spec.env, &spec.cwd));
            self.store
                .record_dispatch(&s.row.id, time, directory.as_deref())?;
            s.uuid_released = false;
            s.row.dispatched_at = Some(time);
            s.row.vendor_data_dir = directory;
            // IO enqueues this before the first output/exit of the new PTY.
            let mailbox = self.mailbox.clone();
            self.runtime
                .spawn_workspace(uuid, spec, INITIAL_SIZE, option, move |result| {
                    let _ = mailbox.send(Message::SpawnResult(request, result));
                })
                .map_err(Error::Runtime)
        });
        if let Err(error) = queued {
            return self
                .record_spawn_result(index, recovering, Err(error))
                .map(|_| ());
        }
        self.spawning = Some(Launch {
            request,
            uuid,
            recovering,
        });
        Ok(())
    }

    pub(super) fn spawn_result(
        &mut self,
        request: CommandId,
        result: Result<io::Spawned, io::SpawnError>,
    ) {
        let Some(job) = self.spawning.take_if(|job| job.request == request) else {
            return;
        };
        let spawned = match result {
            Ok(spawned) => {
                self.connected_for_spawn();
                Ok(spawned)
            }
            Err(io::SpawnError::Rejected(error)) => {
                self.connected_for_spawn();
                Err(Error::Runtime(error))
            }
            Err(io::SpawnError::Runtime(error)) => Err(Error::Runtime(error)),
            Err(io::SpawnError::Uncertain) => Err(Error::SpawnUncertain),
        };
        // Another project or session can be inserted/removed during launch.
        let result = self
            .index(job.uuid)
            .and_then(|index| self.record_spawn_result(index, job.recovering, spawned));
        self.complete(request, result);
    }

    fn record_spawn_result(
        &mut self,
        index: usize,
        recovering: bool,
        spawned: Result<io::Spawned, Error>,
    ) -> Result<Outcome, Error> {
        let uuid = self.sessions[index].uuid;
        let spawned = match spawned {
            Ok(spawned) => spawned,
            Err(error) => {
                if matches!(
                    error,
                    Error::SpawnUncertain | Error::Runtime(RuntimeError::Stopped)
                ) {
                    // A lost reply is not a rejection. Persist enough to
                    // distinguish it from a never-dispatched Starting on restart.
                    self.inventory.known = false;
                    self.inventory.incompatible = false;
                    self.schedule_list();
                    self.sessions[index].row.spawn_uncertain = true;
                    self.store
                        .mark_spawn_uncertain(&self.sessions[index].row.id)?;
                    return Err(error);
                }
                let reason = match &error {
                    Error::Launch(error) => error.to_string(),
                    Error::Runtime(RuntimeError::DaemonStartup(detail)) => detail.clone(),
                    Error::Runtime(RuntimeError::DaemonIncompatible) => {
                        self.inventory.incompatible = true;
                        self.inventory.known = false;
                        self.inventory.due = None;
                        "守护进程协议不兼容".into()
                    }
                    Error::Runtime(RuntimeError::Invalid) => "启动规格无效".into(),
                    _ => "无法启动会话".into(),
                };
                if recovering {
                    self.recovery_failed(index, &reason)?;
                } else {
                    self.fail_launch(index, reason)?;
                }
                self.push_snapshot();
                return Err(error);
            }
        };
        let s = &mut self.sessions[index];
        s.core_id = Some(spawned.id);
        s.replay_truncated = None;
        s.remote = Some(INITIAL_SIZE);
        self.push.pending = true;
        if s.visible {
            let _ = self.runtime.visible(spawned.id, true);
        }
        self.mark_spawned(index, spawned.pid)?;
        if self.sessions[index].row.agent_kind == "agy" {
            self.sessions[index].agy_auth_grace =
                Some(spawned.at + std::time::Duration::from_secs(1));
        }
        if let Err(error) = self.seed_vendor_id(index) {
            self.warn(error);
        }
        self.sessions[index].schedule_vendor_lookup(spawned.at);
        self.push_snapshot();
        Ok(if recovering {
            Outcome::Done
        } else {
            Outcome::Session(uuid)
        })
    }

    pub(super) fn fail_launch(&mut self, index: usize, reason: String) -> Result<(), Error> {
        let s = &mut self.sessions[index];
        let time = now()?;
        self.store.record_launch_failure(&s.row.id, &reason, time)?;
        s.row.state = Lifecycle::Exited.as_str().into();
        s.row.last_active_at = time;
        s.row.last_error = Some(reason);
        s.row.spawn_uncertain = false;
        s.row.reset_vendor_on_spawn = false;
        self.subcalls.request_scan();
        self.push.pending = true;
        Ok(())
    }

    pub(super) fn mark_spawned(&mut self, index: usize, pid: i32) -> Result<(), Error> {
        let pid_unsigned = u32::try_from(pid)
            .ok()
            .filter(|&pid| pid > 1)
            .ok_or(Error::Invalid)?;
        let s = &mut self.sessions[index];
        let same_pid = s.row.pid == Some(pid_unsigned);
        let existing = same_pid
            && !s.row.spawn_uncertain
            && !s.row.reset_vendor_on_spawn
            && !s.ended()
            && s.row.state != Lifecycle::Dormant.as_str();
        if existing && s.row.pid_started_at.is_some() && s.row.state != "Live" {
            return Ok(());
        }
        let started = observe::start_time(pid).ok().flatten();
        if existing && s.row.state != "Live" {
            if s.row.pid_started_at != started {
                self.store
                    .update_process_fingerprint(&s.row.id, Some(pid_unsigned), started)?;
                s.row.pid_started_at = started;
                self.push.pending = true;
            }
            return Ok(());
        }
        let state = Lifecycle::initial(&s.row.agent_kind);
        let time = if Lifecycle::from_row(&s.row) == state {
            s.row.last_active_at
        } else {
            now()?
        };
        if s.row.reset_vendor_on_spawn {
            self.save_transcript(index, Instant::now())?;
        }
        let s = &mut self.sessions[index];
        let retired =
            self.store
                .record_spawn(&s.row.id, state.as_str(), time, pid_unsigned, started)?;
        if let Some(retired) = retired {
            s.row.retired_usage = retired;
            s.transcripts.retire_for_spawn();
            s.row.cost_usd = None;
            s.row.observed_effort = None;
            s.row.tap_observed_at = None;
            s.row.tap_model = None;
            s.row.tap_model_at_ms = None;
            s.row.vendor_session_id = None;
            s.row.transcript_path = None;
            s.title_scan = agents::TitleScan::default();
            s.row.reset_vendor_on_spawn = false;
        }
        s.exit_screen_empty = false;
        s.remaining_processes = false;
        s.workers = None;
        s.terminal_sid = Some(pid);
        s.check_exit_screen = false;
        s.row.state = state.as_str().into();
        s.row.last_active_at = time;
        s.row.pid = Some(pid_unsigned);
        s.row.pid_started_at = started;
        s.row.last_exit_code = None;
        s.row.last_exit_signal = None;
        s.row.last_error = None;
        s.row.spawn_uncertain = false;
        s.agy_auth_grace = Session::saved_auth_grace(&s.row);
        if retired.is_some() {
            self.transcript_binding_changed(index, Instant::now());
        }
        if state == Lifecycle::Ready {
            self.subcalls.request_scan();
        }
        self.push.pending = true;
        Ok(())
    }

    fn close_session(&mut self, uuid: Uuid) -> Result<(), Error> {
        if self.cancel_directory_checks(
            |check| matches!(check.action, DirectoryAction::Create(target, ..) if target == uuid),
            || Error::NotFound,
        ) || self.launch_review.take_if(|(_, action)| {
            matches!(action, ReviewedLaunch::Create { uuid: target, .. } if *target == uuid)
        }).is_some() {
            return Ok(());
        }
        if self.closing.finishing(uuid) {
            return Err(Error::Invalid);
        }
        let index = self.index(uuid)?;
        let s = &mut self.sessions[index];
        let dormant = s.lifecycle() == Lifecycle::Dormant && !self.inventory.incompatible;
        if !s.row.closing
            && !s.uuid_released
            && !dormant
            && !self.inventory.known
            && s.remote.is_none()
            && !s.row.spawn_uncertain
        {
            return Err(Error::Runtime(if self.inventory.incompatible {
                RuntimeError::DaemonIncompatible
            } else {
                RuntimeError::System
            }));
        }
        if !s.row.closing {
            self.store.set_session_closing(&s.row.id, true)?;
            s.row.closing = true;
            s.pending_auth = None;
            self.push.pending = true;
        }
        // Reclaim the exit subscription if another client displaced our attachment.
        if s.displaced && s.remote.is_some() {
            if let Some(id) = s.core_id.take() {
                let _ = self.runtime.release(id);
            }
            s.displaced = false;
        }
        let result = self.close_or_attach(index);
        let archive = self.try_archive_closed(index);
        result.and(archive)
    }
}

pub(super) fn insert_session(
    store: &mut store::Store,
    uuid: Uuid,
    project_id: i64,
    cwd: &Path,
    launch: store::SessionLaunch<'_>,
    lifecycle: Lifecycle,
    fingerprint: Option<(u32, i64)>,
) -> Result<store::Session, Error> {
    let time = now()?;
    Ok(store.insert_session_with_fingerprint(
        &store::NewSession {
            id: uuid_text(&uuid),
            project_id,
            cwd: db_path(cwd)?,
            launch,
            status: store::SessionStatus {
                state: lifecycle.as_str(),
                unread: false,
                last_active_at: time,
            },
            created_at: time,
        },
        fingerprint,
    )?)
}

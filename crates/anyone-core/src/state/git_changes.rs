use super::*;
use std::{collections::BTreeMap, time::Duration};

mod reading;

const COOLDOWN: Duration = Duration::from_secs(3);
const RUNNING_INTERVAL: Duration = Duration::from_secs(30);
const MAX_WORKERS: usize = 2;

#[derive(Default)]
struct ProjectChanges {
    // One retained checkout per project. Switching folders retires the
    // previous cache and its waiters but never resets the repository cooldown.
    cwd: Option<String>,
    revision: u64,
    last_started: Option<Instant>,
    pending: Option<Instant>,
    waiting: Vec<CommandId>,
    running_waiters: Vec<CommandId>,
    report: Report,
    logged_failure: bool,
}

#[derive(Default, PartialEq)]
enum Report {
    #[default]
    Unknown,
    NotRepository,
    Failed,
    Ready(Box<git::GitSummary>),
}

#[derive(Default)]
pub(super) struct Changes {
    reading: reading::Previews,
    projects: BTreeMap<i64, ProjectChanges>,
    workers: BTreeMap<i64, Worker>,
    running_due: BTreeMap<i64, Instant>,
    preferred: Option<i64>,
    serial: u64,
}

#[derive(Default)]
struct Worker {
    thread: Option<JoinHandle<()>>,
    removed: bool,
}

pub(super) fn round_ended(previous: Lifecycle, next: Lifecycle) -> bool {
    previous == Lifecycle::Running
        && matches!(
            next,
            Lifecycle::Ready | Lifecycle::WaitingInput(_) | Lifecycle::Error
        )
}

impl Changes {
    fn select(&mut self, id: i64, cwd: &str) -> Vec<CommandId> {
        self.preferred = Some(id);
        let project = self.projects.entry(id).or_default();
        if project.cwd.as_deref() == Some(cwd) {
            return Vec::new();
        }
        project.cwd = Some(cwd.to_owned());
        project.report = Report::Unknown;
        project.revision = 0;
        project.pending = None;
        project.logged_failure = false;
        if let Some(worker) = self.workers.get_mut(&id) {
            worker.removed = true;
        }
        let mut retired = std::mem::take(&mut project.waiting);
        retired.append(&mut project.running_waiters);
        retired
    }

    pub(super) fn directory(&self, id: i64) -> Option<&str> {
        self.projects.get(&id)?.cwd.as_deref()
    }

    pub(super) fn refreshing(&self, id: i64) -> bool {
        self.projects.get(&id).is_some_and(|p| p.pending.is_some())
            || self.workers.get(&id).is_some_and(|w| !w.removed)
    }

    pub(super) fn revision(&self, id: i64) -> u64 {
        self.projects.get(&id).map_or(0, |p| p.revision)
    }

    pub(super) fn request(&mut self, id: i64, reply: Option<CommandId>, now: Instant) {
        let project = self.projects.entry(id).or_default();
        if project.pending.is_none() && matches!(&project.report, Report::Ready(s) if !s.current())
        {
            project.report = Report::Unknown;
            project.revision = 0;
        }
        project.pending.get_or_insert_with(|| {
            project
                .last_started
                .map_or(now, |last| now.max(last + COOLDOWN))
        });
        project.waiting.extend(reply);
    }

    pub(super) fn sync_running(&mut self, ids: impl Iterator<Item = i64>, now: Instant) {
        let mut previous = std::mem::take(&mut self.running_due);
        for id in ids {
            self.running_due
                .entry(id)
                .or_insert_with(|| previous.remove(&id).unwrap_or(now + RUNNING_INTERVAL));
        }
    }

    fn tick_running(&mut self, now: Instant) {
        let mut due_projects = Vec::new();
        for (&id, due) in &mut self.running_due {
            if *due <= now {
                *due = now + RUNNING_INTERVAL;
                due_projects.push(id);
            }
        }
        for id in due_projects {
            self.request(id, None, now);
        }
    }

    pub(super) fn has_slot(&self, identity_running: bool) -> bool {
        self.workers.len() + usize::from(identity_running) + usize::from(self.reading.busy())
            < MAX_WORKERS
    }

    fn next_pending(&self) -> Option<(Instant, i64)> {
        self.projects
            .iter()
            .filter_map(|(&id, project)| {
                project
                    .pending
                    .filter(|_| !self.workers.contains_key(&id))
                    .map(|due| (due, id))
            })
            .min()
    }

    pub(super) fn deadline(&self, identity_running: bool) -> Option<Instant> {
        let pending = self
            .has_slot(identity_running)
            .then(|| self.next_pending())
            .flatten();
        self.running_due
            .values()
            .copied()
            .chain(pending.map(|(due, _)| due))
            .min()
    }

    fn begin(&mut self, now: Instant, identity_running: bool) -> Option<i64> {
        if !self.has_slot(identity_running) {
            return None;
        }
        let id = self
            .projects
            .iter()
            .filter_map(|(&id, project)| {
                project
                    .pending
                    .filter(|&due| due <= now && !self.workers.contains_key(&id))
                    .map(|due| {
                        (
                            project.waiting.is_empty(),
                            self.preferred != Some(id),
                            due,
                            id,
                        )
                    })
            })
            .min()?
            .3;
        let project = self.projects.get_mut(&id).unwrap();
        project.pending = None;
        project.last_started = Some(now);
        project.running_waiters = std::mem::take(&mut project.waiting);
        self.workers.insert(id, Worker::default());
        Some(id)
    }

    fn finish(
        &mut self,
        id: i64,
        result: std::io::Result<Option<git::GitSummary>>,
    ) -> (bool, Vec<CommandId>) {
        let Some(worker) = self.workers.remove(&id) else {
            return (false, Vec::new());
        };
        if let Some(thread) = worker.thread {
            let _ = thread.join();
        }
        // SQLite can reuse the removed project's ID while its worker is exiting.
        if worker.removed {
            return (false, Vec::new());
        }
        let Some(project) = self.projects.get_mut(&id) else {
            return (false, Vec::new());
        };
        let report = match result.and_then(|summary| {
            if summary.as_ref().is_some_and(|s| {
                !s.current()
                    || project
                        .cwd
                        .as_deref()
                        .is_some_and(|cwd| s.cwd().as_os_str() != cwd)
            }) {
                Err(std::io::ErrorKind::InvalidData.into())
            } else {
                Ok(summary)
            }
        }) {
            Ok(summary) => {
                project.logged_failure = false;
                summary.map_or(Report::NotRepository, |s| Report::Ready(Box::new(s)))
            }
            Err(error) => {
                if !project.logged_failure {
                    crate::diag::report(
                        crate::diag::Stage::Git,
                        &error.kind(),
                        error.raw_os_error(),
                    );
                    project.logged_failure = true;
                }
                Report::Failed
            }
        };
        let changed = project.report != report;
        if changed {
            self.serial += 1;
            project.revision = self.serial;
        }
        project.report = report;
        (changed, std::mem::take(&mut project.running_waiters))
    }

    fn report(&self, id: i64) -> Option<&Report> {
        self.projects.get(&id).map(|project| &project.report)
    }

    fn summary(&self, id: i64) -> Option<&git::GitSummary> {
        match self.report(id) {
            Some(Report::Ready(summary)) => Some(summary),
            _ => None,
        }
    }

    pub(super) fn snapshot(&self, id: i64) -> ProjectGitSnapshot {
        match self.report(id) {
            Some(Report::Ready(summary)) => ProjectGitSnapshot::Ready {
                worktree: summary
                    .worktree()
                    .to_str()
                    .expect("checked UTF-8 root")
                    .to_owned(),
                branch: summary.branch.clone(),
                changed_files: summary.changed_files,
                lines_added: summary.lines_added,
                lines_removed: summary.lines_removed,
            },
            Some(Report::NotRepository) => ProjectGitSnapshot::NotRepository,
            Some(Report::Failed) => ProjectGitSnapshot::Failed,
            _ => ProjectGitSnapshot::Unknown,
        }
    }

    pub(super) fn remove(&mut self, id: i64) -> impl Iterator<Item = CommandId> + use<> {
        self.reading.forget(id);
        self.preferred.take_if(|preferred| *preferred == id);
        self.running_due.remove(&id);
        if let Some(worker) = self.workers.get_mut(&id) {
            worker.removed = true;
        }
        self.projects
            .remove(&id)
            .into_iter()
            .flat_map(|project| project.waiting.into_iter().chain(project.running_waiters))
    }
}

impl Drop for Changes {
    fn drop(&mut self) {
        for thread in std::mem::take(&mut self.workers)
            .into_values()
            .filter_map(|worker| worker.thread)
        {
            let _ = thread.join();
        }
    }
}

impl State {
    pub(super) fn select_git_directory(&mut self, project: i64, cwd: &str) {
        for request in self.git_changes.select(project, cwd) {
            self.complete(request, Err(Error::DirectoryUnverified));
        }
    }

    pub(super) fn check_change(
        &self,
        project: i64,
        revision: u64,
        path: &std::path::Path,
    ) -> Result<Outcome, Error> {
        if self.git_changes.revision(project) == revision
            && self
                .git_changes
                .summary(project)
                .is_some_and(|s| s.can_open(path))
        {
            Ok(Outcome::Done)
        } else {
            Err(Error::DirectoryUnverified)
        }
    }

    pub(super) fn list_changes(&mut self, request: CommandId, project: i64, cached_only: bool) {
        if !self.projects.iter().any(|item| item.id == project) {
            self.complete(request, Err(Error::NotFound));
        } else if cached_only {
            self.reply_changes(request, project);
        } else {
            self.git_changes
                .request(project, Some(request), Instant::now());
            self.push.pending = true;
        }
    }

    fn reply_changes(&self, request: CommandId, project: i64) {
        (self.events)(Event::Changes {
            request,
            project,
            revision: self.git_changes.revision(project),
            summary: self.git_changes.summary(project).filter(|s| s.current()),
        });
    }

    pub(super) fn tick_git_changes(&mut self, now: Instant) {
        self.start_preview();
        if self.git_changes.running_due.values().any(|&due| due <= now) {
            self.git_changes.sync_running(
                self.sessions
                    .iter()
                    .filter(|s| s.lifecycle() == Lifecycle::Running)
                    .map(|s| s.row.project_id),
                now,
            );
            self.git_changes.tick_running(now);
        }
        while let Some(id) = self.git_changes.begin(now, self.git_thread.is_some()) {
            let project = self
                .projects
                .iter()
                .find(|project| project.id == id)
                .expect("project removal cancels queued Git work");
            let Some(common) = project.fields.git_common_dir.as_deref() else {
                self.changes_collected(id, Ok(None));
                continue;
            };
            let common = PathBuf::from(common);
            let path = PathBuf::from(
                self.git_changes
                    .directory(id)
                    .unwrap_or(&project.fields.root_path),
            );
            let home = self.home.clone();
            let mailbox = Arc::clone(&self.mailbox);
            let worker = thread::Builder::new()
                .name("anyone-git-summary".into())
                .spawn(move || {
                    let result = io::utility_qos().and_then(|()| {
                        git::collect_worktree(
                            &path,
                            Some(&common),
                            &env::launch_environment(&home, ""),
                        )
                    });
                    let _ = mailbox.send(Message::ChangesCollected(id, result));
                });
            match worker {
                Ok(worker) => self.git_changes.workers.get_mut(&id).unwrap().thread = Some(worker),
                Err(error) => self.changes_collected(id, Err(error)),
            }
        }
    }

    pub(super) fn changes_collected(
        &mut self,
        id: i64,
        result: std::io::Result<Option<git::GitSummary>>,
    ) {
        let (changed, replies) = self.git_changes.finish(id, result);
        // The same summary after a refresh still clears the progress label.
        self.push.pending |= changed || !self.git_changes.refreshing(id);
        for request in replies {
            self.reply_changes(request, id);
        }
        // A discovery job may have been waiting for a slot shared with summaries.
        self.start_git();
    }
}

#[cfg(test)]
mod tests;

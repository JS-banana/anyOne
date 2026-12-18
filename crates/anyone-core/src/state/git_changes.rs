use super::*;
use std::{collections::BTreeMap, time::Duration};

const COOLDOWN: Duration = Duration::from_secs(3);
const RUNNING_INTERVAL: Duration = Duration::from_secs(30);
const MAX_WORKERS: usize = 2;

#[derive(Default)]
struct ProjectChanges {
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
    Ready(git::GitSummary),
}

#[derive(Default)]
pub(super) struct Changes {
    projects: BTreeMap<i64, ProjectChanges>,
    workers: BTreeMap<i64, Worker>,
    running_due: BTreeMap<i64, Instant>,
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
    pub(super) fn request(&mut self, id: i64, reply: Option<CommandId>, now: Instant) {
        let project = self.projects.entry(id).or_default();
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
        self.workers.len() + usize::from(identity_running) < MAX_WORKERS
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
        let (due, id) = self.next_pending()?;
        if due > now {
            return None;
        }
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
        let report = match result {
            Ok(summary) => {
                project.logged_failure = false;
                summary.map_or(Report::NotRepository, Report::Ready)
            }
            Err(error) => {
                if !project.logged_failure {
                    crate::diag::report(
                        crate::diag::Stage::Git,
                        &format_args!("summary for project {id}: {}", error.kind()),
                        error.raw_os_error(),
                    );
                    project.logged_failure = true;
                }
                Report::Unknown
            }
        };
        let changed = project.report != report;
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
                branch: summary.branch.clone(),
                changed_files: summary.changed_files,
                lines_added: summary.lines_added,
                lines_removed: summary.lines_removed,
            },
            Some(Report::NotRepository) => ProjectGitSnapshot::NotRepository,
            _ => ProjectGitSnapshot::Unknown,
        }
    }

    pub(super) fn remove(&mut self, id: i64) -> impl Iterator<Item = CommandId> + use<> {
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
    pub(super) fn list_changes(&mut self, request: CommandId, project: i64, cached_only: bool) {
        if !self.projects.iter().any(|item| item.id == project) {
            self.complete(request, Err(Error::NotFound));
        } else if cached_only {
            self.reply_changes(request, project);
        } else {
            self.git_changes
                .request(project, Some(request), Instant::now());
        }
    }

    fn reply_changes(&self, request: CommandId, project: i64) {
        (self.events)(Event::Changes {
            request,
            project,
            summary: self.git_changes.summary(project),
        });
    }

    pub(super) fn tick_git_changes(&mut self, now: Instant) {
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
            let path = PathBuf::from(&project.fields.root_path);
            let home = self.home.clone();
            let mailbox = Arc::clone(&self.mailbox);
            let worker = thread::Builder::new()
                .name("anyone-git-summary".into())
                .spawn(move || {
                    let result = io::utility_qos().and_then(|()| {
                        git::collect_changes(&path, &env::launch_environment(&home, ""))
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
        self.push.pending |= changed;
        for request in replies {
            self.reply_changes(request, id);
        }
        // A discovery job may have been waiting for a slot shared with summaries.
        self.start_git();
    }
}

#[cfg(test)]
mod tests;

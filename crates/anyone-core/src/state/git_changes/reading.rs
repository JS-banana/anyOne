//! One visible document per window. Share the existing Git worker budget.
//! Keep a bounded set of identities for return points, never file contents.
use super::*;
use crate::git::preview::{Document, Mode, Problem, Request};

struct Job {
    command: CommandId,
    project: i64,
    revision: u64,
    mode: Mode,
    source: Request,
}

#[derive(Default)]
pub(super) struct Previews {
    active: Option<(Job, JoinHandle<()>)>,
    queued: Option<Job>,
    // Only metadata from successful callbacks can attest a return visit.
    recent: VecDeque<(CommandId, i64, Request)>,
}

impl Previews {
    pub(super) fn busy(&self) -> bool {
        self.active.is_some()
    }

    pub(super) fn forget(&mut self, project: i64) {
        self.recent.retain(|(_, owner, _)| *owner != project);
    }

    fn matches(&self, previous: CommandId, job: &Job) -> bool {
        previous == 0
            || self.recent.iter().any(|(command, project, source)| {
                *command == previous && *project == job.project && source == &job.source
            })
    }

    fn remember(&mut self, job: Job) {
        const RECENT: usize = 16;
        if self.recent.len() == RECENT {
            self.recent.pop_front();
        }
        self.recent
            .push_back((job.command, job.project, job.source));
    }
}

impl Drop for Previews {
    fn drop(&mut self) {
        if let Some((_, thread)) = self.active.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
#[test]
fn the_reader_shares_git_slots_and_retires_queued_and_late_bodies() {
    use crate::test_support::Embedded;
    use std::sync::mpsc;
    let daemon = Embedded::new();
    let home = daemon.home.path().canonicalize().unwrap();
    let repo = home.join("fixture");
    std::fs::create_dir(&repo).unwrap();
    assert!(
        std::process::Command::new("/usr/bin/git")
            .env_clear()
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .args(["init", "-q", "--template=", "-b", "topic"])
            .arg(&repo)
            .status()
            .unwrap()
            .success()
    );
    std::fs::write(repo.join("notes"), "source").unwrap();
    let environment = vec![
        ("PATH".into(), "/usr/bin:/bin".into()),
        ("HOME".into(), home.clone().into()),
    ];
    let summary = git::collect_changes(&repo, &environment).unwrap().unwrap();
    let (mut store, _) = store::Store::open_at(&home).unwrap();
    let model = store.load().unwrap();
    let (send, receive) = mpsc::channel();
    let mut state = State::new(
        store,
        model,
        Arc::new(daemon.runtime(Box::new(|_, _| {}))),
        Arc::default(),
        home,
        Arc::new(move |event| {
            if let Event::FilePreview { request, result } = event {
                send.send((request, result.err())).unwrap();
            }
        }),
    );
    state.git_changes.projects.insert(
        1,
        ProjectChanges {
            revision: 9,
            report: Report::Ready(Box::new(summary)),
            ..Default::default()
        },
    );
    let queue = |state: &mut State, id| {
        state.queue_preview(id, 1, 9, std::path::Path::new("notes"), Mode::Source, 0)
    };
    queue(&mut state, 10);
    queue(&mut state, 11);
    assert_eq!(receive.try_recv().unwrap(), (10, Some(Problem::Changed)));
    // Use a finished thread whose reply is deliberately delivered out of order.
    let job = state.git_changes.reading.queued.take().unwrap();
    state.git_changes.reading.active = Some((job, std::thread::spawn(|| {})));
    assert!(!state.git_changes.has_slot(true));
    assert!(state.git_changes.has_slot(false));
    state.preview_finished(10, Err(Problem::Missing));
    assert!(state.git_changes.reading.busy());
    queue(&mut state, 12);
    state.preview_finished(11, Ok(Document::new(Mode::Source, None, None, false)));
    assert_eq!(receive.try_recv().unwrap(), (11, Some(Problem::Changed)));
    assert!(state.git_changes.reading.recent.is_empty());
    state.git_changes.select(1, "/different");
    state.start_preview();
    assert_eq!(receive.try_recv().unwrap(), (12, Some(Problem::Changed)));
    assert!(receive.try_recv().is_err());
    assert!(state.git_changes.has_slot(true));
    assert_eq!(state.git_changes.deadline(false), None);
}

impl State {
    pub(in crate::state) fn queue_preview(
        &mut self,
        command: CommandId,
        project: i64,
        revision: u64,
        path: &std::path::Path,
        mode: Mode,
        previous: CommandId,
    ) {
        let result = self
            .git_changes
            .summary(project)
            .filter(|_| revision != 0 && self.git_changes.revision(project) == revision)
            .ok_or(Problem::Changed)
            .and_then(|summary| summary.preview_request(path));
        let source = match result {
            Ok(source) => source,
            Err(reason) => return self.preview_error(command, reason),
        };
        let job = Job {
            command,
            project,
            revision,
            mode,
            source,
        };
        if !self.git_changes.reading.matches(previous, &job) {
            self.preview_error(command, Problem::Changed);
            return;
        }
        if let Some(old) = self.git_changes.reading.queued.replace(job) {
            self.preview_error(old.command, Problem::Changed);
        }
    }

    fn preview_error(&self, request: CommandId, reason: Problem) {
        (self.events)(Event::FilePreview {
            request,
            result: Err(reason),
        });
    }

    pub(super) fn start_preview(&mut self) {
        if self.git_changes.reading.busy() || !self.git_changes.has_slot(self.git_thread.is_some())
        {
            return;
        }
        let Some(job) = self.git_changes.reading.queued.take() else {
            return;
        };
        let request = job.command;
        if self.git_changes.revision(job.project) != job.revision {
            return self.preview_error(request, Problem::Changed);
        }
        let home = self.home.clone();
        let mailbox = Arc::clone(&self.mailbox);
        let source = job.source.clone();
        let mode = job.mode;
        let spawned = thread::Builder::new()
            .name("anyone-git-preview".into())
            .spawn(move || {
                let result = io::utility_qos()
                    .map_err(|_| Problem::Unavailable)
                    .and_then(|()| source.read(mode, &env::launch_environment(&home, "")));
                let _ = mailbox.send(Message::FileRead(request, result));
            });
        match spawned {
            Ok(thread) => self.git_changes.reading.active = Some((job, thread)),
            Err(_) => self.preview_error(request, Problem::Unavailable),
        }
    }

    pub(in crate::state) fn preview_finished(
        &mut self,
        request: CommandId,
        result: Result<Document, Problem>,
    ) {
        let Some((job, thread)) = self
            .git_changes
            .reading
            .active
            .take_if(|(job, _)| job.command == request)
        else {
            return;
        };
        let _ = thread.join();
        if self.git_changes.reading.queued.is_some()
            || self.git_changes.revision(job.project) != job.revision
            || self.git_changes.summary(job.project).is_none()
        {
            self.preview_error(request, Problem::Changed);
        } else {
            match result {
                Ok(doc) => {
                    self.git_changes.reading.remember(job);
                    (self.events)(Event::FilePreview {
                        request,
                        result: Ok(&doc),
                    });
                }
                Err(reason) => self.preview_error(request, reason),
            }
        }
        self.start_git();
    }
}

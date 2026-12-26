use super::{
    model::{Session, uuid_text},
    *,
};
use crate::agents::{self, LaunchError, NewReason, RecoveryMode, lines::Position};
use std::cmp::Reverse;

const PROJECT_LIMIT: usize = 50;

#[derive(Clone, Debug)]
pub struct ArchivedSession {
    pub uuid: Uuid,
    pub project_id: i64,
    pub project_name: String,
    pub agent_kind: String,
    pub title: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub created_at: i64,
    pub archived_at: i64,
    pub cwd: String,
    pub recovery: RecoveryPlan,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RecoveryPlan {
    Resume,
    Fresh,
    Shell,
    ChoosePreset,
    DirectoryUnavailable,
    DataDirectoryChanged,
    PermissionDenied,
    Unverified,
}

impl From<Result<RecoveryMode, LaunchError>> for RecoveryPlan {
    fn from(result: Result<RecoveryMode, LaunchError>) -> Self {
        match result {
            Ok(RecoveryMode::Resume) => Self::Resume,
            Ok(RecoveryMode::New(NewReason::Shell)) => Self::Shell,
            Ok(RecoveryMode::New(_)) => Self::Fresh,
            Err(LaunchError::UnknownLaunch) => Self::ChoosePreset,
            Err(LaunchError::CwdUnavailable) => Self::DirectoryUnavailable,
            Err(LaunchError::TranscriptDirectoryConflict) => Self::DataDirectoryChanged,
            Err(LaunchError::TranscriptAccess(std::io::ErrorKind::PermissionDenied)) => {
                Self::PermissionDenied
            }
            Err(_) => Self::Unverified,
        }
    }
}

pub(super) enum Query {
    History(Option<i64>, String),
    Ended(Uuid, i64),
    Reopen(Uuid, i64, u64),
    Commit(Uuid, i64),
}

pub(super) enum Report {
    History(Vec<ArchivedSession>),
    Ended(Uuid, i64, RecoveryPlan),
    Reopen(Uuid, i64, u64, Result<RecoveryMode, LaunchError>),
    Commit(Result<RecoveryMode, LaunchError>),
}

struct Record {
    uuid: Uuid,
    row: store::Session,
    project_name: String,
    position: Option<Position>,
}

#[derive(Default)]
pub(super) struct Inspections {
    worker: Option<JoinHandle<()>>,
    pending: VecDeque<(CommandId, Query)>,
}

impl Drop for Inspections {
    fn drop(&mut self) {
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl State {
    fn archive_record(&self, uuid: Uuid) -> Result<store::Session, Error> {
        self.store
            .archived_session(uuid_text(&uuid))
            .map_err(|error| match error {
                store::Error::NotFound => Error::NotFound,
                other => other.into(),
            })
    }

    pub(super) fn check_archive(
        &mut self,
        request: CommandId,
        target: Option<Uuid>,
    ) -> Result<(), Error> {
        let (uuid, archived) = if let Some(uuid) = target {
            if self.index(uuid).is_ok() {
                self.complete(request, Ok(Outcome::Session(uuid)));
                return Ok(());
            }
            let row = self.archive_record(uuid)?;
            (uuid, row.archived_at.ok_or(Error::NotFound)?)
        } else {
            let (id, archived) = self.store.latest_archived(None)?.ok_or(Error::NotFound)?;
            (stored_uuid(&id)?, archived)
        };
        self.inspect(
            request,
            Query::Reopen(uuid, archived, self.history_revision),
        );
        Ok(())
    }

    pub(super) fn inspect(&mut self, request: CommandId, query: Query) {
        // A search and an end page can be open in quick succession. Keep
        // only the latest waiting request of each kind, plus one active read.
        if matches!(query, Query::History(..) | Query::Ended(..))
            && let Some(i) = self.inspections.pending.iter().position(|(_, queued)| {
                std::mem::discriminant(queued) == std::mem::discriminant(&query)
            })
            && let Some((old, _)) = self.inspections.pending.remove(i)
        {
            self.complete(old, Err(Error::Invalid));
        }
        if matches!(query, Query::Commit(..)) {
            self.inspections.pending.push_front((request, query));
        } else {
            self.inspections.pending.push_back((request, query));
        }
        self.start_inspection();
    }

    fn start_inspection(&mut self) {
        while self.inspections.worker.is_none()
            && let Some((request, query)) = self.inspections.pending.pop_front()
        {
            let committing = matches!(query, Query::Commit(..));
            let result = self.inspection_records(&query).and_then(|rows| {
                let variables = self.hydrated.as_ref().map_or_else(
                    || env::launch_environment(&self.home, ""),
                    |hydrated| hydrated.for_session(""),
                );
                let mailbox = self.mailbox.clone();
                Ok(thread::Builder::new()
                    .name("anyone-history".into())
                    .spawn(move || {
                        let _ = io::utility_qos();
                        let mut transcripts = agents::TranscriptLookup::default();
                        let mut sessions = Vec::with_capacity(rows.len());
                        for Record {
                            uuid,
                            row,
                            project_name,
                            position,
                        } in rows
                        {
                            if mailbox.is_stopped() {
                                return;
                            }
                            let checked = agents::inspect_recovery(
                                &row,
                                variables.clone(),
                                &mut transcripts,
                                position,
                            );
                            let report = match query {
                                Query::Ended(_, run) => {
                                    Some(Report::Ended(uuid, run, checked.into()))
                                }
                                Query::Commit(..) => Some(Report::Commit(checked)),
                                Query::Reopen(_, archived, revision) => {
                                    Some(Report::Reopen(uuid, archived, revision, checked))
                                }
                                Query::History(..) => None,
                            };
                            if let Some(report) = report {
                                let _ = mailbox.send(Message::Inspected(request, report));
                                return;
                            }
                            sessions.push(ArchivedSession {
                                uuid,
                                project_id: row.project_id,
                                project_name,
                                cwd: row.cwd,
                                agent_kind: row.agent_kind,
                                title: row.title,
                                model: row.launch.model,
                                effort: row.launch.effort,
                                created_at: row.created_at,
                                archived_at: row.archived_at.expect("history rows are archived"),
                                recovery: checked.into(),
                            });
                        }
                        let _ =
                            mailbox.send(Message::Inspected(request, Report::History(sessions)));
                    })?)
            });
            match result {
                Ok(worker) => self.inspections.worker = Some(worker),
                Err(error) if committing => self.finish_checked(request, Err(error)),
                Err(error) => self.complete(request, Err(error)),
            }
        }
    }

    pub(super) fn inspected(&mut self, request: CommandId, report: Report) {
        if let Some(worker) = self.inspections.worker.take() {
            let _ = worker.join();
        }
        match report {
            Report::History(sessions) => (self.events)(Event::History {
                request,
                sessions: &sessions,
            }),
            Report::Commit(result) => {
                self.finish_checked(request, result.map(|_| ()).map_err(Error::Launch))
            }
            Report::Reopen(uuid, archived, revision, result) => {
                let result = result.map_err(Error::Launch).and_then(|_| {
                    if revision != self.history_revision
                        || self.index(uuid).is_ok()
                        || self.archive_record(uuid)?.archived_at != Some(archived)
                    {
                        return Err(Error::Invalid);
                    }
                    self.restore_archive(uuid)?;
                    self.push_snapshot();
                    Ok(Outcome::Session(uuid))
                });
                self.complete(request, result);
            }
            Report::Ended(uuid, run, plan) => {
                let result = self.index(uuid).and_then(|index| {
                    let current = &self.sessions[index];
                    if current.finished_run() != Some(run) || current.displaced {
                        return Err(Error::Invalid);
                    }
                    Ok(Outcome::Recovery(plan))
                });
                self.complete(request, result);
            }
        }
        self.start_inspection();
    }

    fn inspection_records(&self, query: &Query) -> Result<Vec<Record>, Error> {
        match query {
            Query::Reopen(uuid, archived, revision) => {
                let row = self.archive_record(*uuid)?;
                if *revision != self.history_revision || row.archived_at != Some(*archived) {
                    return Err(Error::Invalid);
                }
                if let (Some(pid), Some(start)) = (row.pid, row.pid_started_at)
                    && crate::observe::start_time(pid as i32)
                        .map_err(|_| Error::OldProcessUnavailable)?
                        == Some(start)
                {
                    return Err(Error::OldProcessRunning);
                }
                Ok(vec![Record {
                    uuid: *uuid,
                    position: self.store.primary_checkpoint(&row)?,
                    row,
                    project_name: String::new(),
                }])
            }
            Query::Ended(uuid, run) | Query::Commit(uuid, run) => {
                let s = &self.sessions[self.index(*uuid)?];
                if s.finished_run() != Some(*run) || s.displaced {
                    return Err(Error::Invalid);
                }
                Ok(vec![Record {
                    uuid: *uuid,
                    row: s.row.clone(),
                    project_name: String::new(),
                    position: self.store.primary_checkpoint(&s.row)?,
                }])
            }
            Query::History(project, filter) => self.history_rows(*project, filter),
        }
    }

    fn history_rows(
        &self,
        preferred_project: Option<i64>,
        filter: &str,
    ) -> Result<Vec<Record>, Error> {
        let mut groups = Vec::new();
        let query = filter.to_lowercase();
        for project in &self.projects {
            let filter = if !query.is_empty() && project.fields.name.to_lowercase().contains(&query)
            {
                ""
            } else {
                &query
            };
            let rows = self
                .store
                .archived_sessions(project.id, filter, 0, PROJECT_LIMIT)?;
            let Some(first) = rows.first() else { continue };
            let latest = if filter.is_empty() {
                first.archived_at.unwrap_or_default()
            } else {
                self.store
                    .latest_archived(Some(project.id))?
                    .map_or(0, |(_, time)| time)
            };
            groups.push((project, latest, rows));
        }
        groups.sort_by_key(|(project, latest, _)| {
            (
                Some(project.id) != preferred_project,
                Reverse(*latest),
                project.id,
            )
        });
        let mut sessions = Vec::new();
        for (project, _, rows) in groups {
            for row in rows {
                sessions.push(Record {
                    uuid: stored_uuid(&row.id)?,
                    project_name: project.fields.name.clone(),
                    position: self.store.primary_checkpoint(&row)?,
                    row,
                });
            }
        }
        Ok(sessions)
    }

    pub(super) fn restore_archive(&mut self, uuid: Uuid) -> Result<(), Error> {
        let reopened =
            self.store
                .reopen_session(uuid_text(&uuid))
                .map_err(|error| match error {
                    store::Error::NotFound => Error::NotFound,
                    error => error.into(),
                })?;
        self.restore_reopened(uuid, reopened);
        Ok(())
    }

    pub(super) fn restore_reopened(&mut self, uuid: Uuid, reopened: store::ReopenedSession) {
        let mut session = Session::new(uuid, reopened.row);
        session
            .transcripts
            .restore(&session.row, reopened.transcripts);
        self.insert_ordered_session(session);
        self.refresh_history();
    }

    pub(super) fn refresh_history(&mut self) {
        self.history_revision = self.history_revision.wrapping_add(1);
        match self.store.latest_archived(None) {
            Ok(latest) => self.has_archived_sessions = latest.is_some(),
            Err(error) => (self.events)(Event::Warning(error.into())),
        }
    }
}

fn stored_uuid(id: &str) -> Result<Uuid, Error> {
    id.as_bytes()
        .try_into()
        .ok()
        .and_then(Uuid::new)
        .ok_or_else(|| store::Error::InvalidData.into())
}

use super::{
    model::{Session, uuid_text},
    *,
};
use crate::agents;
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
    pub starts_new_conversation: bool,
    pub adopted: bool,
}

impl State {
    pub(super) fn list_history(
        &self,
        preferred_project: Option<i64>,
        filter: &str,
    ) -> Result<Vec<ArchivedSession>, Error> {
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
        let mut transcripts = agents::TranscriptLookup::default();
        let variables = self.hydrated.as_ref().map_or_else(
            || env::launch_environment(&self.home, ""),
            |hydrated| hydrated.for_session(""),
        );
        for (project, _, rows) in groups {
            for row in rows {
                let uuid = stored_uuid(&row.id)?;
                let starts_new_conversation =
                    agents::starts_new_conversation(&row, variables.clone(), &mut transcripts);
                sessions.push(ArchivedSession {
                    uuid,
                    project_id: project.id,
                    project_name: project.fields.name.clone(),
                    agent_kind: row.agent_kind,
                    title: row.title,
                    model: row.launch.model,
                    effort: row.launch.effort,
                    created_at: row.created_at,
                    archived_at: row.archived_at.ok_or(store::Error::InvalidData)?,
                    starts_new_conversation,
                    adopted: row.adopted,
                });
            }
        }
        Ok(sessions)
    }

    pub(super) fn reopen_session(&mut self, uuid: Option<Uuid>) -> Result<Uuid, Error> {
        let uuid = match uuid {
            Some(uuid) => uuid,
            None => {
                let (id, _) = self.store.latest_archived(None)?.ok_or(Error::NotFound)?;
                stored_uuid(&id)?
            }
        };
        if self.index(uuid).is_ok() {
            return Ok(uuid);
        }
        let reopened =
            self.store
                .reopen_session(uuid_text(&uuid))
                .map_err(|error| match error {
                    store::Error::NotFound => Error::NotFound,
                    error => error.into(),
                })?;
        self.restore_reopened(uuid, reopened);
        Ok(uuid)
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

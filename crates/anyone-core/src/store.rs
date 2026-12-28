//! SQLite persistence. Open and use the store on the state thread, not on the
//! main or PTY I/O thread. The caller owns the in-memory model and schedules writes.

pub(crate) mod companion;
pub(crate) mod quotas;
mod transcripts;
use crate::agents::usage::Tokens;
pub(crate) use transcripts::{CursorWrite, SavedCursor};

use rusqlite::config::DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE;
use rusqlite::{
    Connection, ErrorCode, OpenFlags, OptionalExtension, Params, Row, TransactionBehavior, params,
};
use std::fmt;
use std::fs::{self, DirBuilder, Metadata, OpenOptions};
use std::io;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use std::{
    collections::{BTreeMap, HashMap},
    ffi::CString,
};

const DB: &str = "anyone.db";
const SIDECARS: [&str; 3] = ["-wal", "-shm", "-journal"];
const MIGRATIONS: &[(i64, &str)] = &[
    (1, include_str!("store/migrations/001.sql")),
    (2, include_str!("store/migrations/002.sql")),
    (3, include_str!("store/migrations/003.sql")),
    (4, include_str!("store/migrations/004.sql")),
    (5, include_str!("store/migrations/005.sql")),
    (6, include_str!("store/migrations/006.sql")),
    (7, include_str!("store/migrations/007.sql")),
    (8, include_str!("store/migrations/008.sql")),
    (9, include_str!("store/migrations/009.sql")),
    (10, include_str!("store/migrations/010.sql")),
];
const SCHEMA_VERSION: i64 = MIGRATIONS[MIGRATIONS.len() - 1].0;

// Don't retain raw SQLite diagnostics: a trigger or conversion error can include
// stored data, including secrets in extra_env_json, in its message or Debug fields.
#[derive(Debug)]
pub enum Error {
    MissingHome,
    UnsafeDirectory,
    UnsafeDatabaseFile,
    Io(io::ErrorKind),
    Sqlite(ErrorCode, i32),
    InvalidData,
    NewerSchema { found: i64, supported: i64 },
    WalUnavailable,
    ForeignKeyViolation,
    BackupExists,
    InvalidClock,
    NotFound,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingHome => write!(f, "ANYONE_HOME and the home directory are unavailable"),
            Self::UnsafeDirectory => write!(
                f,
                "ANYONE_HOME must be a directory owned by the current uid with mode 0700, not a symlink"
            ),
            Self::UnsafeDatabaseFile => write!(
                f,
                "database files must be regular files owned by the current uid with mode 0600, not symlinks"
            ),
            Self::Io(kind) => write!(f, "database filesystem operation failed: {kind}"),
            Self::Sqlite(code, extended) => write!(f, "SQLite error: {code:?} ({extended})"),
            Self::InvalidData => write!(f, "invalid database data or statement"),
            Self::NewerSchema { found, supported } => write!(
                f,
                "database schema version {found} is newer than supported version {supported}; refusing to write"
            ),
            Self::WalUnavailable => write!(f, "SQLite did not enable WAL mode"),
            Self::ForeignKeyViolation => write!(f, "database foreign key check failed"),
            Self::BackupExists => write!(
                f,
                "a corruption backup already exists for this second; refusing to overwrite it"
            ),
            Self::InvalidClock => write!(f, "system time is before the Unix epoch"),
            Self::NotFound => write!(f, "database record not found"),
        }
    }
}

impl std::error::Error for Error {}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error.kind())
    }
}

impl From<rusqlite::Error> for Error {
    fn from(error: rusqlite::Error) -> Self {
        match error {
            rusqlite::Error::QueryReturnedNoRows => Self::NotFound,
            error => error.sqlite_error().map_or(Self::InvalidData, |error| {
                Self::Sqlite(error.code, error.extended_code)
            }),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OpenStatus {
    Ready,
    Rebuilt,
}

#[derive(Clone, Debug)]
pub struct ProjectFields {
    pub key: String,
    pub name: String,
    pub root_path: String,
    pub git_common_dir: Option<String>,
    pub sort_order: i64,
    pub created_at: i64,
}

#[derive(Clone, Debug)]
pub struct Project {
    pub id: i64,
    pub fields: ProjectFields,
}

// These structs deliberately don't implement Debug: launch data may contain secrets.
#[derive(Clone, Eq, PartialEq)]
pub struct LaunchOptions {
    pub model: Option<String>,
    pub effort: Option<String>,
    pub extra_args_json: String,
    pub extra_env_json: String,
    pub option_as_alt: String,
}

impl LaunchOptions {
    pub(crate) fn unverified() -> Self {
        Self {
            model: None,
            effort: None,
            extra_args_json: "[]".into(),
            extra_env_json: "{}".into(),
            option_as_alt: "true".into(),
        }
    }
}

#[derive(Clone)]
pub struct ProfileFields {
    pub agent_kind: String,
    pub name: String,
    pub launch: LaunchOptions,
    pub is_default: bool,
    pub sort_order: i64,
}

#[derive(Clone)]
pub struct LaunchProfile {
    pub id: i64,
    pub fields: ProfileFields,
}

#[derive(Clone)]
pub struct Session {
    pub id: String,
    pub project_id: i64,
    pub cwd: String,
    pub agent_kind: String,
    pub profile_id: Option<i64>,
    pub(crate) adopted: bool,
    pub launch: LaunchOptions,
    pub vendor_session_id: Option<String>,
    pub transcript_path: Option<String>,
    pub(crate) observed_model: Option<String>,
    pub(crate) observed_model_at_ms: Option<i64>,
    pub(crate) tap_model: Option<String>,
    pub(crate) tap_model_at_ms: Option<i64>,
    pub(crate) context_tokens: Option<u64>,
    pub(crate) retired_usage: Tokens,
    pub(crate) cost_usd: Option<f64>,
    pub(crate) observed_effort: Option<String>,
    pub(crate) tap_observed_at: Option<i64>,
    pub title: Option<String>,
    pub title_is_manual: bool,
    pub state: String,
    pub unread: bool,
    pub closing: bool,
    pub pid: Option<u32>,
    pub pid_started_at: Option<i64>,
    pub last_exit_code: Option<i32>,
    pub last_exit_signal: Option<i32>,
    pub last_error: Option<String>,
    pub spawn_uncertain: bool,
    pub(crate) reset_vendor_on_spawn: bool,
    pub(crate) seen_program_status: bool,
    pub(crate) dispatched_at: Option<i64>,
    pub(crate) vendor_data_dir: Option<PathBuf>,
    pub created_at: i64,
    pub last_active_at: i64,
    pub archived_at: Option<i64>,
}

pub enum SessionLaunch<'a> {
    /// Copy the selected profile's agent kind and launch options at insertion time.
    Profile(i64),
    WithoutProfile {
        agent_kind: &'a str,
        launch: &'a LaunchOptions,
    },
    /// Use the workspace's in-memory profile instead of reading SQLite again.
    Snapshot(&'a LaunchProfile),
}

#[derive(Clone, Copy)]
pub struct SessionStatus<'a> {
    pub state: &'a str,
    pub unread: bool,
    pub last_active_at: i64,
}

pub struct NewSession<'a> {
    pub id: &'a str,
    pub project_id: i64,
    pub cwd: &'a str,
    pub launch: SessionLaunch<'a>,
    pub status: SessionStatus<'a>,
    pub created_at: i64,
}

pub(crate) struct VendorPeer {
    pub cwd: String,
    pub vendor_id: Option<String>,
    pub path: Option<String>,
    /// None while the other launch can still be running.
    pub ended_at: Option<i64>,
}

pub struct Workspace {
    pub projects: Vec<Project>,
    pub profiles: Vec<LaunchProfile>,
    pub sessions: Vec<Session>,
    pub(crate) transcripts: HashMap<String, BTreeMap<String, SavedCursor>>,
    pub(crate) quotas: quotas::Quotas,
    pub(crate) has_archived_sessions: bool,
}

pub(crate) struct ReopenedSession {
    pub row: Session,
    pub transcripts: BTreeMap<String, SavedCursor>,
}

pub struct Store {
    conn: Connection,
}

impl Store {
    pub fn open() -> Result<(Self, OpenStatus), Error> {
        let home = crate::env::home().map_err(|_| Error::MissingHome)?;
        Self::open_at(&home)
    }

    /// Open using an explicit ANYONE_HOME directory, without reading the environment.
    pub fn open_at(home: &Path) -> Result<(Self, OpenStatus), Error> {
        // SAFETY: geteuid takes no arguments and has no memory preconditions.
        let uid = unsafe { libc::geteuid() };
        let home = prepare_home(home, uid)?;
        match open_database(&home, uid) {
            Ok(conn) => Ok((Self { conn }, OpenStatus::Ready)),
            Err(Error::Sqlite(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase, _)) => {
                back_up_corrupt_database(&home, uid)?;
                let conn = open_database(&home, uid)?;
                Ok((Self { conn }, OpenStatus::Rebuilt))
            }
            Err(error) => Err(error),
        }
    }

    /// Load one consistent snapshot, including all projects and profiles, but only
    /// unarchived sessions. The state thread keeps the authoritative live model.
    pub fn load(&mut self) -> Result<Workspace, Error> {
        let tx = self.conn.transaction()?;
        let projects = tx
            .prepare(
                "SELECT id, key, name, root_path, git_common_dir, sort_order, created_at
             FROM projects ORDER BY sort_order, id",
            )?
            .query_map([], read_project)?
            .collect::<rusqlite::Result<_>>()?;
        let profiles = tx
            .prepare(&format!("{SELECT_PROFILE} ORDER BY sort_order, id"))?
            .query_map([], read_profile)?
            .collect::<rusqlite::Result<_>>()?;
        let sessions = tx
            .prepare(&format!(
                "{SELECT_SESSION} WHERE archived_at IS NULL ORDER BY created_at, id"
            ))?
            .query_map([], read_session)?
            .collect::<rusqlite::Result<_>>()?;
        let transcripts = transcripts::load(&tx, None)?;
        let quotas = quotas::load(&tx)?;
        let has_archived_sessions = latest_archived(&tx, None)?.is_some();
        tx.commit()?;
        Ok(Workspace {
            projects,
            profiles,
            sessions,
            transcripts,
            quotas,
            has_archived_sessions,
        })
    }

    pub fn insert_project(&mut self, project: &ProjectFields) -> Result<i64, Error> {
        self.insert(
            "INSERT INTO projects (key, name, root_path, git_common_dir, sort_order, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                project.key,
                project.name,
                project.root_path,
                project.git_common_dir,
                project.sort_order,
                project.created_at
            ],
        )
    }

    pub fn rename_project(&mut self, id: i64, name: &str) -> Result<(), Error> {
        self.change(
            "UPDATE projects SET name = ?2 WHERE id = ?1",
            params![id, name],
        )
    }

    pub fn set_project_sort_order(&mut self, id: i64, sort_order: i64) -> Result<(), Error> {
        self.change(
            "UPDATE projects SET sort_order = ?2 WHERE id = ?1",
            params![id, sort_order],
        )
    }

    pub fn reorder_projects(&mut self, ids: &[i64]) -> Result<(), Error> {
        let tx = self.conn.transaction()?;
        for (order, id) in ids.iter().enumerate() {
            require_record(tx.execute(
                "UPDATE projects SET sort_order = ?2 WHERE id = ?1",
                params![id, order as i64],
            )?)?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn delete_project(&mut self, id: i64) -> Result<(), Error> {
        let tx = self.conn.transaction()?;
        tx.execute(
            "DELETE FROM meta WHERE key IN
             (SELECT 'adopted.' || id FROM sessions WHERE project_id = ?1)",
            [id],
        )?;
        require_record(tx.execute("DELETE FROM projects WHERE id = ?1", [id])?)?;
        tx.commit()?;
        Ok(())
    }

    pub fn insert_profile(&mut self, profile: &ProfileFields) -> Result<i64, Error> {
        self.insert(
            "INSERT INTO launch_profiles (agent_kind, name, model, effort, extra_args_json,
                extra_env_json, option_as_alt, is_default, sort_order)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8 OR NOT EXISTS (
                 SELECT 1 FROM launch_profiles WHERE agent_kind = ?1 AND is_default = 1
             ), ?9)",
            params![
                profile.agent_kind,
                profile.name,
                profile.launch.model,
                profile.launch.effort,
                profile.launch.extra_args_json,
                profile.launch.extra_env_json,
                profile.launch.option_as_alt,
                profile.is_default,
                profile.sort_order
            ],
        )
    }

    pub fn update_profile(&mut self, id: i64, profile: &ProfileFields) -> Result<(), Error> {
        self.change(
            "UPDATE launch_profiles SET name = ?2, model = ?3, effort = ?4, extra_args_json = ?5,
                extra_env_json = ?6, option_as_alt = ?7 WHERE id = ?1",
            params![
                id,
                profile.name,
                profile.launch.model,
                profile.launch.effort,
                profile.launch.extra_args_json,
                profile.launch.extra_env_json,
                profile.launch.option_as_alt
            ],
        )
    }

    pub fn delete_profile(&mut self, id: i64) -> Result<Option<i64>, Error> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (kind, was_default): (String, bool) = tx
            .query_row(
                "SELECT agent_kind, is_default FROM launch_profiles WHERE id = ?1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?
            .ok_or(Error::NotFound)?;
        require_record(tx.execute("DELETE FROM launch_profiles WHERE id = ?1", [id])?)?;
        let promoted = if was_default {
            tx.query_row(
                "UPDATE launch_profiles SET is_default = 1 WHERE id = (
                   SELECT id FROM launch_profiles WHERE agent_kind = ?1 ORDER BY sort_order, id LIMIT 1
                 ) RETURNING id",
                [kind],
                |row| row.get(0),
            )
            .optional()?
        } else {
            None
        };
        tx.commit()?;
        Ok(promoted)
    }

    pub fn set_default_profile(&mut self, id: i64) -> Result<(), Error> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "UPDATE launch_profiles SET is_default = 0 WHERE is_default = 1 AND id != ?1
               AND agent_kind = (SELECT agent_kind FROM launch_profiles WHERE id = ?1)",
            [id],
        )?;
        require_record(tx.execute(
            "UPDATE launch_profiles SET is_default = 1 WHERE id = ?1",
            [id],
        )?)?;
        tx.commit()?;
        Ok(())
    }

    pub fn insert_session(&mut self, session: &NewSession<'_>) -> Result<Session, Error> {
        self.insert_session_with_fingerprint(session, None)
    }

    pub(crate) fn insert_session_with_fingerprint(
        &mut self,
        session: &NewSession<'_>,
        fingerprint: Option<(u32, i64)>,
    ) -> Result<Session, Error> {
        let (pid, started_at) = fingerprint.unzip();
        // A deleted profile also leaves a NULL profile_id. Only an observed
        // live process inserted without a launch snapshot needs reselection.
        let adopted =
            fingerprint.is_some() && matches!(session.launch, SessionLaunch::WithoutProfile { .. });
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let profile;
        let (profile_id, agent_kind, launch) = match session.launch {
            SessionLaunch::Profile(id) => {
                profile = tx.query_row(
                    &format!("{SELECT_PROFILE} WHERE id = ?1"),
                    [id],
                    read_profile,
                )?;
                (
                    Some(id),
                    profile.fields.agent_kind.as_str(),
                    &profile.fields.launch,
                )
            }
            SessionLaunch::WithoutProfile { agent_kind, launch } => (None, agent_kind, launch),
            SessionLaunch::Snapshot(profile) => (
                Some(profile.id),
                profile.fields.agent_kind.as_str(),
                &profile.fields.launch,
            ),
        };
        tx.execute(
            "INSERT INTO sessions (id, project_id, cwd, agent_kind, profile_id, model, effort,
                extra_args_json, extra_env_json, option_as_alt, state, unread, created_at,
                last_active_at, pid, pid_started_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
            params![
                session.id,
                session.project_id,
                session.cwd,
                agent_kind,
                profile_id,
                launch.model,
                launch.effort,
                launch.extra_args_json,
                launch.extra_env_json,
                launch.option_as_alt,
                session.status.state,
                session.status.unread,
                session.created_at,
                session.status.last_active_at,
                pid,
                started_at
            ],
        )?;
        if adopted {
            tx.execute(
                "INSERT INTO meta(key, value) VALUES('adopted.' || ?1, '1')",
                [session.id],
            )?;
        }
        tx.commit()?;
        Ok(Session {
            id: session.id.into(),
            project_id: session.project_id,
            cwd: session.cwd.into(),
            agent_kind: agent_kind.into(),
            profile_id,
            adopted,
            launch: launch.clone(),
            vendor_session_id: None,
            transcript_path: None,
            observed_model: None,
            observed_model_at_ms: None,
            tap_model: None,
            tap_model_at_ms: None,
            context_tokens: None,
            retired_usage: Tokens::default(),
            cost_usd: None,
            observed_effort: None,
            tap_observed_at: None,
            title: None,
            title_is_manual: false,
            state: session.status.state.into(),
            unread: session.status.unread,
            closing: false,
            pid,
            pid_started_at: started_at,
            last_exit_code: None,
            last_exit_signal: None,
            last_error: None,
            spawn_uncertain: false,
            reset_vendor_on_spawn: false,
            seen_program_status: false,
            dispatched_at: None,
            vendor_data_dir: None,
            created_at: session.created_at,
            last_active_at: session.status.last_active_at,
            archived_at: None,
        })
    }

    pub fn update_session_status(
        &mut self,
        id: &str,
        status: SessionStatus<'_>,
    ) -> Result<(), Error> {
        self.change(
            "UPDATE sessions SET state = ?2, unread = ?3, last_active_at = ?4 WHERE id = ?1",
            params![id, status.state, status.unread, status.last_active_at],
        )
    }

    pub fn update_process_fingerprint(
        &mut self,
        id: &str,
        pid: Option<u32>,
        started_at: Option<i64>,
    ) -> Result<(), Error> {
        self.change(
            "UPDATE sessions SET pid = ?2, pid_started_at = ?3 WHERE id = ?1",
            params![id, pid, started_at],
        )
    }

    pub(crate) fn record_program_status(
        &mut self,
        id: &str,
        status: SessionStatus<'_>,
        error: Option<&str>,
    ) -> Result<(), Error> {
        self.change(
            "UPDATE sessions SET state = ?2, unread = ?3, last_active_at = ?4, last_error = ?5
             WHERE id = ?1",
            params![
                id,
                status.state,
                status.unread,
                status.last_active_at,
                error
            ],
        )
    }

    pub(crate) fn mark_program_status_seen(&mut self, id: &str) -> Result<(), Error> {
        self.change(
            "UPDATE sessions SET seen_program_status = 1 WHERE id = ?1",
            [id],
        )
    }

    pub(crate) fn record_spawn(
        &mut self,
        id: &str,
        state: &str,
        last_active_at: i64,
        pid: u32,
        started_at: Option<i64>,
    ) -> Result<Option<Tokens>, Error> {
        let tx = self.conn.transaction()?;
        let retired = transcripts::retire_for_spawn(&tx, id)?;
        require_record(tx.execute(
            "UPDATE sessions SET state = ?4, last_active_at = ?5, pid = ?2, pid_started_at = ?3,
                last_exit_code = NULL, last_exit_signal = NULL, last_error = NULL,
                vendor_session_id = CASE WHEN reset_vendor_on_spawn THEN NULL ELSE vendor_session_id END,
                transcript_path = CASE WHEN reset_vendor_on_spawn THEN NULL ELSE transcript_path END,
                observed_model = CASE WHEN reset_vendor_on_spawn THEN NULL ELSE observed_model END,
                observed_model_at_ms = CASE WHEN reset_vendor_on_spawn THEN NULL ELSE observed_model_at_ms END,
                context_tokens = CASE WHEN reset_vendor_on_spawn THEN NULL ELSE context_tokens END,
                cost_usd = CASE WHEN reset_vendor_on_spawn THEN NULL ELSE cost_usd END,
                observed_effort = CASE WHEN reset_vendor_on_spawn THEN NULL ELSE observed_effort END,
                tap_observed_at = CASE WHEN reset_vendor_on_spawn THEN NULL ELSE tap_observed_at END,
                tap_model = CASE WHEN reset_vendor_on_spawn THEN NULL ELSE tap_model END,
                tap_model_at_ms = CASE WHEN reset_vendor_on_spawn THEN NULL ELSE tap_model_at_ms END,
                reset_vendor_on_spawn = 0, spawn_uncertain = 0 WHERE id = ?1",
            params![id, pid, started_at, state, last_active_at],
        )?)?;
        tx.commit()?;
        Ok(retired)
    }

    pub(crate) fn record_dispatch(
        &mut self,
        id: &str,
        time: i64,
        data_dir: Option<&Path>,
    ) -> Result<(), Error> {
        self.change(
            "UPDATE sessions SET dispatched_at = ?2, vendor_data_dir = ?3 WHERE id = ?1",
            params![id, time, data_dir.map(|path| path.as_os_str().as_bytes())],
        )
    }

    pub(crate) fn mark_spawn_uncertain(&mut self, id: &str) -> Result<(), Error> {
        self.change(
            "UPDATE sessions SET spawn_uncertain = 1 WHERE id = ?1",
            [id],
        )
    }

    pub(crate) fn begin_recovery(
        &mut self,
        id: &str,
        last_active_at: i64,
        reset_vendor_on_spawn: bool,
    ) -> Result<(), Error> {
        self.change(
            "UPDATE sessions SET state = 'Starting', last_active_at = ?2, last_error = NULL,
                pid = NULL, pid_started_at = NULL, last_exit_code = NULL, last_exit_signal = NULL,
                reset_vendor_on_spawn = ?3 WHERE id = ?1",
            params![id, last_active_at, reset_vendor_on_spawn],
        )
    }

    pub(crate) fn record_recovery_failure(
        &mut self,
        id: &str,
        time: i64,
        reason: &str,
    ) -> Result<(), Error> {
        self.change(
            "UPDATE sessions SET state = 'Dormant', last_active_at = ?2, last_error = ?3,
                reset_vendor_on_spawn = 0 WHERE id = ?1",
            params![id, time, reason],
        )
    }

    pub(crate) fn session_presence(&self, id: &str) -> Result<Option<(bool, bool)>, Error> {
        Ok(self
            .conn
            .query_row(
                "SELECT archived_at IS NOT NULL, closing FROM sessions WHERE id = ?1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?)
    }

    pub fn record_launch_failure(
        &mut self,
        id: &str,
        reason: &str,
        last_active_at: i64,
    ) -> Result<(), Error> {
        self.change(
            "UPDATE sessions SET state = 'Exited', last_error = ?2, pid = NULL,
                pid_started_at = NULL, reset_vendor_on_spawn = 0, spawn_uncertain = 0,
                last_active_at = ?3 WHERE id = ?1",
            params![id, reason, last_active_at],
        )
    }

    pub fn bind_vendor_session(
        &mut self,
        id: &str,
        vendor_session_id: Option<&str>,
        transcript_path: Option<&str>,
    ) -> Result<(), Error> {
        self.change(
            "UPDATE sessions SET vendor_session_id = ?2, transcript_path = ?3,
                observed_model = CASE WHEN transcript_path IS ?3 THEN observed_model END,
                observed_model_at_ms = CASE WHEN transcript_path IS ?3 THEN observed_model_at_ms END,
                context_tokens = CASE WHEN transcript_path IS ?3 THEN context_tokens END
             WHERE id = ?1",
            params![id, vendor_session_id, transcript_path],
        )
    }

    pub(crate) fn vendor_peers(&self, id: &str, kind: &str) -> Result<Vec<VendorPeer>, Error> {
        let mut query = self.conn.prepare(
            "SELECT cwd, vendor_session_id, transcript_path,
                CASE WHEN state IN ('Dormant', 'Exited') OR archived_at IS NOT NULL
                    OR (state = 'Error' AND pid IS NULL) THEN last_active_at END
             FROM sessions WHERE agent_kind = ?1 AND id <> ?2",
        )?;
        Ok(query
            .query_map(params![kind, id], |row| {
                Ok(VendorPeer {
                    cwd: row.get(0)?,
                    vendor_id: row.get(1)?,
                    path: row.get(2)?,
                    ended_at: row.get(3)?,
                })
            })?
            .collect::<Result<_, _>>()?)
    }

    pub fn set_session_title(
        &mut self,
        id: &str,
        title: Option<&str>,
        is_manual: bool,
    ) -> Result<(), Error> {
        self.change(
            "UPDATE sessions SET title = ?2, title_is_manual = ?3 WHERE id = ?1",
            params![id, title, is_manual],
        )
    }

    pub fn set_session_closing(&mut self, id: &str, closing: bool) -> Result<(), Error> {
        self.change(
            "UPDATE sessions SET closing = ?2 WHERE id = ?1",
            params![id, closing],
        )
    }

    /// Record the exit with the caller's status, leaving close intent intact for reconciliation.
    pub fn record_exit(
        &mut self,
        id: &str,
        status: SessionStatus<'_>,
        code: Option<i32>,
        signal: Option<i32>,
        error: Option<&str>,
    ) -> Result<(), Error> {
        self.change(
            "UPDATE sessions SET state = ?2, unread = ?3, last_active_at = ?4,
                last_exit_code = ?5, last_exit_signal = ?6, last_error = ?7, pid = NULL,
                pid_started_at = NULL, spawn_uncertain = 0 WHERE id = ?1",
            params![
                id,
                status.state,
                status.unread,
                status.last_active_at,
                code,
                signal,
                error,
            ],
        )
    }

    pub fn archive_session(&mut self, id: &str, archived_at: i64) -> Result<(), Error> {
        self.change(
            "UPDATE sessions SET archived_at = ?2 WHERE id = ?1",
            params![id, archived_at],
        )
    }

    /// The daemon is retaining the output until this transaction commits. Never leave
    /// an instruction to terminate processes for the next app instance.
    pub(crate) fn archive_finished<'a>(
        &mut self,
        ids: impl Iterator<Item = &'a str>,
        archived_at: i64,
        reopen: Option<&str>,
    ) -> Result<Option<ReopenedSession>, Error> {
        let tx = self.conn.transaction()?;
        for id in ids {
            require_record(tx.execute(
                "UPDATE sessions SET archived_at = ?2
                 WHERE id = ?1 AND archived_at IS NULL AND closing = 0 AND pid IS NULL
                   AND spawn_uncertain = 0 AND state IN ('Exited', 'Error')",
                params![id, archived_at],
            )?)?;
        }
        let reopened = reopen.map(|id| Self::reopen_in(&tx, id)).transpose()?;
        tx.commit()?;
        Ok(reopened)
    }

    pub(crate) fn archived_sessions(
        &self,
        project: i64,
        filter: &str,
        offset: usize,
        limit: usize,
    ) -> Result<Vec<Session>, Error> {
        let filter = filter.to_lowercase();
        let mut query = self.conn.prepare(&format!(
            "SELECT s.*,
                 CASE WHEN ?2 AND s.agent_kind != 'shell'
                      THEN strftime('%H:%M', s.created_at / 1000, 'unixepoch', 'localtime')
                 END AS start_clock
             FROM ({SELECT_SESSION}) AS s
             WHERE project_id = ?1 AND archived_at IS NOT NULL
             ORDER BY archived_at DESC, id DESC"
        ))?;
        let mut rows = query.query(params![project, !filter.is_empty()])?;
        let mut skipped = 0;
        let mut sessions = Vec::new();
        // Match before paginating. SQLite's built-in case conversion is ASCII-only.
        while sessions.len() < limit {
            let Some(row) = rows.next()? else { break };
            if !filter.is_empty() && !history_matches(row, &filter)? {
                continue;
            }
            if skipped < offset {
                skipped += 1;
            } else {
                sessions.push(read_session(row)?);
            }
        }
        Ok(sessions)
    }

    pub(crate) fn archived_session(&self, id: &str) -> Result<Session, Error> {
        Ok(self.conn.query_row(
            &format!("{SELECT_SESSION} WHERE id = ?1 AND archived_at IS NOT NULL"),
            [id],
            read_session,
        )?)
    }

    pub(crate) fn latest_archived(
        &self,
        project: Option<i64>,
    ) -> Result<Option<(String, i64)>, Error> {
        latest_archived(&self.conn, project)
    }

    pub(crate) fn reopen_session(&mut self, id: &str) -> Result<ReopenedSession, Error> {
        let tx = self.conn.transaction()?;
        let row = Self::reopen_in(&tx, id)?;
        tx.commit()?;
        Ok(row)
    }

    fn reopen_in(tx: &rusqlite::Transaction<'_>, id: &str) -> Result<ReopenedSession, Error> {
        // An exit code or signal proves the original process exited. Preserve
        // fingerprints and uncertain dispatches for the ordinary recovery checks.
        tx.execute(
            "UPDATE sessions SET archived_at = NULL, state = 'Dormant',
                closing = 0, spawn_uncertain = 0,
                unread = 0, last_error = NULL,
                dispatched_at = CASE WHEN NOT spawn_uncertain AND (last_exit_code IS NOT NULL
                    OR last_exit_signal IS NOT NULL) THEN NULL ELSE dispatched_at END
             WHERE id = ?1 AND archived_at IS NOT NULL",
            [id],
        )?;
        let row = tx
            .query_row(
                &format!("{SELECT_SESSION} WHERE id = ?1"),
                [id],
                read_session,
            )
            .optional()?
            .ok_or(Error::NotFound)?;
        let transcripts = transcripts::load(tx, Some(id))?
            .remove(id)
            .unwrap_or_default();
        Ok(ReopenedSession { row, transcripts })
    }

    fn insert(&mut self, sql: &str, params: impl Params) -> Result<i64, Error> {
        let tx = self.conn.transaction()?;
        require_record(tx.execute(sql, params)?)?;
        let id = tx.last_insert_rowid();
        tx.commit()?;
        Ok(id)
    }

    fn change(&mut self, sql: &str, params: impl Params) -> Result<(), Error> {
        let tx = self.conn.transaction()?;
        require_record(tx.execute(sql, params)?)?;
        tx.commit()?;
        Ok(())
    }
}

fn latest_archived(
    conn: &Connection,
    project: Option<i64>,
) -> Result<Option<(String, i64)>, Error> {
    let condition = if project.is_some() {
        " AND project_id = ?1"
    } else {
        ""
    };
    let mut query = conn.prepare(&format!(
        "SELECT id, archived_at FROM sessions WHERE archived_at IS NOT NULL{condition}
         ORDER BY archived_at DESC, id DESC LIMIT 1"
    ))?;
    let read = |row: &Row<'_>| Ok((row.get(0)?, row.get(1)?));
    Ok(match project {
        Some(id) => query.query_row([id], read),
        None => query.query_row([], read),
    }
    .optional()?)
}

fn require_record(changed: usize) -> Result<(), Error> {
    if changed == 1 {
        Ok(())
    } else {
        Err(Error::NotFound)
    }
}

const SELECT_PROFILE: &str = "SELECT id, agent_kind, name, model, effort, extra_args_json,
    extra_env_json, option_as_alt, is_default, sort_order FROM launch_profiles";
const SELECT_SESSION: &str = "SELECT id, project_id, cwd, agent_kind, profile_id, model, effort,
    extra_args_json, extra_env_json, option_as_alt, vendor_session_id, transcript_path, title,
    title_is_manual, state, unread, closing, pid, pid_started_at, last_exit_code, last_exit_signal,
    created_at, last_active_at, archived_at, last_error, spawn_uncertain, reset_vendor_on_spawn,
    seen_program_status, dispatched_at, vendor_data_dir, observed_model, context_tokens,
    retired_input, retired_cache_read, retired_cache_write, retired_output, retired_reasoning,
    cost_usd, observed_effort, tap_observed_at, observed_model_at_ms, tap_model, tap_model_at_ms,
    EXISTS(SELECT 1 FROM meta WHERE key = 'adopted.' || sessions.id) AS adopted FROM sessions";

fn read_project(row: &Row<'_>) -> rusqlite::Result<Project> {
    Ok(Project {
        id: row.get(0)?,
        fields: ProjectFields {
            key: row.get(1)?,
            name: row.get(2)?,
            root_path: row.get(3)?,
            git_common_dir: row.get(4)?,
            sort_order: row.get(5)?,
            created_at: row.get(6)?,
        },
    })
}

fn read_launch(row: &Row<'_>, from: usize) -> rusqlite::Result<LaunchOptions> {
    Ok(LaunchOptions {
        model: row.get(from)?,
        effort: row.get(from + 1)?,
        extra_args_json: row.get(from + 2)?,
        extra_env_json: row.get(from + 3)?,
        option_as_alt: row.get(from + 4)?,
    })
}

fn read_profile(row: &Row<'_>) -> rusqlite::Result<LaunchProfile> {
    Ok(LaunchProfile {
        id: row.get(0)?,
        fields: ProfileFields {
            agent_kind: row.get(1)?,
            name: row.get(2)?,
            launch: read_launch(row, 3)?,
            is_default: row.get(8)?,
            sort_order: row.get(9)?,
        },
    })
}

fn history_matches(row: &Row<'_>, filter: &str) -> rusqlite::Result<bool> {
    let kind: String = row.get("agent_kind")?;
    if kind.contains(filter) || (kind == "shell" && "终端".contains(filter)) {
        return Ok(true);
    }
    let title = row.get::<_, Option<String>>("title")?;
    // The UI shows a local start time only for unnamed agent sessions.
    let title = match title {
        Some(title) if !title.trim().is_empty() => Some(title),
        _ => row
            .get::<_, Option<String>>("start_clock")?
            .map(|time| format!("{kind} · {time}")),
    };
    Ok(title.is_some_and(|s| s.to_lowercase().contains(filter))
        || row
            .get::<_, Option<String>>("model")?
            .is_some_and(|s| s.to_lowercase().contains(filter)))
}

fn read_session(row: &Row<'_>) -> rusqlite::Result<Session> {
    let adopted = row.get::<_, bool>(43)?;
    Ok(Session {
        id: row.get(0)?,
        project_id: row.get(1)?,
        cwd: row.get(2)?,
        agent_kind: row.get(3)?,
        profile_id: if adopted { None } else { row.get(4)? },
        launch: if adopted {
            LaunchOptions::unverified()
        } else {
            read_launch(row, 5)?
        },
        vendor_session_id: row.get(10)?,
        transcript_path: row.get(11)?,
        title: row.get(12)?,
        title_is_manual: row.get(13)?,
        state: row.get(14)?,
        unread: row.get(15)?,
        closing: row.get(16)?,
        pid: row.get(17)?,
        pid_started_at: row.get(18)?,
        last_exit_code: row.get(19)?,
        last_exit_signal: row.get(20)?,
        created_at: row.get(21)?,
        last_active_at: row.get(22)?,
        archived_at: row.get(23)?,
        last_error: row.get(24)?,
        spawn_uncertain: row.get(25)?,
        reset_vendor_on_spawn: row.get(26)?,
        seen_program_status: row.get(27)?,
        dispatched_at: row.get(28)?,
        vendor_data_dir: row
            .get::<_, Option<Vec<u8>>>(29)?
            .map(|bytes| PathBuf::from(std::ffi::OsString::from_vec(bytes))),
        observed_model: row.get(30)?,
        context_tokens: row
            .get::<_, Option<i64>>(31)?
            .map(|value| transcripts::nonnegative(31, value))
            .transpose()?,
        retired_usage: transcripts::read_tokens(row, 32)?,
        cost_usd: row.get(37)?,
        observed_effort: row.get(38)?,
        tap_observed_at: row.get(39)?,
        observed_model_at_ms: row.get(40)?,
        tap_model: row.get(41)?,
        tap_model_at_ms: row.get(42)?,
        adopted,
    })
}

fn private_mode(metadata: &Metadata, uid: u32, mode: u32) -> bool {
    metadata.uid() == uid && metadata.mode() & 0o7777 == mode
}

pub(crate) fn prepare_home(home: &Path, uid: u32) -> Result<PathBuf, Error> {
    // Strip trailing separators and `/.` so lstat checks the directory entry itself.
    let home: PathBuf = home.components().collect();
    if !entry_exists(&home)? {
        DirBuilder::new()
            .mode(0o700)
            .recursive(true)
            .create(&home)?;
    }
    let metadata = fs::symlink_metadata(&home)?;
    if !metadata.is_dir() || !private_mode(&metadata, uid, 0o700) {
        return Err(Error::UnsafeDirectory);
    }
    // Resolve allowed ancestor aliases (e.g. /tmp) before SQLite's NOFOLLOW open.
    Ok(home.canonicalize()?)
}

fn entry_exists(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn checked_file(path: &Path, uid: u32) -> Result<bool, Error> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() && private_mode(&metadata, uid, 0o600) => Ok(true),
        Ok(_) => Err(Error::UnsafeDatabaseFile),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}

fn open_database(home: &Path, uid: u32) -> Result<Connection, Error> {
    for suffix in SIDECARS {
        checked_file(&home.join(format!("{DB}{suffix}")), uid)?;
    }
    let path = home.join(DB);
    if !checked_file(&path, uid)? {
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&path)?;
        // Set exact mode on our new file only, even with a restrictive umask.
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    let mut conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    // On a failed open/migration leave sidecars available for the corruption backup.
    conn.set_db_config(SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true)?;
    conn.busy_timeout(Duration::from_millis(5000))?;
    let version: i64 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version > SCHEMA_VERSION {
        return Err(Error::NewerSchema {
            found: version,
            supported: SCHEMA_VERSION,
        });
    }
    let mode: String = conn.query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))?;
    if !mode.eq_ignore_ascii_case("wal") {
        return Err(Error::WalUnavailable);
    }
    conn.execute_batch("PRAGMA synchronous=NORMAL; PRAGMA foreign_keys=ON;")?;
    migrate(&mut conn, version, MIGRATIONS)?;
    if conn
        .query_row("PRAGMA foreign_key_check", [], |_| Ok(()))
        .optional()?
        .is_some()
    {
        return Err(Error::ForeignKeyViolation);
    }
    initialize_workspace(&mut conn)?;
    conn.set_db_config(SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, false)?;
    Ok(conn)
}

fn initialize_workspace(conn: &mut Connection) -> Result<(), Error> {
    let tx = conn.transaction()?;
    let (seeded, checked): (bool, bool) = tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM meta WHERE key = 'defaults_seeded'),
                EXISTS (SELECT 1 FROM meta WHERE key = 'adoption_checked')",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    if !checked {
        // Old adoption copied the current default without a dispatch. A
        // normal history reopen may also clear dispatched_at, but it retains
        // an exit status instead of a live process fingerprint.
        tx.execute_batch(
            "INSERT OR IGNORE INTO meta(key, value)
             SELECT 'adopted.' || id, '1' FROM sessions
             WHERE dispatched_at IS NULL AND pid > 1 AND pid_started_at IS NOT NULL
               AND last_exit_code IS NULL AND last_exit_signal IS NULL;
             INSERT INTO meta(key, value) VALUES('adoption_checked', '1');",
        )?;
    }
    if !seeded {
        tx.execute_batch(
            "INSERT INTO launch_profiles (agent_kind, name, model, effort, extra_args_json,
                is_default, sort_order) VALUES
                ('claude', 'claude', NULL, NULL, '[]', 1, 0),
                ('codex', 'codex', 'gpt-6.2-sol', 'high', '[\"--no-daemon\"]', 1, 1),
                ('agy', 'agy', 'gemini-4-neon-high', NULL, '[]', 1, 2),
                ('pi', 'pi', 'openai-codex/gpt-6.2-sol', 'high', '[]', 1, 3),
                ('shell', '终端', NULL, NULL, '[]', 1, 4);
             INSERT INTO meta (key, value) VALUES ('defaults_seeded', '1');",
        )?;
    }
    tx.commit()?;
    Ok(())
}

fn migrate(conn: &mut Connection, version: i64, migrations: &[(i64, &str)]) -> Result<(), Error> {
    for &(next, sql) in migrations.iter().filter(|(next, _)| *next > version) {
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute_batch(sql)?;
        tx.pragma_update(None, "user_version", next)?;
        tx.commit()?;
    }
    Ok(())
}

fn back_up_corrupt_database(home: &Path, uid: u32) -> Result<(), Error> {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| Error::InvalidClock)?
        .as_secs();
    let mut files = Vec::new();
    for suffix in SIDECARS.into_iter().chain([""]) {
        let source = home.join(format!("{DB}{suffix}"));
        let backup = home.join(format!("{DB}.corrupt.{seconds}{suffix}"));
        if entry_exists(&backup)? {
            return Err(Error::BackupExists);
        }
        if checked_file(&source, uid)? {
            files.push((source, backup));
        }
    }
    // Rename sidecars first. Do not create a new DB before all old entries are moved.
    for (i, (source, backup)) in files.iter().enumerate() {
        if let Err(error) = rename_exclusive(source, backup) {
            for (source, backup) in files[..i].iter().rev() {
                let _ = rename_exclusive(backup, source);
            }
            return Err(error);
        }
    }
    Ok(())
}

fn rename_exclusive(source: &Path, backup: &Path) -> Result<(), Error> {
    let source = CString::new(source.as_os_str().as_bytes()).map_err(|_| Error::InvalidData)?;
    let backup = CString::new(backup.as_os_str().as_bytes()).map_err(|_| Error::InvalidData)?;
    // SAFETY: both path strings are NUL-terminated and live through the call.
    if unsafe { libc::renamex_np(source.as_ptr(), backup.as_ptr(), libc::RENAME_EXCL) } == 0 {
        return Ok(());
    }
    let error = io::Error::last_os_error();
    if error.kind() == io::ErrorKind::AlreadyExists {
        Err(Error::BackupExists)
    } else {
        Err(error.into())
    }
}

#[cfg(test)]
mod tests;

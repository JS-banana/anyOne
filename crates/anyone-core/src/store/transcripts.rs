use super::{
    Error, Session, Store,
    quotas::{self, Quotas},
    require_record,
};
use crate::agents::{lines::Position, usage::Tokens};
use rusqlite::{OptionalExtension, Row, Transaction, params};
use std::collections::{BTreeMap, HashMap};

pub(crate) struct SavedCursor {
    pub position: Position,
    pub tokens: Tokens,
    pub dedupe_key: Option<String>,
    pub cost_usd: Option<f64>,
    pub cost_scanned: bool,
}

pub(crate) struct CursorWrite<'a> {
    pub path: &'a str,
    pub position: Position,
    pub tokens: Tokens,
    pub dedupe_key: Option<String>,
    pub cost_usd: Option<f64>,
}

impl Store {
    /// Read only the primary checkpoint; history never hydrates tool logs.
    pub(crate) fn primary_checkpoint(&self, session: &Session) -> Result<Option<Position>, Error> {
        let Some(path) = &session.transcript_path else {
            return Ok(None);
        };
        Ok(self
            .conn
            .query_row(
                "SELECT dev, inode, offset FROM transcript_cursors WHERE session_id=?1 AND path=?2",
                [&session.id, path],
                |row| {
                    Ok(Position {
                        dev: row.get::<_, i64>(0)? as u64,
                        inode: row.get::<_, i64>(1)? as u64,
                        offset: unsigned(row, 2)?,
                    })
                },
            )
            .optional()?)
    }
}

pub(super) fn load(
    tx: &Transaction<'_>,
    id: Option<&str>,
) -> Result<HashMap<String, BTreeMap<String, SavedCursor>>, Error> {
    let mut saved = HashMap::<String, BTreeMap<_, _>>::new();
    let condition = if id.is_some() {
        " AND session_id = ?1"
    } else {
        ""
    };
    let mut query = tx.prepare(&format!(
        "SELECT session_id, path, dev, inode, offset, dedupe_key, input, cache_read,
                cache_write, output, reasoning, transcript_cursors.cost_usd, cost_scanned
         FROM transcript_cursors JOIN sessions ON sessions.id = session_id
         WHERE archived_at IS NULL{condition}",
    ))?;
    let mut rows = match id {
        Some(id) => query.query([id])?,
        None => query.query([])?,
    };
    while let Some(row) = rows.next()? {
        saved.entry(row.get(0)?).or_default().insert(
            row.get(1)?,
            SavedCursor {
                // Opaque file identities retain all bits even on SQLite's signed integers.
                position: Position {
                    dev: row.get::<_, i64>(2)? as u64,
                    inode: row.get::<_, i64>(3)? as u64,
                    offset: unsigned(row, 4)?,
                },
                dedupe_key: row.get(5)?,
                tokens: read_tokens(row, 6)?,
                cost_usd: row.get(11)?,
                cost_scanned: row.get(12)?,
            },
        );
    }
    Ok(saved)
}

pub(super) fn nonnegative(column: usize, value: i64) -> rusqlite::Result<u64> {
    u64::try_from(value).map_err(|_| rusqlite::Error::IntegralValueOutOfRange(column, value))
}

fn unsigned(row: &Row<'_>, column: usize) -> rusqlite::Result<u64> {
    nonnegative(column, row.get(column)?)
}

pub(super) fn read_tokens(row: &Row<'_>, column: usize) -> rusqlite::Result<Tokens> {
    Ok(Tokens {
        input: unsigned(row, column)?,
        cache_read: unsigned(row, column + 1)?,
        cache_write: unsigned(row, column + 2)?,
        output: unsigned(row, column + 3)?,
        reasoning: unsigned(row, column + 4)?,
    })
}

pub(super) fn retire_for_spawn(tx: &Transaction<'_>, id: &str) -> Result<Option<Tokens>, Error> {
    let Some(retired) = tx.query_row(
        "SELECT retired_input, retired_cache_read, retired_cache_write, retired_output, retired_reasoning
         FROM sessions WHERE id = ?1 AND reset_vendor_on_spawn",
        [id], |row| read_tokens(row, 0),
    ).optional()? else { return Ok(None) };
    let mut cursors = tx.prepare(
        "SELECT input, cache_read, cache_write, output, reasoning
         FROM transcript_cursors WHERE session_id = ?1",
    )?;
    let mut rows = cursors.query([id])?;
    let mut total = retired;
    while let Some(row) = rows.next()? {
        total = total.plus(read_tokens(row, 0)?);
    }
    tx.execute(
        "UPDATE sessions SET retired_input = ?2, retired_cache_read = ?3,
            retired_cache_write = ?4, retired_output = ?5, retired_reasoning = ?6 WHERE id = ?1",
        params![
            id,
            total.input as i64,
            total.cache_read as i64,
            total.cache_write as i64,
            total.output as i64,
            total.reasoning as i64
        ],
    )?;
    // Keep the positions of any old files still on disk. In particular, an
    // existing Claude subagent must not contribute its old lines a second time.
    tx.execute(
        "UPDATE transcript_cursors SET input = 0, cache_read = 0, cache_write = 0,
            output = 0, reasoning = 0, cost_usd = NULL, cost_scanned = 1 WHERE session_id = ?1",
        [id],
    )?;
    Ok(Some(total))
}

impl Store {
    pub(crate) fn save_transcripts<'a>(
        &mut self,
        session: &Session,
        title: Option<&str>,
        cursors: impl IntoIterator<Item = CursorWrite<'a>>,
        quotas: &Quotas,
    ) -> Result<(), Error> {
        let tx = self.conn.transaction()?;
        require_record(tx.execute(
            "UPDATE sessions SET observed_model = ?2, context_tokens = ?3,
                title = CASE WHEN title_is_manual THEN title ELSE COALESCE(title, ?4) END,
                cost_usd = ?5, observed_effort = ?6, tap_observed_at = ?7,
                observed_model_at_ms = ?8, tap_model = ?9, tap_model_at_ms = ?10
             WHERE id = ?1",
            params![
                session.id,
                session.observed_model,
                session.context_tokens.map(|value| value as i64),
                title,
                session.cost_usd,
                session.observed_effort,
                session.tap_observed_at,
                session.observed_model_at_ms,
                session.tap_model,
                session.tap_model_at_ms
            ],
        )?)?;
        {
            let mut cursor = tx.prepare(
                "INSERT INTO transcript_cursors
                   (session_id, path, dev, inode, offset, dedupe_key, input, cache_read, cache_write, output, reasoning, cost_usd, cost_scanned)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, 1)
                 ON CONFLICT (session_id, path) DO UPDATE SET
                    dev = excluded.dev, inode = excluded.inode, offset = excluded.offset,
                    dedupe_key = excluded.dedupe_key, input = excluded.input, cache_read = excluded.cache_read,
                    cache_write = excluded.cache_write, output = excluded.output, reasoning = excluded.reasoning,
                    cost_usd = excluded.cost_usd, cost_scanned = 1",
            )?;
            for file in cursors {
                let t = file.tokens;
                cursor.execute(params![
                    session.id,
                    file.path,
                    file.position.dev as i64,
                    file.position.inode as i64,
                    file.position.offset as i64,
                    file.dedupe_key,
                    t.input as i64,
                    t.cache_read as i64,
                    t.cache_write as i64,
                    t.output as i64,
                    t.reasoning as i64,
                    file.cost_usd
                ])?;
            }
        }
        quotas::save(&tx, quotas)?;
        tx.commit()?;
        Ok(())
    }
}

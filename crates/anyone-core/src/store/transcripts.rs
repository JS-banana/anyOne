use super::{Error, Store, require_record};
use crate::agents::{lines::Position, usage::Tokens};
use rusqlite::{Row, Transaction, params};
use std::collections::{BTreeMap, HashMap, HashSet};

pub(crate) struct SavedCursor {
    pub position: Position,
    pub tokens: Tokens,
    pub dedupe_key: Option<String>,
    pub pi_ids: HashSet<String>,
}

pub(crate) struct CursorWrite<'a> {
    pub path: &'a str,
    pub position: Position,
    pub tokens: Tokens,
    pub dedupe_key: Option<String>,
    pub reset: bool,
    pub pi_ids: &'a [String],
}

pub(super) fn load(
    tx: &Transaction<'_>,
) -> Result<HashMap<String, BTreeMap<String, SavedCursor>>, Error> {
    let mut saved = HashMap::<String, BTreeMap<_, _>>::new();
    let mut query = tx.prepare(
        "SELECT session_id, path, dev, inode, offset, dedupe_key, input, cache_read,
                cache_write, output, reasoning
         FROM transcript_cursors JOIN sessions ON sessions.id = session_id
         WHERE archived_at IS NULL",
    )?;
    let mut rows = query.query([])?;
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
                tokens: Tokens {
                    input: unsigned(row, 6)?,
                    cache_read: unsigned(row, 7)?,
                    cache_write: unsigned(row, 8)?,
                    output: unsigned(row, 9)?,
                    reasoning: unsigned(row, 10)?,
                },
                pi_ids: HashSet::new(),
            },
        );
    }
    let mut query = tx.prepare(
        "SELECT session_id, path, response_id
         FROM transcript_pi_responses JOIN sessions ON sessions.id = session_id
         WHERE archived_at IS NULL",
    )?;
    let mut rows = query.query([])?;
    while let Some(row) = rows.next()? {
        let id: String = row.get(0)?;
        let path: String = row.get(1)?;
        let cursor = saved
            .get_mut(&id)
            .and_then(|files| files.get_mut(&path))
            .ok_or(Error::InvalidData)?;
        cursor.pi_ids.insert(row.get(2)?);
    }
    Ok(saved)
}

pub(super) fn nonnegative(column: usize, value: i64) -> rusqlite::Result<u64> {
    u64::try_from(value).map_err(|_| rusqlite::Error::IntegralValueOutOfRange(column, value))
}

fn unsigned(row: &Row<'_>, column: usize) -> rusqlite::Result<u64> {
    nonnegative(column, row.get(column)?)
}

impl Store {
    pub(crate) fn save_transcripts<'a>(
        &mut self,
        session: &str,
        model: Option<&str>,
        context: Option<u64>,
        cursors: impl IntoIterator<Item = CursorWrite<'a>>,
    ) -> Result<(), Error> {
        let tx = self.conn.transaction()?;
        require_record(tx.execute(
            "UPDATE sessions SET observed_model = ?2, context_tokens = ?3 WHERE id = ?1",
            params![session, model, context.map(|value| value as i64)],
        )?)?;
        {
            let mut cursor = tx.prepare(
                "INSERT INTO transcript_cursors
                   (session_id, path, dev, inode, offset, dedupe_key, input, cache_read, cache_write, output, reasoning)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
                 ON CONFLICT (session_id, path) DO UPDATE SET
                    dev = excluded.dev, inode = excluded.inode, offset = excluded.offset,
                    dedupe_key = excluded.dedupe_key, input = excluded.input, cache_read = excluded.cache_read,
                    cache_write = excluded.cache_write, output = excluded.output, reasoning = excluded.reasoning",
            )?;
            let mut forget = tx.prepare(
                "DELETE FROM transcript_pi_responses WHERE session_id = ?1 AND path = ?2",
            )?;
            let mut remember = tx.prepare(
                "INSERT INTO transcript_pi_responses (session_id, path, response_id) VALUES (?1, ?2, ?3)",
            )?;
            for file in cursors {
                let t = file.tokens;
                cursor.execute(params![
                    session,
                    file.path,
                    file.position.dev as i64,
                    file.position.inode as i64,
                    file.position.offset as i64,
                    file.dedupe_key,
                    t.input as i64,
                    t.cache_read as i64,
                    t.cache_write as i64,
                    t.output as i64,
                    t.reasoning as i64
                ])?;
                if file.reset {
                    forget.execute(params![session, file.path])?;
                }
                for response in file.pi_ids {
                    remember.execute(params![session, file.path, response])?;
                }
            }
        }
        tx.commit()?;
        Ok(())
    }
}

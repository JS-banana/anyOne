//! Only local-day totals, never session identifiers or titles.
use super::{Error, Store, params};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Totals {
    pub today: u32,
    pub yesterday: u32,
    pub reviewed: bool,
}

impl Store {
    /// Load on enable or a calendar change. Writes only accompany an observed
    /// completion or the first recap of the day. Keep at most two dated keys.
    pub(crate) fn companion_totals(
        &mut self,
        at_ms: i64,
        added: u32,
        review: bool,
    ) -> Result<Totals, Error> {
        let tx = self.conn.transaction()?;
        let (today, yesterday): (String, String) = tx.query_row(
            "SELECT 'companion.day.' || date(?1, 'unixepoch', 'localtime'),
                    'companion.day.' || date(?1, 'unixepoch', 'localtime', '-1 day')",
            [at_ms / 1000],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if added != 0 {
            tx.execute(
                "DELETE FROM meta WHERE key GLOB 'companion.day.*' AND key NOT IN (?1,?2)",
                params![today, yesterday],
            )?;
            tx.execute(
                "INSERT INTO meta(key,value) VALUES(?1,?2)
                 ON CONFLICT(key) DO UPDATE SET value=MIN(4294967295, value + excluded.value)",
                params![today, added],
            )?;
        }
        if review {
            tx.execute(
                "INSERT OR REPLACE INTO meta(key,value) VALUES('companion.review',?1)",
                [&today],
            )?;
        }
        let totals = tx.query_row(
            "SELECT COALESCE((SELECT CAST(value AS INTEGER) FROM meta WHERE key=?1),0),
                    COALESCE((SELECT CAST(value AS INTEGER) FROM meta WHERE key=?2),0),
                    EXISTS(SELECT 1 FROM meta WHERE key='companion.review' AND value=?1)",
            params![today, yesterday],
            |r| {
                Ok(Totals {
                    today: r.get(0)?,
                    yesterday: r.get(1)?,
                    reviewed: r.get(2)?,
                })
            },
        )?;
        tx.commit()?;
        Ok(totals)
    }
}

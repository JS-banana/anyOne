//! Only local-day totals, never session identifiers or titles.
use super::{Error, Store, params};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Totals {
    pub day: u32,
    pub today: u32,
    pub yesterday: u32,
    pub reviewed: bool,
}

impl Store {
    /// Read on enable or a calendar change. Keep at most two dated counts.
    /// The observation time, not the delivery of a batch, determines the day.
    pub(crate) fn companion_totals(
        &mut self,
        at_ms: i64,
        completions: &[i64],
    ) -> Result<Totals, Error> {
        let tx = self.conn.transaction()?;
        let (today, yesterday, day): (String, String, u32) = tx.query_row(
            "SELECT 'companion.day.' || date(?1, 'unixepoch', 'localtime'),
                    'companion.day.' || date(?1, 'unixepoch', 'localtime', '-1 day'),
                    CAST(strftime('%Y%m%d', ?1, 'unixepoch', 'localtime') AS INTEGER)",
            [at_ms / 1000],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        if !completions.is_empty() {
            let mut add = tx.prepare(
                "INSERT INTO meta(key,value) VALUES('companion.day.' || date(?1,'unixepoch','localtime'),1)
                 ON CONFLICT(key) DO UPDATE SET value=MIN(4294967295, value + 1)")?;
            for time in completions {
                add.execute([time / 1000])?;
            }
            tx.execute(
                "DELETE FROM meta WHERE key GLOB 'companion.day.*' AND key NOT IN (?1,?2)",
                params![today, yesterday],
            )?;
        }
        let totals = tx.query_row(
            "SELECT COALESCE((SELECT CAST(value AS INTEGER) FROM meta WHERE key=?1),0),
                    COALESCE((SELECT CAST(value AS INTEGER) FROM meta WHERE key=?2),0),
                    EXISTS(SELECT 1 FROM meta WHERE key='companion.review' AND value=?3)",
            params![today, yesterday, day],
            |r| {
                Ok(Totals {
                    day,
                    today: r.get(0)?,
                    yesterday: r.get(1)?,
                    reviewed: r.get(2)?,
                })
            },
        )?;
        tx.commit()?;
        Ok(totals)
    }

    pub(crate) fn mark_companion_recap(&mut self, day: u32) -> Result<(), Error> {
        self.change(
            "INSERT OR REPLACE INTO meta(key,value) VALUES('companion.review',?1)",
            [day],
        )
    }
}

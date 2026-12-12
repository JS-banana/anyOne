use super::Error;
use rusqlite::{Transaction, params};
use std::{borrow::Cow, collections::BTreeMap, fmt::Write, os::unix::ffi::OsStrExt, path::Path};

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) enum Window {
    FiveHours,
    SevenDays,
}

impl Window {
    pub(crate) const ALL: [Self; 2] = [Self::FiveHours, Self::SevenDays];

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::FiveHours => "5h",
            Self::SevenDays => "7d",
        }
    }

    fn parse(value: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|window| window.as_str() == value)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Observation {
    /// None is an explicit withdrawal. An omitted window has no Observation.
    pub used_percent: Option<f64>,
    pub resets_at_ms: Option<i64>,
    pub observed_at_ms: i64,
}

impl Observation {
    pub(crate) fn newer_than(self, previous: Option<Self>) -> bool {
        previous.is_none_or(|old| self.observed_at_ms > old.observed_at_ms)
    }
}

pub(crate) fn seconds_to_ms(seconds: i64) -> Option<i64> {
    seconds.checked_mul(1000).filter(|&value| value > 0)
}

pub(crate) type Windows = [Option<Observation>; 2];

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) struct Key {
    pub agent_kind: String,
    pub account: String,
    pub window: Window,
}

pub(crate) type Quotas = BTreeMap<Key, Observation>;

// A distinct source in the existing cache keeps the two sets of 5h/7d
// observations independent. Never append a group name to a real directory.
pub(crate) const AGY_PARTNER: &str = "agy:3p";

impl Key {
    pub fn source(&self) -> (&str, &'static str) {
        match (self.agent_kind.as_str(), self.window) {
            (AGY_PARTNER, Window::FiveHours) => ("agy", "3p-5h"),
            (AGY_PARTNER, Window::SevenDays) => ("agy", "3p-7d"),
            (kind, window) => (kind, window.as_str()),
        }
    }
}

pub(crate) fn account(directory: Option<&Path>) -> Cow<'_, str> {
    let Some(directory) = directory else {
        return Cow::Borrowed("");
    };
    if let Some(path) = directory.to_str() {
        return Cow::Borrowed(path);
    }
    // POSIX paths cannot contain a NUL. Prefix the encoding to avoid merging
    // distinct accounts with each other or with a path that is valid UTF-8.
    let mut text = String::from("\0");
    for byte in directory.as_os_str().as_bytes() {
        let _ = write!(text, "{byte:02x}");
    }
    Cow::Owned(text)
}

// The existing table requires a numeric percentage. Retain the timestamp of a
// withdrawal so older deliveries cannot resurrect it, even after a restart.
// Older clients see an already expired observation.
const WITHDRAWN: f64 = -1.0;

pub(super) fn load(tx: &Transaction<'_>) -> Result<Quotas, Error> {
    let mut quotas = Quotas::new();
    let mut query = tx.prepare(
        "SELECT agent_kind, account, window, used_percent, resets_at, observed_at FROM quotas",
    )?;
    let mut rows = query.query([])?;
    while let Some(row) = rows.next()? {
        let window = Window::parse(row.get_ref(2)?.as_str().map_err(|_| Error::InvalidData)?)
            .ok_or(Error::InvalidData)?;
        let value: f64 = row.get(3)?;
        let used_percent = (value != WITHDRAWN).then_some(value);
        quotas.insert(
            Key {
                agent_kind: row.get(0)?,
                account: row.get(1)?,
                window,
            },
            Observation {
                used_percent,
                resets_at_ms: if used_percent.is_some() {
                    row.get(4)?
                } else {
                    None
                },
                observed_at_ms: row.get(5)?,
            },
        );
    }
    Ok(quotas)
}

pub(super) fn save(tx: &Transaction<'_>, quotas: &Quotas) -> Result<(), Error> {
    if quotas.is_empty() {
        return Ok(());
    }
    let mut statement = tx.prepare(
        "INSERT INTO quotas (agent_kind, account, window, used_percent, resets_at, observed_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT (agent_kind, account, window) DO UPDATE SET
             used_percent = excluded.used_percent, resets_at = excluded.resets_at,
             observed_at = excluded.observed_at WHERE excluded.observed_at > quotas.observed_at",
    )?;
    for (key, observation) in quotas {
        let (used, resets_at) = match observation.used_percent {
            Some(value) => (value, observation.resets_at_ms),
            None => (WITHDRAWN, Some(observation.observed_at_ms)),
        };
        statement.execute(params![
            key.agent_kind,
            key.account,
            key.window.as_str(),
            used,
            resets_at,
            observation.observed_at_ms
        ])?;
    }
    Ok(())
}

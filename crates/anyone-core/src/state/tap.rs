#[cfg(test)]
#[path = "../../../anyone/src/deliver.rs"]
mod deliver;
#[cfg(test)]
#[path = "../../../anyone/src/ingest.rs"]
mod ingest;
#[path = "../../../anyone/src/payload.rs"]
mod payload;

use super::{
    Uuid,
    model::{Session, uuid_text},
};
use crate::{
    agents::usage::iso_timestamp,
    store::{
        self,
        quotas::{Observation, Windows, seconds_to_ms},
    },
};
use payload::{AgyReset, AgyWindow, ClaudeEffort, Delivery, Fields, VERSION};
use std::{
    fs::{self, File, Metadata},
    io::Read,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

const MAX_DELIVERY: u64 = 16 * 1024;

pub(super) fn supported(kind: &str) -> bool {
    matches!(kind, "claude" | "agy")
}

fn directory(home: &Path) -> Option<PathBuf> {
    // SAFETY: getuid takes no arguments and has no preconditions.
    let uid = unsafe { libc::getuid() };
    let run = home.join("run");
    let metadata = fs::symlink_metadata(&run).ok()?;
    if !metadata.is_dir() || metadata.uid() != uid {
        return None;
    }
    let tap = run.join("tap");
    let metadata = fs::symlink_metadata(&tap).ok()?;
    (metadata.is_dir() && metadata.uid() == uid && metadata.mode() & 0o077 == 0).then_some(tap)
}

fn file_path(home: &Path, uuid: Uuid) -> Option<PathBuf> {
    Some(directory(home)?.join(format!("{}.json", uuid_text(&uuid))))
}

pub(super) fn remove(home: &Path, uuid: Uuid) {
    if let Some(path) = file_path(home, uuid) {
        let _ = fs::remove_file(path);
    }
}

pub(super) fn remove_orphans(home: &Path, sessions: &[Session]) {
    let Some(entries) = directory(home).and_then(|tap| fs::read_dir(tap).ok()) else {
        return;
    };
    let now = SystemTime::now();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let orphan = name
            .strip_suffix(".json")
            .and_then(parse_uuid)
            .is_some_and(|uuid| !sessions.iter().any(|session| session.uuid == uuid));
        let stale_scratch = is_scratch(name)
            && entry.metadata().ok().is_some_and(|metadata| {
                metadata.is_file()
                    && metadata
                        .modified()
                        .ok()
                        .and_then(|modified| now.duration_since(modified).ok())
                        .is_some_and(|age| age > Duration::from_secs(60))
            });
        if orphan || stale_scratch {
            let _ = fs::remove_file(entry.path());
        }
    }
}

fn parse_uuid(value: &str) -> Option<Uuid> {
    Uuid::new(value.as_bytes().try_into().ok()?)
}

fn is_scratch(name: &str) -> bool {
    let Some((id, pid)) = name
        .strip_prefix('.')
        .and_then(|name| name.strip_suffix(".tmp"))
        .and_then(|name| name.split_once('.'))
    else {
        return false;
    };
    parse_uuid(id).is_some_and(|uuid| uuid_text(&uuid) == id)
        && pid
            .parse::<u32>()
            .is_ok_and(|value| value != 0 && value.to_string() == pid)
}

#[derive(Default)]
pub(super) struct TapQuotas {
    pub primary: Windows,
    pub agy_partner: Windows,
}

#[derive(Default)]
pub(super) struct TapFile {
    modified: Option<SystemTime>,
    #[cfg(test)]
    pub(super) probes: usize,
    #[cfg(test)]
    pub(super) reads: usize,
}

impl TapFile {
    fn read(&mut self, home: &Path, uuid: Uuid) -> Option<Delivery> {
        #[cfg(test)]
        {
            self.probes += 1;
        }
        let path = file_path(home, uuid)?;
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(_) => {
                self.modified = None;
                return None;
            }
        };
        // SAFETY: getuid takes no arguments and has no preconditions.
        let uid = unsafe { libc::getuid() };
        let valid = |m: &Metadata| {
            m.is_file() && m.uid() == uid && m.mode() & 0o777 == 0o600 && m.len() <= MAX_DELIVERY
        };
        if !valid(&metadata) || Some(metadata.modified().ok()?) == self.modified {
            return None;
        }
        let file = File::options()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)
            .ok()?;
        let metadata = file.metadata().ok()?;
        if !valid(&metadata) {
            return None;
        }
        let modified = metadata.modified().ok()?;
        if self.modified == Some(modified) {
            return None;
        }
        #[cfg(test)]
        {
            self.reads += 1;
        }
        let mut bytes = Vec::with_capacity(metadata.len() as usize);
        file.take(MAX_DELIVERY + 1).read_to_end(&mut bytes).ok()?;
        self.modified = Some(modified);
        if bytes.len() as u64 > MAX_DELIVERY {
            return None;
        }
        serde_json::from_slice(&bytes).ok()
    }

    pub(super) fn observe(
        &mut self,
        home: &Path,
        uuid: Uuid,
        row: &mut store::Session,
    ) -> (TapQuotas, bool) {
        let mut windows = TapQuotas::default();
        let Some(delivery) = self.read(home, uuid) else {
            return (windows, false);
        };
        let at = delivery.at_ms;
        if delivery.v != VERSION
            || at <= 0
            || row.dispatched_at.is_some_and(|time| at < time / 1000)
        {
            return (windows, false);
        }
        let observation = |used_percent, resets_at_ms| Observation {
            used_percent,
            resets_at_ms,
            observed_at_ms: at,
        };
        let (model, effort, cost) = match (row.agent_kind.as_str(), delivery.fields) {
            ("claude", Fields::Claude(fields)) => {
                // The delivery path is keyed by our UUID, while Claude's
                // status line names the conversation passed to --session-id
                // or --resume. Do not infer this relationship for agy.
                if let (Some(bound), Some(reported)) = (&row.vendor_session_id, &fields.session_id)
                    && bound != reported
                {
                    return (windows, false);
                }
                if let Some(limits) = fields.rate_limits {
                    windows.primary = [limits.five_hour, limits.seven_day].map(|window| {
                        let window = window?;
                        let used = window
                            .used_percentage
                            .filter(|percent| (0.0..=100.0).contains(percent))?;
                        Some(observation(
                            Some(used),
                            window.resets_at.and_then(seconds_to_ms),
                        ))
                    });
                }
                let cost = fields
                    .cost
                    .map(|cost| cost.total_cost_usd)
                    .filter(|cost| *cost >= 0.0);
                let effort = fields.effort.map(|effort| match effort {
                    ClaudeEffort::Level { level } | ClaudeEffort::Text(level) => level,
                });
                (fields.model.map(|model| model.id), effort, cost)
            }
            ("agy", Fields::Agy(fields)) => {
                if let Some(quota) = fields.quota {
                    let read_window = |window: Option<AgyWindow>| {
                        let window = window?;
                        if window.disabled {
                            return Some(observation(None, None));
                        }
                        let remaining = window
                            .remaining_fraction
                            .filter(|fraction| (0.0..=1.0).contains(fraction))?;
                        let resets = match window.reset_time {
                            Some(AgyReset::UnixSeconds(seconds)) => seconds_to_ms(seconds),
                            Some(AgyReset::Iso8601(text)) => {
                                iso_timestamp(&text).filter(|&time| time > 0)
                            }
                            None => None,
                        };
                        Some(observation(Some((1.0 - remaining) * 100.0), resets))
                    };
                    windows.primary = [quota.five_hour, quota.seven_day].map(read_window);
                    windows.agy_partner =
                        [quota.partner_five_hour, quota.partner_seven_day].map(read_window);
                }
                (fields.model, fields.effort, None)
            }
            _ => return (windows, false),
        };
        if row.tap_observed_at.is_some_and(|prev| at < prev) {
            return (windows, false);
        }
        let model_changed = model.is_some() && row.tap_model != model;
        let mut changed =
            row.tap_observed_at != Some(at) || (cost.is_some() && row.cost_usd != cost);
        if let Some(model) = model {
            changed |= model_changed || row.tap_model_at_ms != Some(at);
            row.tap_model = Some(model);
            row.tap_model_at_ms = Some(at);
        }
        if model_changed || effort.is_some() {
            changed |= row.observed_effort != effort;
            row.observed_effort = effort;
        }
        row.cost_usd = cost.or(row.cost_usd);
        row.tap_observed_at = Some(at);
        (windows, changed)
    }
}

#[cfg(test)]
pub(super) fn deliver_stdin(home: &Path, id: &str, agy: bool, input: &[u8], at_ms: i64) {
    let json = serde_json::from_slice(input).unwrap();
    let fields = ingest::fields(agy, &json).unwrap();
    let delivery = Delivery {
        v: VERSION,
        at_ms,
        fields,
    };
    deliver::write(home, id, &delivery).unwrap();
}

use super::{
    model::{Session, db_path},
    *,
};
use crate::{
    agents::{self, AgentKind, VendorSession},
    observe,
};
use std::{collections::BTreeSet, time::Duration};

const PROBE_DELAYS_MS: [u64; 4] = [200, 500, 1500, 4000];

#[derive(Default)]
pub(super) struct VendorLookup {
    due: BTreeSet<Instant>,
    // An agy log has no per-record conversation ID. Its exit-time
    // directory fallback can never grant access to message bodies.
    pub(super) live_agy: Option<(i64, agents::lines::Position)>,
}

fn agy_proof(row: &store::Session, vendor: &str) -> Option<(i64, agents::lines::Position)> {
    let dispatched = row.dispatched_at?;
    let process = observe::processes::Fingerprint {
        pid: row.pid?.try_into().ok()?,
        started_at: row.pid_started_at?,
    };
    let path = row
        .vendor_data_dir
        .as_ref()?
        .canonicalize()
        .ok()?
        .join("conversations")
        .join(format!("{vendor}.db"));
    let file = observe::processes::primary_database(
        process,
        &path,
        Instant::now() + Duration::from_millis(12),
    )?;
    let meta = std::fs::symlink_metadata(&path).ok()?;
    let position = agents::lines::Position {
        dev: file.device,
        inode: file.inode,
        offset: 0,
    };
    let created = meta
        .created()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_micros();
    (position.matches(&meta) && created >= u128::try_from(dispatched).ok()?)
        .then_some((dispatched, position))
}

fn claimed(peers: &[store::VendorPeer], binding: &VendorSession) -> bool {
    peers.iter().any(|peer| {
        peer.vendor_id.as_deref() == Some(binding.id.as_str())
            || peer
                .path
                .as_deref()
                .zip(binding.transcript_path.as_deref())
                .is_some_and(|(path, candidate)| Path::new(path) == candidate)
    })
}

impl Session {
    pub(super) fn display_title(&self) -> Option<&str> {
        self.row.title.as_deref().or_else(|| {
            self.uses_terminal_title()
                .then_some(self.terminal_title.as_deref())
                .flatten()
        })
    }

    fn uses_terminal_title(&self) -> bool {
        self.row.agent_kind == "shell"
            || (self.row.agent_kind == "codex" && self.row.transcript_path.is_none())
    }

    pub(super) fn needs_vendor_lookup(&self) -> bool {
        self.row.agent_kind != "shell"
            && (self.row.vendor_session_id.is_none()
                || (matches!(self.row.agent_kind.as_str(), "claude" | "pi")
                    && self.row.transcript_path.is_none()))
    }

    pub(super) fn schedule_vendor_lookup(&mut self, from: Instant) {
        if self.needs_vendor_lookup() && !self.ended() && !self.row.closing {
            self.vendor_lookup
                .due
                .extend(PROBE_DELAYS_MS.map(|ms| from + Duration::from_millis(ms)));
        }
    }
}

impl State {
    pub(super) fn update_terminal_title(&mut self, index: usize, summary: &Summary) {
        let s = &mut self.sessions[index];
        let raw = summary.title.as_str();
        if !s.uses_terminal_title()
            || s.row.title.is_some()
            || s.terminal_title.as_deref() == Some(raw)
        {
            return;
        }
        if s.row.agent_kind == "shell" {
            // Replay has only the final title, not its owner. Keep the
            // previous prompt (or the default) if a program reported status.
            // Live summaries may also repeat the cached title after exit.
            let accept = if summary.replay_baseline {
                !summary.seen_program_status
            } else {
                summary.title_updated && s.foreground_agent().is_none()
            };
            if !accept {
                return;
            }
        }
        let title = agents::cleaned_title(raw);
        if s.terminal_title != title {
            s.terminal_title = title;
            self.push.pending = true;
        }
    }

    pub(super) fn vendor_deadline(&self) -> Option<Instant> {
        self.sessions
            .iter()
            .filter_map(|s| s.vendor_lookup.due.first().copied())
            .min()
    }

    pub(super) fn tick_vendor_lookup(&mut self, now: Instant) {
        for index in 0..self.sessions.len() {
            let lookup = &mut self.sessions[index].vendor_lookup;
            if lookup.due.first().is_some_and(|&due| due <= now) {
                // One observation satisfies rounds whose deadlines coincide.
                lookup.due.retain(|&due| due > now);
                if let Err(error) = self.lookup_vendor(index, false) {
                    self.warn(error);
                }
                #[cfg(test)]
                if self.sessions[index].vendor_lookup.due.is_empty() {
                    (self.events)(Event::VendorRoundDrained(self.sessions[index].uuid));
                }
            }
        }
    }

    pub(super) fn stop_vendor_lookup(&mut self, index: usize) {
        self.sessions[index].vendor_lookup = VendorLookup::default();
    }

    pub(super) fn lookup_vendor_on_exit(&mut self, index: usize) {
        let s = &mut self.sessions[index];
        s.vendor_lookup.due.clear();
        if !s.ended()
            && let Err(error) = self.lookup_vendor(index, true)
        {
            self.warn(error);
        }
    }

    pub(super) fn seed_vendor_id(&mut self, index: usize) -> Result<(), Error> {
        let s = &self.sessions[index];
        if matches!(s.row.agent_kind.as_str(), "claude" | "pi") && s.row.vendor_session_id.is_none()
        {
            self.bind_vendor(
                index,
                VendorSession {
                    id: s.row.id.clone(),
                    transcript_path: None,
                },
            )?;
        }
        Ok(())
    }

    pub(super) fn lookup_vendor(&mut self, index: usize, exiting: bool) -> Result<(), Error> {
        let s = &self.sessions[index];
        let Some(directory) = s.row.vendor_data_dir.as_deref() else {
            return Ok(());
        };
        if !s.needs_vendor_lookup() {
            return Ok(());
        }
        let row = &s.row;
        let known_id = matches!(
            AgentKind::parse(&row.agent_kind),
            Some(AgentKind::Claude | AgentKind::Pi)
        );
        let found = if exiting {
            // An unrelated CLI or shell command can leave the only new
            // rollout in this directory. Exit alone cannot prove ownership.
            if row.agent_kind == "codex" {
                return Ok(());
            }
            let Some(since) = row.dispatched_at else {
                return Ok(());
            };
            if known_id {
                agents::scan_vendor_in_directory(row, directory, |_| true)
            } else {
                let peers = self.store.vendor_peers(&row.id, &row.agent_kind)?;
                // An overlapping, unbound peer could have written the only
                // candidate. A file held open by our verified PID remains proof.
                if peers.iter().any(|peer| {
                    peer.vendor_id.is_none()
                        && peer.ended_at.is_none_or(|end| end >= since / 1000)
                        && agents::same_cwd(&peer.cwd, &row.cwd)
                }) {
                    return Ok(());
                }
                agents::scan_vendor_in_directory(row, directory, |binding| {
                    !claimed(&peers, binding)
                })
            }
        } else if known_id {
            agents::scan_vendor_in_directory(row, directory, |_| true)
        } else if let (Some(pid), Some(started)) = (row.pid, row.pid_started_at) {
            let pid = pid as i32;
            let same_process =
                || matches!(observe::start_time(pid), Ok(Some(time)) if time == started);
            if !same_process() {
                return Ok(());
            }
            agents::probe_vendor_in_directory(row, pid, directory)?.filter(|_| same_process())
        } else {
            None
        };
        if let Some(found) = found {
            if row.agent_kind == "codex"
                && claimed(&self.store.vendor_peers(&row.id, &row.agent_kind)?, &found)
            {
                return Ok(());
            }
            let proof = if !exiting
                && row.agent_kind == "agy"
                && self
                    .store
                    .vendor_peers(&row.id, &row.agent_kind)
                    .is_ok_and(|peers| !claimed(&peers, &found))
            {
                agy_proof(row, &found.id)
            } else {
                None
            };
            self.bind_vendor(index, found)?;
            if self.sessions[index].row.agent_kind == "agy" {
                let vendor = self.sessions[index].row.vendor_session_id.clone();
                for (i, peer) in self.sessions.iter_mut().enumerate() {
                    if peer.row.agent_kind == "agy" && peer.row.vendor_session_id == vendor {
                        peer.vendor_lookup.live_agy = if index == i { proof } else { None };
                    }
                }
                self.push.pending = true;
            }
        }
        Ok(())
    }

    pub(super) fn bind_vendor(&mut self, index: usize, found: VendorSession) -> Result<(), Error> {
        let path = found.transcript_path.as_deref().map(db_path).transpose()?;
        let path_changed = self.sessions[index].row.transcript_path.as_deref() != path;
        if path_changed {
            self.save_transcript(index, Instant::now())?;
        }
        let s = &mut self.sessions[index];
        if s.row.vendor_session_id.as_deref() != Some(&found.id) || path_changed {
            self.store
                .bind_vendor_session(&s.row.id, Some(&found.id), path)?;
            s.row.vendor_session_id = Some(found.id);
            s.row.transcript_path = path.map(str::to_owned);
        }
        if !s.needs_vendor_lookup() {
            s.vendor_lookup.due.clear();
        }
        if path_changed {
            s.title_scan = agents::TitleScan::default();
            self.push.pending = true;
            self.transcript_binding_changed(index, Instant::now());
        }
        Ok(())
    }
}

#[cfg(test)]
#[test]
fn binding_cancels_pending_vendor_rounds() {
    let temp = crate::test_support::temp();
    let home = temp.path().join("home");
    let (mut store, _) = store::Store::open_at(&home).unwrap();
    let project = crate::test_support::project(&mut store, &home, "lookup", "Lookup");
    let uuid = crate::test_support::uuid();
    commands::insert_session(
        &mut store,
        uuid,
        project,
        &home,
        store::SessionLaunch::Profile(2),
        Lifecycle::Starting,
        None,
    )
    .unwrap();
    let rows = store.load().unwrap();
    let runtime = Arc::new(Runtime::start(Box::new(|_, _| {}), None, Some(home.clone())).unwrap());
    let mut state = State::new(
        store,
        rows,
        runtime,
        Arc::default(),
        home.clone(),
        Arc::new(|_| {}),
    );
    let from = Instant::now();
    state.sessions[0].schedule_vendor_lookup(from);
    assert_eq!(
        state.sessions[0]
            .vendor_lookup
            .due
            .iter()
            .map(|due| (*due - from).as_millis())
            .collect::<Vec<_>>(),
        [200, 500, 1500, 4000],
    );
    state.sessions[0].schedule_vendor_lookup(from + Duration::from_millis(20));
    assert_eq!(state.sessions[0].vendor_lookup.due.len(), 8);
    state
        .bind_vendor(
            0,
            VendorSession {
                id: "bound".into(),
                transcript_path: Some(home.join("bound.jsonl")),
            },
        )
        .unwrap();
    state.sessions[0].schedule_vendor_lookup(from + Duration::from_secs(30));
    assert!(state.sessions[0].vendor_lookup.due.is_empty());
}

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

    fn needs_vendor_lookup(&self) -> bool {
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
    pub(super) fn update_terminal_title(&mut self, index: usize, raw: &str) {
        let s = &mut self.sessions[index];
        if !s.uses_terminal_title()
            || s.row.title.is_some()
            || s.terminal_title.as_deref() == Some(raw)
        {
            return;
        }
        let title = agents::cleaned_title(raw);
        if s.terminal_title != title {
            s.terminal_title = title;
            self.push.pending = true;
        }
    }

    pub(super) fn read_title(&mut self, index: usize) {
        let s = &mut self.sessions[index];
        if s.row.title_is_manual || s.row.title.is_some() || s.title_scan.is_finished() {
            return;
        }
        if let (Some(path), Some(kind)) = (
            s.row.transcript_path.as_deref(),
            AgentKind::parse(&s.row.agent_kind),
        ) && let Some(title) = s.title_scan.read(kind, Path::new(path))
        {
            match self.store.set_session_title(&s.row.id, Some(&title), false) {
                Ok(()) => {
                    s.row.title = Some(title);
                    self.push.pending = true;
                }
                Err(error) => {
                    s.title_scan = agents::TitleScan::default();
                    self.warn(error.into());
                }
            }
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

    fn lookup_vendor(&mut self, index: usize, exiting: bool) -> Result<(), Error> {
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
                    !peers.iter().any(|peer| {
                        peer.vendor_id.as_deref() == Some(binding.id.as_str())
                            || peer
                                .path
                                .as_deref()
                                .zip(binding.transcript_path.as_deref())
                                .is_some_and(|(path, candidate)| Path::new(path) == candidate)
                    })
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
            agents::probe_vendor_in_directory(row, pid, directory)
                .ok()
                .flatten()
                .filter(|_| same_process())
        } else {
            None
        };
        if let Some(found) = found {
            self.bind_vendor(index, found)?;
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
            self.read_title(index);
        }
        Ok(())
    }
}

#[cfg(test)]
#[test]
fn binding_cancels_pending_vendor_rounds() {
    let temp = io::test_support::temp();
    let home = temp.path().join("home");
    let (mut store, _) = store::Store::open_at(&home).unwrap();
    let project = store
        .insert_project(&store::ProjectFields {
            key: "lookup".into(),
            name: "Lookup".into(),
            root_path: home.to_str().unwrap().into(),
            git_common_dir: None,
            sort_order: 0,
            created_at: 1,
        })
        .unwrap();
    let uuid = io::new_uuid().unwrap();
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

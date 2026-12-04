//! Bounded process-tree snapshots for PTY teardown.
use std::collections::{HashMap, HashSet, VecDeque};
use std::io;
use std::mem::MaybeUninit;

use libc::{c_int, c_void, pid_t};

const MAX_PROCESSES: usize = 4096;
const MAX_DEPTH: usize = 64;
// XNU PID_MAX is 99999. Leave room for every PID in a single enumeration,
// even if the process count changes during the call.
const PID_SLOTS: usize = 100_000;
// Darwin SDK sys/proc_info.h.
const PROC_FLAG_TRACED: u32 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct Identity {
    pub pid: pid_t,
    started_at: (u64, u64),
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Process {
    pub identity: Identity,
    pub pgid: pid_t,
    ppid: pid_t,
    flags: u32,
}

impl Process {
    pub fn read(pid: pid_t) -> io::Result<Option<Self>> {
        if pid <= 1 {
            return Ok(None);
        }
        let mut info = MaybeUninit::<libc::proc_bsdinfo>::uninit();
        let size = size_of_val(&info) as c_int;
        // SAFETY: PROC_PIDTBSDINFO takes writable storage for one proc_bsdinfo.
        let count = unsafe {
            libc::proc_pidinfo(
                pid,
                libc::PROC_PIDTBSDINFO,
                0,
                info.as_mut_ptr().cast(),
                size,
            )
        };
        if count == 0 {
            let error = io::Error::last_os_error();
            return if error.raw_os_error() == Some(libc::ESRCH) {
                Ok(None)
            } else {
                Err(error)
            };
        }
        if count != size {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        // SAFETY: libproc reported initializing the entire structure.
        let info = unsafe { info.assume_init() };
        Ok(Some(Self {
            identity: Identity {
                pid,
                started_at: (info.pbi_start_tvsec, info.pbi_start_tvusec),
            },
            pgid: info.pbi_pgid as pid_t,
            ppid: info.pbi_ppid as pid_t,
            flags: info.pbi_flags,
        }))
    }

    fn traced(self) -> bool {
        self.flags & PROC_FLAG_TRACED != 0
    }
}

fn list_pids(list: impl FnOnce(*mut c_void, c_int) -> c_int) -> io::Result<Vec<pid_t>> {
    let mut pids = Vec::<pid_t>::with_capacity(PID_SLOTS);
    // SAFETY: libproc returns zero both for an empty list and on error. Clear
    // this thread's errno so only an error from the current call is observed.
    unsafe { *libc::__error() = 0 };
    let count = list(
        pids.as_mut_ptr().cast(),
        (PID_SLOTS * size_of::<pid_t>()) as c_int,
    );
    if count <= 0 {
        let error = io::Error::last_os_error();
        if count < 0 || error.raw_os_error().is_some_and(|errno| errno != 0) {
            return Err(error);
        }
    }
    if count as usize > PID_SLOTS {
        return Err(io::ErrorKind::InvalidData.into());
    }
    // SAFETY: both list wrappers return the number of whole PIDs written.
    unsafe { pids.set_len(count as usize) };
    Ok(pids)
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum GroupStatus {
    Present,
    Gone,
    Unverified,
    QueryFailed,
    DeliveryFailed,
}

impl GroupStatus {
    pub fn done(&self) -> bool {
        matches!(self, Self::Gone | Self::Unverified)
    }

    pub fn failed(&self) -> bool {
        matches!(self, Self::QueryFailed | Self::DeliveryFailed)
    }
}

pub(super) fn signal_process_group(pgid: pid_t, signal: c_int) -> GroupStatus {
    if pgid <= 1 {
        return GroupStatus::Unverified;
    }
    // SAFETY: pgid > 1 makes the negative PID address just this process group.
    if unsafe { libc::kill(-pgid, signal) } == 0 {
        return GroupStatus::Present;
    }
    match io::Error::last_os_error().raw_os_error() {
        Some(libc::ESRCH) => GroupStatus::Gone,
        _ if signal == 0 => GroupStatus::QueryFailed,
        _ => GroupStatus::DeliveryFailed,
    }
}

#[derive(Default)]
pub(super) struct Group {
    members: HashSet<Identity>,
    sent: c_int,
}

impl Group {
    /// Called while the root is waitable but still owns its PID.
    pub fn remember_root_members(&mut self, pgid: pid_t) -> io::Result<bool> {
        let pids = list_pids(|buffer, size| {
            // SAFETY: list_pids provides writable PID storage of size bytes.
            unsafe { libc::proc_listpgrppids(pgid, buffer, size) }
        })?;
        let mut result = Ok(pids.len() > MAX_PROCESSES);
        for pid in pids
            .into_iter()
            .filter(|&pid| pid != pgid)
            .take(MAX_PROCESSES)
        {
            match Process::read(pid) {
                Ok(Some(p)) if p.pgid == pgid && !p.traced() => {
                    self.members.insert(p.identity);
                }
                Err(error) => result = Err(error),
                _ => (),
            }
        }
        result
    }

    pub fn operate(&mut self, pgid: pid_t, signal: c_int, pinned: bool) -> GroupStatus {
        self.with_group(pgid, signal, pinned, Process::read, signal_process_group)
    }

    fn with_group(
        &mut self,
        pgid: pid_t,
        signal: c_int,
        pinned: bool,
        mut read: impl FnMut(pid_t) -> io::Result<Option<Process>>,
        mut send: impl FnMut(pid_t, c_int) -> GroupStatus,
    ) -> GroupStatus {
        if signal != 0 && self.sent == signal {
            return GroupStatus::Present;
        }
        if !pinned {
            let mut query_failed = false;
            let verified = self.members.iter().any(|member| match read(member.pid) {
                Ok(Some(p)) => p.identity == *member && p.pgid == pgid && !p.traced(),
                Ok(None) => false,
                Err(_) => {
                    query_failed = true;
                    false
                }
            });
            if !verified {
                // A zero signal does not target a process, even if the ID was
                // recycled. It can settle a disappeared group despite a read error.
                return match (query_failed, send(pgid, 0)) {
                    (_, GroupStatus::Gone) => GroupStatus::Gone,
                    // On Darwin a last exiting member can disappear from
                    // PID info before the group probe starts returning ESRCH.
                    (true, _) | (_, GroupStatus::QueryFailed) => GroupStatus::QueryFailed,
                    (false, _) => GroupStatus::Unverified,
                };
            }
        }
        // Darwin does not bind kill(-pgid) to the identity just read. The
        // last member can exit and the number be recycled between calls.
        // Group delivery also reaches members forked after verification.
        let status = send(pgid, signal);
        if signal != 0 && status == GroupStatus::Present {
            self.sent = signal;
        }
        status
    }
}

#[derive(Default)]
pub(super) struct Descendants {
    records: HashMap<Identity, usize>,
    groups: HashMap<pid_t, Group>,
    pub truncated: bool,
}

impl Descendants {
    #[cfg(test)]
    pub(super) fn records_len(&self) -> usize {
        self.records.len()
    }

    pub fn has_groups(&self) -> bool {
        !self.groups.is_empty()
    }

    pub fn operate(&mut self, signal: c_int, mut report: impl FnMut(&GroupStatus)) {
        self.groups.retain(|&pgid, group| {
            let status = group.operate(pgid, signal, false);
            report(&status);
            !status.done()
        });
    }

    /// The root PID is supplied only while an unreaped child pins it. Keep
    /// the other identities across scans so reparenting does not lose them.
    pub fn refresh(&mut self, root_pgid: pid_t, root: Option<pid_t>) -> io::Result<usize> {
        if root.is_none() && self.records.is_empty() {
            return Ok(0);
        }
        let pids = list_pids(|buffer, size| {
            // SAFETY: list_pids provides writable PID storage of size bytes.
            unsafe { libc::proc_listallpids(buffer, size) }
        })?;
        let count = pids.len();
        let mut snapshot = HashMap::with_capacity(count);
        let mut failed = HashSet::new();
        for pid in pids {
            match Process::read(pid) {
                Ok(Some(process)) => {
                    snapshot.insert(pid, process);
                }
                Ok(None) => (),
                Err(_) => {
                    failed.insert(pid);
                }
            }
        }
        let mut relevant_failure = root.is_some_and(|pid| failed.contains(&pid))
            || self.records.keys().any(|id| failed.contains(&id.pid));
        let live = self.walk(root, &snapshot, |parent| match Process::read(parent.pid) {
            Ok(Some(p)) => p.identity == parent && !p.traced(),
            Ok(None) => false,
            Err(_) => {
                relevant_failure = true;
                false
            }
        });
        self.update_groups(root_pgid, &live);
        if relevant_failure {
            Err(io::Error::other("could not query a session process"))
        } else {
            Ok(count)
        }
    }

    fn walk(
        &mut self,
        root: Option<pid_t>,
        snapshot: &HashMap<pid_t, Process>,
        mut verify_parent: impl FnMut(Identity) -> bool,
    ) -> HashMap<pid_t, Process> {
        let mut children: HashMap<pid_t, Vec<Process>> = HashMap::new();
        for &p in snapshot.values().filter(|p| !p.traced()) {
            // A debugger can temporarily appear to be the tracee's parent.
            // Never admit the tracee or follow edges through its subtree.
            children.entry(p.ppid).or_default().push(p);
        }
        let mut frontier = VecDeque::new();
        if let Some(p) = root
            .and_then(|pid| snapshot.get(&pid))
            .filter(|p| !p.traced())
        {
            frontier.push_back((*p, 0));
        }
        for (&id, &depth) in &self.records {
            if let Some(p) = snapshot
                .get(&id.pid)
                .filter(|p| p.identity == id && !p.traced())
            {
                frontier.push_back((*p, depth));
            }
        }

        let mut live = HashMap::new();
        while let Some((parent, depth)) = frontier.pop_front() {
            let pid = parent.identity.pid;
            if depth != 0 {
                live.insert(pid, parent);
            }
            let Some(children) = children.get(&pid) else {
                continue;
            };
            let new = children
                .iter()
                .filter(|child| !self.records.contains_key(&child.identity));
            if new.clone().next().is_none() {
                continue;
            }
            if depth == MAX_DEPTH || self.records.len() == MAX_PROCESSES {
                self.truncated = true;
                continue;
            }
            // The numeric PPID in a snapshot is insufficient if its original
            // parent exited and its PID was recycled while we read the table.
            if !verify_parent(parent.identity) {
                continue;
            }
            for child in children {
                if self.records.contains_key(&child.identity) {
                    continue;
                }
                if self.records.len() == MAX_PROCESSES {
                    self.truncated = true;
                    break;
                }
                self.records.insert(child.identity, depth + 1);
                frontier.push_back((*child, depth + 1));
            }
        }
        live
    }

    fn update_groups(&mut self, root_pgid: pid_t, live: &HashMap<pid_t, Process>) {
        let anchored: HashSet<_> = self
            .groups
            .iter()
            .filter_map(|(&pgid, group)| {
                group
                    .members
                    .iter()
                    .any(|member| {
                        live.get(&member.pid)
                            .is_some_and(|p| p.identity == *member && p.pgid == pgid)
                    })
                    .then_some(pgid)
            })
            .collect();
        for process in live.values() {
            let pgid = process.pgid;
            if pgid <= 1 || pgid == root_pgid {
                continue;
            }
            if !anchored.contains(&pgid) {
                let Some(leader) = live.get(&pgid) else {
                    continue;
                };
                // An entirely new incarnation must not inherit a sent signal.
                if let Some(group) = self.groups.get(&pgid)
                    && !group.members.contains(&leader.identity)
                {
                    self.groups.remove(&pgid);
                }
            }
            self.groups
                .entry(pgid)
                .or_default()
                .members
                .insert(process.identity);
        }
    }
}

#[cfg(test)]
mod tests;

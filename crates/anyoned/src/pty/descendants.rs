//! Bounded process-tree snapshots for explicit PTY teardown.
use std::collections::{HashMap, VecDeque};
use std::mem::MaybeUninit;

use libc::pid_t;

use super::signal_process_group;

const MAX_PROCESSES: usize = 4096;
const MAX_DEPTH: usize = 64;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Identity {
    pub pid: pid_t,
    started_at: (u64, u64),
}

#[derive(Clone, Copy)]
pub(super) struct Process {
    pub identity: Identity,
    pub pgid: pid_t,
    ppid: pid_t,
}

impl Process {
    pub fn read(pid: pid_t) -> Option<Self> {
        if pid <= 1 {
            return None;
        }
        let mut info = MaybeUninit::<libc::proc_bsdinfo>::uninit();
        let size = size_of_val(&info) as libc::c_int;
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
        if count != size {
            return None;
        }
        // SAFETY: libproc reported initializing the entire structure.
        let info = unsafe { info.assume_init() };
        Some(Self {
            identity: Identity {
                pid,
                started_at: (info.pbi_start_tvsec, info.pbi_start_tvusec),
            },
            pgid: info.pbi_pgid as pid_t,
            ppid: info.pbi_ppid as pid_t,
        })
    }
}

#[derive(Default)]
pub(super) struct Descendants {
    records: HashMap<pid_t, (Process, usize)>,
    groups: HashMap<pid_t, Vec<Identity>>,
    truncated: bool,
    reported: bool,
}

impl Descendants {
    pub fn groups_alive(&mut self) -> bool {
        self.groups
            .retain(|&pgid, members| signal_process_group(pgid, 0) && has_member(pgid, members));
        !self.groups.is_empty()
    }

    pub fn has_groups(&self) -> bool {
        !self.groups.is_empty()
    }

    pub fn signal_groups(&mut self, root_pgid: pid_t, root: Option<pid_t>, signal: libc::c_int) {
        let live = self.refresh(root);
        let mut previous = std::mem::take(&mut self.groups);
        previous.retain(|&pgid, members| {
            members.iter().any(|member| {
                live.get(&member.pid)
                    .is_some_and(|now| now.identity == *member && now.pgid == pgid)
            })
        });
        for process in live.values() {
            let pgid = process.pgid;
            // Admit only a descendant's own group, or one already anchored
            // by a known member even after its leader has gone.
            if pgid > 1
                && pgid != root_pgid
                && (live.contains_key(&pgid) || previous.contains_key(&pgid))
            {
                self.groups.entry(pgid).or_default().push(process.identity);
            }
        }
        self.signal_tracked_groups(signal);
    }

    fn signal_tracked_groups(&mut self, signal: libc::c_int) {
        self.groups.retain(|&pgid, members| {
            // Check again immediately before kill: the scan can be stale.
            has_member(pgid, members) && signal_process_group(pgid, signal)
        });
    }

    /// `root` is only supplied while the PTY owns its unreaped child PID.
    /// Keep the other identities across scans so reparenting does not lose them.
    pub fn refresh(&mut self, root: Option<pid_t>) -> HashMap<pid_t, Process> {
        let mut frontier = VecDeque::new();
        if let Some(root) = root.and_then(Process::read) {
            frontier.push_back((root, 0));
        }
        for &(record, depth) in self.records.values() {
            if let Some(current) = Process::read(record.identity.pid)
                .filter(|current| current.identity == record.identity)
            {
                frontier.push_back((current, depth));
            }
        }

        let mut live = HashMap::new();
        let mut remaining = MAX_PROCESSES;
        let mut pids = [0; MAX_PROCESSES + 1];
        let mut children = Vec::new();
        while let Some((parent, depth)) = frontier.pop_front() {
            if depth != 0 {
                self.records.insert(parent.identity.pid, (parent, depth));
                live.insert(parent.identity.pid, parent);
            }
            let parent_pid = parent.identity.pid;
            // SAFETY: the buffer is initialized, writable, and sized in bytes.
            // proc_listchildpids returns the number of PIDs, not bytes.
            let count = unsafe {
                libc::proc_listchildpids(
                    parent_pid,
                    pids.as_mut_ptr().cast(),
                    size_of_val(&pids[..=remaining]) as libc::c_int,
                )
            }
            .max(0) as usize;
            self.truncated |= count > remaining;
            let count = count.min(remaining);
            remaining -= count;
            children.clear();
            for &pid in &pids[..count] {
                if self.records.contains_key(&pid) {
                    continue;
                }
                if depth == MAX_DEPTH || self.records.len() + children.len() == MAX_PROCESSES {
                    self.truncated = true;
                    break;
                }
                if let Some(child) = Process::read(pid).filter(|child| child.ppid == parent_pid) {
                    children.push(child);
                }
            }
            // A saved parent can exit and its PID can be recycled while we
            // read its children. Confirm its identity again before trusting them.
            if !children.is_empty()
                && Process::read(parent_pid)
                    .is_some_and(|current| current.identity == parent.identity)
            {
                for child in children.drain(..) {
                    self.records.insert(child.identity.pid, (child, depth + 1));
                    frontier.push_back((child, depth + 1));
                }
            }
        }
        live
    }

    pub fn take_limit_notice(&mut self) -> bool {
        self.truncated && !std::mem::replace(&mut self.reported, true)
    }
}

fn has_member(pgid: pid_t, members: &[Identity]) -> bool {
    members.iter().any(|member| {
        Process::read(member.pid).is_some_and(|now| now.identity == *member && now.pgid == pgid)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::process::CommandExt;
    use std::process::{Child, Command};

    struct Sleep(Child);

    impl Drop for Sleep {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[test]
    fn a_reused_pid_does_not_authorize_a_group_signal() {
        let mut child = Sleep(
            Command::new("/bin/sleep")
                .arg("60")
                .process_group(0)
                .spawn()
                .unwrap(),
        );
        let pid = child.0.id() as pid_t;
        let current = Process::read(pid).unwrap();
        assert_eq!(current.pgid, pid);
        let mut stale = current.identity;
        stale.started_at.1 ^= 1;
        let mut descendants = Descendants::default();
        descendants.groups.insert(pid, vec![stale]);
        descendants.signal_tracked_groups(libc::SIGKILL);
        assert!(!descendants.has_groups());
        assert!(child.0.try_wait().unwrap().is_none());
        drop(child);
        // SAFETY: signal 0 probes only the PID of the reaped test child.
        assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
        assert_eq!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(libc::ESRCH)
        );
    }
}

//! Verify an interactive process on the shell's own controlling terminal.
//! Never infer identity from the contents of the screen or a report alone.
use super::{
    bsd_info, executable, invocation,
    processes::{Fingerprint, Image},
    started_at, vnode_fd,
};
use crate::agents::AgentKind;
use std::{ffi::OsString, mem::size_of_val};

const GROUP_LIMIT: usize = 64;
const MAX_DEPTH: usize = 16;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Job {
    device: u32,
    foreground: i32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Member {
    process: Fingerprint,
    parent: i32,
    group: i32,
    job: Job,
}

impl Member {
    fn read(pid: i32) -> Option<Self> {
        // sys/proc_info.h. Exclude pre-exec forks, traced jobs and processes
        // without a controlling terminal. A background process has the same
        // e_tpgid, so membership must also be checked against pbi_pgid.
        const TRACED: u32 = 2;
        const CONTROL_T: u32 = 0x80;
        const EXEC: u32 = 0x4000;
        let info = bsd_info(pid).ok()??;
        // SAFETY: geteuid takes no arguments.
        let uid = unsafe { libc::geteuid() };
        if info.pbi_uid != uid
            || info.pbi_flags & (TRACED | CONTROL_T | EXEC) != (CONTROL_T | EXEC)
            || info.e_tdev == u32::MAX
            || info.e_tpgid as i32 <= 0
            || matches!(info.pbi_status, 4 | 5)
        {
            return None;
        }
        Some(Self {
            process: Fingerprint {
                pid,
                started_at: started_at(&info).ok()?,
            },
            parent: info.pbi_ppid as i32,
            group: info.pbi_pgid as i32,
            job: Job {
                device: info.e_tdev,
                foreground: info.e_tpgid as i32,
            },
        })
    }

    fn terminal(self, node: &libc::vnode_info_path) -> bool {
        let stat = node.vip_vi.vi_stat;
        stat.vst_mode & libc::S_IFMT == libc::S_IFCHR && stat.vst_rdev == self.job.device
    }

    fn terminal_fd(self, fd: i32) -> bool {
        vnode_fd(self.process.pid, fd)
            .ok()
            .flatten()
            .is_some_and(|v| self.terminal(&v))
    }

    fn owns_io(self, kind: AgentKind) -> bool {
        if !self.terminal_fd(0) {
            return false;
        }
        self.terminal_fd(1) || (kind == AgentKind::Agy && self.agy_stdio() == Some(true))
    }

    // agy 1.5.30 moves fd 1 and 2 to the same internal log. Require two
    // saved, writable handles on this exact TTY. Don't assume fd numbers.
    fn agy_stdio(self) -> Option<bool> {
        const FWRITE: u32 = 2;
        let pid = self.process.pid;
        let out = vnode_fd(pid, 1).ok()??;
        let err = vnode_fd(pid, 2).ok()??;
        let a = out.vip_vi.vi_stat;
        let b = err.vip_vi.vi_stat;
        let path = super::vnode_path(&out)?;
        if a.vst_mode & libc::S_IFMT != libc::S_IFREG
            || a.vst_dev != b.vst_dev
            || a.vst_ino != b.vst_ino
            || !path.parent()?.ends_with(".gemini/antigravity-cli/log")
            || !path.file_name()?.to_str()?.starts_with("cli-")
            || path.extension()? != "log"
        {
            return None;
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(4);
        let saved = super::collect_vnodes(pid, Some(deadline), |fd, entry| {
            (fd > 2 && entry.open_flags & FWRITE != 0 && self.terminal(&entry.info)).then_some(fd)
        })
        .ok()??;
        Some(saved.len() == 2)
    }

    fn under(self, root: Self) -> bool {
        let mut current = self;
        for _ in 0..MAX_DEPTH {
            if current == root {
                return true;
            }
            // Only the candidate must be in the foreground group. Nested
            // shells wait in their own group on the same controlling TTY.
            if current.job != root.job {
                return false;
            }
            let Some(parent) = Self::read(current.parent) else {
                return false;
            };
            if parent.process.started_at > current.process.started_at {
                return false;
            }
            current = parent;
        }
        false
    }
}

impl Job {
    fn members(self) -> Option<Vec<i32>> {
        let mut pids = [0i32; GROUP_LIMIT + 1];
        // SAFETY: the Darwin wrapper takes buffer bytes, returns a PID count.
        // Reject a full buffer rather than declaring an unseen peer absent.
        let count = unsafe {
            libc::proc_listpgrppids(
                self.foreground,
                pids.as_mut_ptr().cast(),
                size_of_val(&pids) as i32,
            )
        };
        let n = usize::try_from(count)
            .ok()
            .filter(|n| (1..=GROUP_LIMIT).contains(n))?;
        pids[..n].sort_unstable();
        Some(pids[..n].to_vec())
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Actor {
    pub image: Image,
    pub agent: AgentKind,
    pub model: Option<String>,
    pub effort: Option<String>,
    job: Job,
}

impl Actor {
    pub(crate) fn current(&self, root: Fingerprint) -> bool {
        let check = || {
            let shell = Member::read(root.pid)?;
            let actor = Member::read(self.image.process.pid)?;
            if shell.process != root
                || shell.job != self.job
                || actor.job != self.job
                || actor.group != self.job.foreground
                || actor.process != self.image.process
                || !actor.owns_io(self.agent)
                || !actor.under(shell)
                || !self.image.is_current()
            {
                return None;
            }
            // A single-member group needs no argv refresh. Re-evaluate
            // ambiguity when the job gains helpers or a second TUI.
            let pids = self.job.members()?;
            Some(if pids.len() == 1 {
                pids[0] == actor.process.pid
            } else {
                identify(root)
                    .is_some_and(|other| other.image == self.image && other.agent == self.agent)
            })
        };
        check() == Some(true)
    }
}

fn parse(member: Member) -> Option<Actor> {
    let image = Image::capture(member.process)?;
    let exe = executable(member.process.pid).ok()??;
    let args = super::arguments(member.process.pid).ok()??;
    let refs = args.iter().map(OsString::as_os_str).collect::<Vec<_>>();
    let parsed = invocation::interactive(&refs, &exe)?;
    Some(Actor {
        image,
        agent: parsed.agent,
        model: parsed.model.map(str::to_owned),
        effort: parsed.effort.map(str::to_owned),
        job: member.job,
    })
}

pub(crate) fn identify(root: Fingerprint) -> Option<Actor> {
    let shell = Member::read(root.pid).filter(|p| p.process == root)?;
    let members = shell.job.members()?;
    let mut candidate = None;
    for &pid in &members {
        let member = Member::read(pid)?;
        if member.group != shell.job.foreground || member.job != shell.job || !member.under(shell) {
            return None;
        }
        if !member.terminal_fd(0) {
            continue;
        }
        if let Some(actor) = parse(member)
            && member.owns_io(actor.agent)
            && candidate.replace((actor, member)).is_some()
        {
            return None;
        }
    }
    let (actor, member) = candidate?;
    (shell.job.members()? == members
        && Member::read(root.pid)? == shell
        && Member::read(member.process.pid)? == member
        && member.owns_io(actor.agent)
        && member.under(shell)
        && actor.image.is_current())
    .then_some(actor)
}

#[cfg(test)]
mod tests;

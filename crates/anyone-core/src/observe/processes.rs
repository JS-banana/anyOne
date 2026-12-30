//! Process-table and descriptor observations for one-shot invocations.

pub(crate) use super::invocation::CodexRun;
use super::*;
use crate::agents::AgentKind;
use anyoned::protocol::Uuid;
use std::{
    collections::{HashMap, HashSet},
    hash::{BuildHasher, RandomState},
    path::Path,
    sync::OnceLock,
};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) struct Fingerprint {
    pub pid: i32,
    pub started_at: i64, // Unix epoch microseconds
}

impl Fingerprint {
    pub fn is_current(self) -> bool {
        self.liveness(start_time(self.pid)) == Liveness::Alive
    }

    pub fn liveness(self, started_at: io::Result<Option<i64>>) -> Liveness {
        match started_at {
            Ok(Some(started)) if started == self.started_at => Liveness::Alive,
            Ok(_) => Liveness::Ended,
            Err(_) => Liveness::Unconfirmed,
        }
    }
}

/// Darwin's PID version changes on exec even though the process start time
/// does not. Original parent versions prevent a later image claiming a child.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) struct Image {
    pub process: Fingerprint,
    unique: u64,
    version: i32,
}

// XNU bsd/sys/proc_info_private.h, proc_uniqidentifierinfo (flavor 17).
// An unavailable identity prevents both nesting and foreground attribution.
#[repr(C)]
struct Identity {
    executable: [u8; 16],
    unique: u64,
    parent_unique: u64,
    version: i32,
    original_parent_version: i32,
    reserved: [u64; 2],
}

const _: () = assert!(size_of::<Identity>() == 56);

impl Image {
    fn read(process: Fingerprint) -> Option<(Self, Identity)> {
        const PROC_PIDUNIQIDENTIFIERINFO: i32 = 17;
        let pid = valid_pid(process.pid).ok()?;
        let mut raw = MaybeUninit::<Identity>::uninit();
        // SAFETY: the fixed-size buffer matches the selected proc_pidinfo flavor.
        let size = unsafe {
            libc::proc_pidinfo(
                pid,
                PROC_PIDUNIQIDENTIFIERINFO,
                0,
                raw.as_mut_ptr().cast(),
                size_of::<Identity>() as c_int,
            )
        };
        if size != size_of::<Identity>() as c_int || !process.is_current() {
            return None;
        }
        // SAFETY: libproc wrote exactly one complete record of integers.
        let raw = unsafe { raw.assume_init() };
        if raw.unique == 0 || raw.version == 0 {
            return None;
        }
        Some((
            Self {
                process,
                unique: raw.unique,
                version: raw.version,
            },
            raw,
        ))
    }

    pub fn current(process: Fingerprint) -> Option<Self> {
        Self::read(process).map(|(image, _)| image)
    }

    pub fn is_current(self) -> bool {
        Self::current(self.process) == Some(self)
    }

    pub fn lineage(process: Fingerprint, ancestors: &[Fingerprint]) -> (Option<Self>, Vec<Self>) {
        let Some((image, mut child)) = Self::read(process) else {
            return (None, Vec::new());
        };
        let mut chain = Vec::new();
        for &parent in ancestors {
            let Some((ancestor, raw)) = Self::read(parent) else {
                break;
            };
            if child.parent_unique != ancestor.unique
                || child.original_parent_version != ancestor.version
            {
                break;
            }
            chain.push(ancestor);
            child = raw;
        }
        (Some(image), chain)
    }

    pub(super) fn capture(process: Fingerprint) -> Option<Self> {
        Self::read(process).map(|p| p.0)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Liveness {
    Alive,
    Ended,
    Unconfirmed,
}

#[derive(Clone, Copy)]
pub(crate) struct Process {
    pub fingerprint: Fingerprint,
    pub parent: i32,
    // Record the group without using it for attribution. Descendants can setsid.
    pub _group: i32,
    pub same_user: bool,
    pub executed: bool,
    pub traced: bool,
    pub orphan_candidate: bool,
}

impl Process {
    fn from_bsd(pid: i32, info: libc::proc_bsdinfo, uid: u32) -> io::Result<Self> {
        const PROC_FLAG_TRACED: u32 = 2;
        const PROC_FLAG_EXEC: u32 = 0x4000;
        let parent = info.pbi_ppid as i32;
        let same_user = info.pbi_uid == uid;
        let traced = info.pbi_flags & PROC_FLAG_TRACED != 0;
        let orphan_candidate = parent == 1 && same_user && !traced && {
            let name = info.pbi_comm.map(|c| c as u8);
            let end = name.iter().position(|&b| b == 0).unwrap_or(name.len());
            invocation::orphan_name(&name[..end])
        };
        Ok(Self {
            fingerprint: Fingerprint {
                pid,
                started_at: started_at(&info)?,
            },
            parent,
            _group: info.pbi_pgid as i32,
            same_user,
            executed: info.pbi_flags & PROC_FLAG_EXEC != 0,
            traced,
            orphan_candidate,
        })
    }

    pub fn read(pid: i32) -> Option<Self> {
        // SAFETY: geteuid has no arguments and cannot access Rust memory.
        let uid = unsafe { libc::geteuid() };
        Self::from_bsd(pid, bsd_info(pid).ok()??, uid).ok()
    }
}

pub(crate) struct ProcessTable {
    pub processes: HashMap<i32, Process>,
    pub children: HashMap<i32, Vec<i32>>,
    #[cfg(test)]
    pub listed: usize,
}

impl ProcessTable {
    pub fn read() -> io::Result<Self> {
        let mut pids = vec![0i32; 2048];
        let limit = 65536;
        let count = loop {
            // SAFETY: the buffer holds the advertised number of writable bytes.
            let n = unsafe {
                libc::proc_listallpids(pids.as_mut_ptr().cast(), size_of_val(&*pids) as c_int)
            };
            if n <= 0 {
                return Err(io::Error::last_os_error());
            }
            if (n as usize) < pids.len() {
                break n as usize;
            }
            if pids.len() == limit {
                return Err(io::ErrorKind::FileTooLarge.into());
            }
            pids.resize((pids.len() * 2).min(limit), 0);
        };
        // SAFETY: geteuid takes no arguments and cannot access Rust memory.
        let uid = unsafe { libc::geteuid() };
        let mut processes = HashMap::with_capacity(count);
        for pid in pids.into_iter().take(count).filter(|&pid| pid > 0) {
            let Ok(Some(info)) = bsd_info(pid) else {
                continue;
            };
            if let Ok(process) = Process::from_bsd(pid, info, uid) {
                processes.insert(pid, process);
            }
        }
        let mut children = HashMap::<i32, Vec<i32>>::new();
        for process in processes.values().filter(|p| !p.traced) {
            children
                .entry(process.parent)
                .or_default()
                .push(process.fingerprint.pid);
        }
        Ok(Self {
            processes,
            children,
            #[cfg(test)]
            listed: count,
        })
    }

    pub fn liveness(&self, fingerprint: Fingerprint) -> Liveness {
        let started = self.processes.get(&fingerprint.pid).map_or_else(
            || start_time(fingerprint.pid),
            |process| Ok(Some(process.fingerprint.started_at)),
        );
        fingerprint.liveness(started)
    }

    pub fn verified_ancestry(
        &self,
        child: Fingerprint,
        root: Fingerprint,
        limit: usize,
        mut read: impl FnMut(i32) -> Option<Process>,
    ) -> Option<Vec<Fingerprint>> {
        let mut child = child;
        let mut ancestors = Vec::new();
        for _ in 0..=limit {
            let snapshot = self.processes.get(&child.pid)?;
            let current = read(child.pid)?;
            if snapshot.fingerprint != child
                || current.fingerprint != child
                || snapshot.traced
                || current.traced
                || !current.same_user
            {
                return None;
            }
            if child == root {
                return Some(ancestors);
            }
            if current.parent != snapshot.parent {
                return None;
            }
            let parent = self.processes.get(&current.parent)?.fingerprint;
            if child.started_at < parent.started_at {
                return None;
            }
            ancestors.push(parent);
            child = parent;
        }
        None
    }
}

pub(crate) enum Source<'a> {
    Descendant(Uuid),
    // Verified below an adopted call, without a live chain to the workspace root.
    Adopted(Uuid),
    Orphan(&'a HashSet<Uuid>),
}

pub(crate) struct InvocationArgs(Vec<u8>);

impl InvocationArgs {
    pub fn new() -> io::Result<Self> {
        argument_buffer().map(Self)
    }

    pub fn read(&mut self, pid: i32, source: Source<'_>) -> io::Result<Option<(Uuid, Candidate)>> {
        let bytes = process_strings(pid, &mut self.0)?.ok_or(io::ErrorKind::NotFound)?;
        let (executable, count, mut strings) =
            command_strings(bytes).ok_or(io::ErrorKind::InvalidData)?;
        let args = strings
            .by_ref()
            .take(count)
            .map(|arg| Some(OsStr::from_bytes(arg.strip_suffix(&[0])?)))
            .collect::<Option<Vec<_>>>()
            .ok_or(io::ErrorKind::InvalidData)?;
        if args.len() != count {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let descendant = matches!(source, Source::Descendant(_));
        let uuid = match source {
            Source::Descendant(uuid) | Source::Adopted(uuid) => uuid,
            Source::Orphan(sessions) => {
                let Some(marker) = strings
                    .by_ref()
                    .map_while(|entry| entry.strip_suffix(&[0]).filter(|entry| !entry.is_empty()))
                    .find_map(|entry| entry.strip_prefix(b"ANYONE_SESSION_ID="))
                else {
                    return Ok(None);
                };
                let Some(uuid) = marker.try_into().ok().and_then(Uuid::new) else {
                    return Ok(None);
                };
                if uuid.as_bytes() != marker || !sessions.contains(&uuid) {
                    return Ok(None);
                }
                uuid
            }
        };
        let mut stdout = None;
        let executable = Path::new(OsStr::from_bytes(executable));
        let Some(parsed) = invocation::parse(&args, executable, || {
            stdout = Stdout::read(pid);
            matches!(stdout, Some(Stdout::NonTerminal(_)))
        }) else {
            return Ok(None);
        };
        let process_cwd = cwd(pid).ok().flatten();
        let absolute = |path: &Path| {
            if path.is_absolute() {
                Some(path.to_owned())
            } else {
                Some(process_cwd.as_ref()?.join(path))
            }
        };
        let cwd = match parsed.cd {
            Some(path) => absolute(path),
            None => process_cwd.clone(),
        };
        let needs_data = parsed.codex_run.is_some()
            || parsed.agy_run.as_ref().is_some_and(|r| r.prompt.is_some());
        let directory = (descendant && needs_data)
            .then(|| {
                let vars = strings
                    .map_while(|e| e.strip_suffix(&[0]).filter(|e| !e.is_empty()))
                    .filter_map(|entry| {
                        let split = entry.iter().position(|&b| b == b'=')?;
                        let key = &entry[..split];
                        matches!(key, b"HOME" | b"CODEX_HOME").then(|| {
                            (
                                OsString::from_vec(key.to_vec()),
                                OsString::from_vec(entry[split + 1..].to_vec()),
                            )
                        })
                    })
                    .collect::<Vec<_>>();
                crate::agents::data_directory(parsed.agent, &vars, process_cwd.as_deref()?)
            })
            .flatten();
        let rollout = parsed
            .codex_run
            .zip(directory.as_ref())
            .map(|(run, root)| RolloutHint {
                sessions: root.join("sessions"),
                run,
            });
        let agy = parsed.agy_run.map(|run| AgyHint {
            claims: run.claims,
            source: directory.zip(run.prompt.map(RequestKey::new)),
        });
        Ok(Some((
            uuid,
            Candidate {
                agy,
                rollout,
                details: Details {
                    agent: parsed.agent,
                    model: parsed.model.map(str::to_owned),
                    effort: parsed.effort.map(str::to_owned),
                    cwd,
                    output: parsed.output.and_then(absolute),
                },
                stdout,
            },
        )))
    }
}

pub(crate) struct RolloutHint {
    pub sessions: PathBuf,
    pub run: CodexRun,
}

// Only a keyed fingerprint of the direct request crosses the argv parser.
pub(crate) struct RequestKey(RandomState, u64);
impl RequestKey {
    pub(crate) fn new(text: &str) -> Self {
        let key = RandomState::new();
        let hash = key.hash_one(text);
        Self(key, hash)
    }
    pub(crate) fn matches(&self, text: &str) -> bool {
        self.0.hash_one(text) == self.1
    }
}

pub(crate) struct AgyHint {
    pub claims: Vec<Uuid>,
    pub source: Option<(PathBuf, RequestKey)>,
}

pub(crate) struct Candidate {
    pub agy: Option<AgyHint>,
    pub rollout: Option<RolloutHint>,
    pub details: Details,
    // Reuse the fd 1 observation made during rewritten-title discovery.
    pub stdout: Option<Stdout>,
}

pub(crate) struct Details {
    pub agent: AgentKind,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub cwd: Option<PathBuf>,
    pub output: Option<PathBuf>,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum StdinKind {
    #[default]
    Other,
    Terminal,
    PipeOpen,
    PipeClosed,
    File,
    DevNull,
}

#[derive(Default)]
pub(crate) struct Descriptors {
    pub stdin: StdinKind,
    pub stdout: Option<OutputFile>,
    pub stderr: Option<OutputFile>,
}

#[derive(Clone)]
pub(crate) struct OutputFile {
    pub path: PathBuf,
    pub device: u64,
    pub inode: u64,
    pub len: u64,
}

impl Descriptors {
    pub fn read(pid: i32, stdout: Option<Stdout>) -> Self {
        Self {
            stdin: stdin_kind(pid),
            stdout: match stdout.or_else(|| Stdout::read(pid)) {
                Some(Stdout::NonTerminal(file)) => file,
                _ => None,
            },
            stderr: vnode_fd(pid, 2)
                .ok()
                .flatten()
                .as_ref()
                .and_then(regular_output),
        }
    }
}

pub(crate) enum Stdout {
    Terminal,
    NonTerminal(Option<OutputFile>),
}

impl Stdout {
    fn read(pid: i32) -> Option<Self> {
        let vnode = match vnode_fd(pid, 1) {
            // Darwin reports EBADF both for non-vnodes (such as pipes)
            // and for closed descriptors.
            Err(error) if error.raw_os_error() == Some(libc::EBADF) => {
                return Some(Self::NonTerminal(None));
            }
            result => result.ok()??,
        };
        if vnode.vip_vi.vi_stat.vst_mode & libc::S_IFMT == libc::S_IFCHR {
            let path = vnode_path(&vnode)?;
            let path = path.as_os_str().as_encoded_bytes();
            if path.starts_with(b"/dev/tty") || path.starts_with(b"/dev/pty") {
                return Some(Self::Terminal);
            }
        }
        Some(Self::NonTerminal(regular_output(&vnode)))
    }
}

fn regular_output(vnode: &libc::vnode_info_path) -> Option<OutputFile> {
    let stat = &vnode.vip_vi.vi_stat;
    if stat.vst_mode & libc::S_IFMT != libc::S_IFREG {
        return None;
    }
    Some(OutputFile {
        path: vnode_path(vnode)?,
        device: u64::from(stat.vst_dev),
        inode: stat.vst_ino,
        len: stat.vst_size.try_into().ok()?,
    })
}

/// A read-only handle to an old conversation is not proof of ownership.
/// Preserve the kernel identity of the one writable database, not just its name.
pub(crate) fn primary_database(
    process: Fingerprint,
    expected: &Path,
    deadline: std::time::Instant,
) -> Option<OutputFile> {
    if !process.is_current() {
        return None;
    }
    let files = collect_vnodes(process.pid, Some(deadline), |fd, entry| {
        if fd < 3 || entry.open_flags & 3 != 3 {
            return None;
        }
        let file = regular_output(&entry.info)?;
        (file.path.parent() == expected.parent() && file.path.extension()? == "db").then_some(file)
    })
    .ok()??;
    let first = files.first()?;
    if first.path != expected
        || !process.is_current()
        || files.iter().any(|file| {
            file.path != first.path || file.device != first.device || file.inode != first.inode
        })
    {
        return None;
    }
    Some(first.clone())
}

pub(crate) struct AgyHandles {
    pub databases: Vec<(Uuid, OutputFile)>,
    pub written: u64,
}

/// Inspect the CLI's open handles, never the contents of the database.
/// Ignore sidecar files and read-only connections.
pub(crate) fn agy_handles(
    process: Fingerprint,
    root: &Path,
    output: &OutputFile,
    deadline: std::time::Instant,
) -> io::Result<AgyHandles> {
    const READ_WRITE: u32 = 0x3; // XNU f_flags, FREAD | FWRITE
    if !process.is_current()
        || executable(process.pid)?
            .as_deref()
            .and_then(Path::file_name)
            != Some(OsStr::new("agy"))
    {
        return Err(io::ErrorKind::NotFound.into());
    }
    // agy can dup its original stdout before routing fd 1 to a CLI log.
    // Resolve only the exact original vnode, never guess the saved fd.
    let mut written = None;
    let mut duplicate = false;
    let found = collect_vnodes(process.pid, Some(deadline), |fd, entry| {
        if fd != 0 && fd != 2 && agy_output(entry, output) {
            duplicate |= written.replace(entry.offset as u64).is_some();
        }
        if fd < 3 || entry.open_flags & READ_WRITE != READ_WRITE {
            return None;
        }
        let file = regular_output(&entry.info)?;
        if file.path.parent()? != root {
            return None;
        }
        let id = file.path.file_name()?.as_bytes().strip_suffix(b".db")?;
        Some((Uuid::new(id.try_into().ok()?)?, file))
    })?
    .ok_or(io::ErrorKind::NotFound)?;
    if duplicate || !process.is_current() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(AgyHandles {
        databases: found,
        written: written.ok_or(io::ErrorKind::NotFound)?,
    })
}

pub(crate) fn empty_agy_stdout(process: Fingerprint, file: &OutputFile) -> bool {
    let Some(entry) = vnode_entry(process.pid, 1).ok().flatten() else {
        return false;
    };
    entry.offset == 0
        && agy_output(&entry, file)
        && executable(process.pid)
            .ok()
            .flatten()
            .is_some_and(|p| p.file_name() == Some(OsStr::new("agy")))
        && process.is_current()
}

fn agy_output(entry: &VnodeFdInfoWithPath, file: &OutputFile) -> bool {
    let Some(current) = regular_output(&entry.info) else {
        return false;
    };
    const FWRITE: u32 = 2;
    const FWASWRITTEN: u32 = 0x0001_0000;
    const PROC_FP_SHARED: u32 = 1;
    entry.open_flags & (FWRITE | libc::O_APPEND as u32) == FWRITE
        && (entry.open_flags & FWASWRITTEN != 0) == (current.len > 0)
        && u64::try_from(entry.offset).ok() == Some(current.len)
        && entry.status & PROC_FP_SHARED == 0
        && current.device == file.device
        && current.inode == file.inode
        && current.path == file.path
}

/// Use the kernel's vnode identity, not a second lookup of the path.
// Darwin sys/fcntl.h: fi_openflags contains kernel f_flags, not O_ACCMODE.
pub(crate) fn writable_rollouts(
    pid: i32,
    root: &Path,
    deadline: std::time::Instant,
) -> io::Result<Option<Vec<(OutputFile, i64)>>> {
    // XNU bsd/sys/fcntl.h: the kernel sets FWASWRITTEN on a file
    // description after a write. Codex also reads on this append fd and
    // seeks to the old EOF before its first write on resume.
    const FWRITE: u32 = 0x0000_0002;
    const FWASWRITTEN: u32 = 0x0001_0000;
    const APPENDER: u32 = FWRITE | libc::O_APPEND as u32 | FWASWRITTEN;
    collect_vnodes(pid, Some(deadline), |fd, entry| {
        if fd < 3 || entry.open_flags & APPENDER != APPENDER {
            return None;
        }
        let file = regular_output(&entry.info)?;
        let relative = file.path.strip_prefix(root).ok()?;
        let mut parts = relative.iter();
        for width in [4, 2, 2] {
            let field = parts.next()?.as_bytes();
            if field.len() != width || !field.iter().all(u8::is_ascii_digit) {
                return None;
            }
        }
        (parts.count() == 1 && crate::agents::rollout_id(relative).is_some())
            .then_some((file, entry.offset))
    })
}

// Darwin sys/proc_info.h: proc_fileinfo followed by pipe_info.
#[repr(C)]
struct PipeFdInfo {
    file_flags: u32,
    status: u32,
    offset: libc::off_t,
    kind: i32,
    guard_flags: u32,
    stat: libc::vinfo_stat,
    handle: u64,
    peer_handle: u64,
    pipe_status: i32,
    reserved: i32,
}

const _: () = assert!(size_of::<PipeFdInfo>() == 184);

fn stdin_kind(pid: i32) -> StdinKind {
    const PROC_PIDFDPIPEINFO: c_int = 6;
    const PIPE_EOF: i32 = 0x80;
    let mut pipe = MaybeUninit::<PipeFdInfo>::uninit();
    // SAFETY: this flavor takes the writable pipe_fdinfo buffer declared
    // above and writes at most the byte count passed here.
    let n = unsafe {
        libc::proc_pidfdinfo(
            pid,
            0,
            PROC_PIDFDPIPEINFO,
            pipe.as_mut_ptr().cast(),
            size_of_val(&pipe) as c_int,
        )
    };
    if matches!(fixed_result::<PipeFdInfo>(n), Ok(Some(()))) {
        // SAFETY: libproc filled the entire record.
        let pipe = unsafe { pipe.assume_init() };
        return if pipe.peer_handle == 0 || pipe.pipe_status & PIPE_EOF != 0 {
            StdinKind::PipeClosed
        } else {
            StdinKind::PipeOpen
        };
    }
    let Some(vnode) = vnode_fd(pid, 0).ok().flatten() else {
        return StdinKind::Other;
    };
    match vnode.vip_vi.vi_stat.vst_mode & libc::S_IFMT {
        libc::S_IFREG => StdinKind::File,
        libc::S_IFCHR => match vnode_path(&vnode) {
            Some(path) if path == Path::new("/dev/null") => StdinKind::DevNull,
            Some(path)
                if path.starts_with("/dev")
                    && path.file_name().is_some_and(|name| {
                        name.as_encoded_bytes().starts_with(b"tty") || name == "console"
                    }) =>
            {
                StdinKind::Terminal
            }
            _ => StdinKind::Other,
        },
        _ => StdinKind::Other,
    }
}

pub(crate) fn cpu_ns(pid: i32) -> Option<u64> {
    let mut task = MaybeUninit::<libc::proc_taskinfo>::uninit();
    // SAFETY: PROC_PIDTASKINFO takes one writable proc_taskinfo.
    let n = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTASKINFO,
            0,
            task.as_mut_ptr().cast(),
            size_of_val(&task) as c_int,
        )
    };
    fixed_result::<libc::proc_taskinfo>(n).ok()??;
    // SAFETY: libproc filled the entire record.
    let task = unsafe { task.assume_init() };
    // XNU copies Mach ticks from fill_taskprocinfo. On Apple Silicon a
    // tick need not be one nanosecond.
    let (numer, denom) = timebase()?;
    let ticks = u128::from(task.pti_total_user) + u128::from(task.pti_total_system);
    let ns = ticks * u128::from(numer) / u128::from(denom);
    Some(u64::try_from(ns).unwrap_or(u64::MAX))
}

#[allow(deprecated)] // Use the existing libc Mach bindings.
fn timebase() -> Option<(u32, u32)> {
    static BASE: OnceLock<Option<(u32, u32)>> = OnceLock::new();
    *BASE.get_or_init(|| {
        let mut base = libc::mach_timebase_info_data_t { numer: 0, denom: 0 };
        // SAFETY: Mach writes one timebase record to this writable pointer.
        let status = unsafe { libc::mach_timebase_info(&mut base) };
        (status == libc::KERN_SUCCESS && base.numer > 0 && base.denom > 0)
            .then_some((base.numer, base.denom))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ancestry_checks_current_edges_exact_fingerprints_and_trace_flags() {
        let process = |pid, parent| Process {
            fingerprint: Fingerprint {
                pid,
                started_at: i64::from(pid),
            },
            parent,
            _group: 0,
            same_user: true,
            executed: true,
            traced: false,
            orphan_candidate: false,
        };
        let root = process(2, 1);
        let parent = process(3, 2);
        let child = process(4, 3);
        let table = ProcessTable {
            processes: HashMap::from([(2, root), (3, parent), (4, child)]),
            children: HashMap::new(),
            listed: 3,
        };
        let verify = |changed: Process| {
            table.verified_ancestry(child.fingerprint, root.fingerprint, 64, |pid| {
                if pid == changed.fingerprint.pid {
                    Some(changed)
                } else {
                    table.processes.get(&pid).copied()
                }
            })
        };
        assert_eq!(
            verify(parent),
            Some(vec![parent.fingerprint, root.fingerprint])
        );
        assert_eq!(
            verify(Process {
                traced: true,
                ..parent
            }),
            None
        );
        assert_eq!(
            verify(Process {
                traced: true,
                ..child
            }),
            None
        );
        assert_eq!(verify(Process { parent: 1, ..child }), None);
        let reused = Process {
            fingerprint: Fingerprint {
                started_at: 5,
                ..parent.fingerprint
            },
            ..parent
        };
        assert_eq!(verify(reused), None);
        let older = ProcessTable {
            processes: HashMap::from([(2, root), (3, reused), (4, child)]),
            ..table
        };
        assert!(
            older
                .verified_ancestry(child.fingerprint, root.fingerprint, 64, |pid| older
                    .processes
                    .get(&pid)
                    .copied())
                .is_none()
        );
    }

    #[test]
    fn task_cpu_nanoseconds_agree_with_getrusage() {
        fn getrusage_ns() -> u64 {
            let mut usage = MaybeUninit::<libc::rusage>::uninit();
            // SAFETY: getrusage takes a writable struct rusage and RUSAGE_SELF is valid.
            let status = unsafe { libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()) };
            assert_eq!(status, 0);
            // SAFETY: getrusage succeeded and filled the record.
            let usage = unsafe { usage.assume_init() };
            let ns = |t: libc::timeval| t.tv_sec as u64 * 1_000_000_000 + t.tv_usec as u64 * 1000;
            ns(usage.ru_utime) + ns(usage.ru_stime)
        }
        let initial = getrusage_ns();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let mut before = initial;
        while before < initial + 10_000_000 {
            assert!(std::time::Instant::now() < deadline);
            before = getrusage_ns();
        }
        let sampled = cpu_ns(std::process::id() as i32).unwrap();
        let after = getrusage_ns();
        // getrusage rounds each component to microseconds.
        assert!(
            (before.saturating_sub(2000)..=after + 2000).contains(&sampled),
            "timebase {:?}, sample {sampled} ns, getrusage {before}–{after} ns",
            timebase()
        );
    }
}

//! Darwin PTY ownership and process lifecycle. Independent of VT and kqueue.
mod descendants;

use descendants::{Descendants, Group, GroupStatus, signal_process_group};
use std::ffi::{CStr, CString, OsString, c_int, c_ulong};
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::ptr;
use std::time::{Duration, Instant};

// Darwin SDK sys/ttycom.h: _IOC(IOC_OUT, 't', 83, 128).
const TIOCPTYGNAME: c_ulong = 0x4080_7453;
// Darwin SDK sys/spawn.h; libc 0.2 does not expose SETSID on macOS.
const POSIX_SPAWN_SETSID: c_int = 0x0400;
pub const CLOSE_GRACE: Duration = Duration::from_secs(2);
const CLOSE_RETRY: Duration = Duration::from_millis(1);
const INITIAL_SNAPSHOT_TIMEOUT: Duration = Duration::from_millis(200);
const CLEANUP_TIMEOUT: Duration = Duration::from_secs(1);
const SCAN_LIMIT: u8 = 1;
const QUERY_FAILURE: u8 = 2;
const DELIVERY_FAILURE: u8 = 4;
const CLEANUP_TIMEOUT_NOTICE: u8 = 8;
const INCOMPLETE_SNAPSHOT: u8 = 16;

#[derive(Clone, Copy)]
pub struct Size {
    pub cols: u16,
    pub rows: u16,
    pub cell_w: u16,
    pub cell_h: u16,
}

impl Size {
    fn winsize(self) -> Option<libc::winsize> {
        if self.cols == 0 || self.rows == 0 || self.cell_w == 0 || self.cell_h == 0 {
            return None;
        }
        Some(libc::winsize {
            ws_col: self.cols,
            ws_row: self.rows,
            ws_xpixel: self.cols.checked_mul(self.cell_w)?,
            ws_ypixel: self.rows.checked_mul(self.cell_h)?,
        })
    }

    pub fn valid(self) -> bool {
        self.winsize().is_some()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Exit {
    Code(i32),
    Signal(i32),
    Unknown,
}

pub struct Pty {
    master: Option<OwnedFd>,
    pid: libc::pid_t,
    exit: Option<Exit>,
    group_gone: bool,
    root_group: Group,
    reap_limit: Option<Instant>,
    descendants: Option<Descendants>,
    cleanup_abandoned: bool,
    notices: u8,
    reported: u8,
    #[cfg(test)]
    failed_scans: usize,
}

fn cvt(value: c_int) -> io::Result<c_int> {
    if value == -1 {
        Err(io::Error::last_os_error())
    } else {
        Ok(value)
    }
}

#[derive(Debug)]
pub enum SpawnError {
    Invalid,
    System,
}

impl From<io::Error> for SpawnError {
    fn from(_: io::Error) -> Self {
        Self::System
    }
}

/// Validate filesystem paths and prepare C strings on the calling thread,
/// before work is handed to the IO thread.
pub struct SpawnCommand {
    argv: Vec<CString>,
    cwd: CString,
    #[cfg(test)]
    process_group_only: bool,
}

impl SpawnCommand {
    pub fn prepare(argv: &[OsString], cwd: &Path) -> Option<Self> {
        let path = Path::new(argv.first()?);
        if !path.is_absolute() || !path.is_file() || !cwd.is_absolute() || !cwd.is_dir() {
            return None;
        }
        let argv: Vec<_> = argv
            .iter()
            .map(|s| CString::new(s.as_bytes()))
            .collect::<Result<_, _>>()
            .ok()?;
        let executable = argv.first()?;
        // SAFETY: executable is a live NUL-terminated CString.
        if unsafe { libc::access(executable.as_ptr(), libc::X_OK) } != 0 {
            return None;
        }
        Some(Self {
            argv,
            cwd: CString::new(cwd.as_os_str().as_bytes()).ok()?,
            #[cfg(test)]
            process_group_only: false,
        })
    }

    #[cfg(test)]
    pub(crate) fn without_session_leadership(mut self) -> Self {
        self.process_group_only = true;
        self
    }
}

// The spawn APIs return errno directly rather than setting it.
fn spawn_result(code: c_int) -> io::Result<()> {
    if code == 0 {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(code))
    }
}

fn apply_size(fd: RawFd, size: Size) -> io::Result<()> {
    let size = size.winsize().ok_or(io::ErrorKind::InvalidInput)?;
    // SAFETY: fd is live and TIOCSWINSZ takes a borrowed winsize pointer.
    cvt(unsafe { libc::ioctl(fd, libc::TIOCSWINSZ, &size) }).map(|_| ())
}

struct SpawnAttrs(libc::posix_spawnattr_t);

impl Drop for SpawnAttrs {
    fn drop(&mut self) {
        // SAFETY: constructed only after successful init; owned exactly once.
        unsafe { libc::posix_spawnattr_destroy(&mut self.0) };
    }
}

struct FileActions(libc::posix_spawn_file_actions_t);

impl Drop for FileActions {
    fn drop(&mut self) {
        // SAFETY: constructed only after successful init; owned exactly once.
        unsafe { libc::posix_spawn_file_actions_destroy(&mut self.0) };
    }
}

fn spawn_child(slave: &CStr, command: &SpawnCommand, vars: &[CString]) -> io::Result<libc::pid_t> {
    let executable = command.argv.first().ok_or(io::ErrorKind::InvalidInput)?;
    let pointers = |args: &[CString]| {
        args.iter()
            .map(|s| s.as_ptr().cast_mut())
            .chain([ptr::null_mut()])
            .collect::<Vec<_>>()
    };
    let argv_ptrs = pointers(&command.argv);
    let envp = pointers(vars);
    let mut pid = 0;
    // SAFETY: all handles are initialized before use; spawn borrows the live,
    // NUL-terminated path/argument storage and writes pid only on success.
    unsafe {
        let mut raw = ptr::null_mut();
        spawn_result(libc::posix_spawnattr_init(&mut raw))?;
        let mut attrs = SpawnAttrs(raw);
        let (mut all, mut empty) = (0, 0);
        cvt(libc::sigfillset(&mut all))?;
        cvt(libc::sigemptyset(&mut empty))?;
        spawn_result(libc::posix_spawnattr_setsigdefault(&mut attrs.0, &all))?;
        spawn_result(libc::posix_spawnattr_setsigmask(&mut attrs.0, &empty))?;
        let session_flag = POSIX_SPAWN_SETSID;
        #[cfg(test)]
        let session_flag = if command.process_group_only {
            spawn_result(libc::posix_spawnattr_setpgroup(&mut attrs.0, 0))?;
            libc::POSIX_SPAWN_SETPGROUP
        } else {
            session_flag
        };
        let flags = session_flag
            | libc::POSIX_SPAWN_CLOEXEC_DEFAULT
            | libc::POSIX_SPAWN_SETSIGDEF
            | libc::POSIX_SPAWN_SETSIGMASK;
        spawn_result(libc::posix_spawnattr_setflags(
            &mut attrs.0,
            flags as libc::c_short,
        ))?;

        let mut raw = ptr::null_mut();
        spawn_result(libc::posix_spawn_file_actions_init(&mut raw))?;
        let mut actions = FileActions(raw);
        // SETSID runs before addopen; without O_NOCTTY the child's open
        // acquires its controlling terminal. Only stdio survives CLOEXEC_DEFAULT.
        spawn_result(libc::posix_spawn_file_actions_addopen(
            &mut actions.0,
            0,
            slave.as_ptr(),
            libc::O_RDWR,
            0,
        ))?;
        spawn_result(libc::posix_spawn_file_actions_adddup2(&mut actions.0, 0, 1))?;
        spawn_result(libc::posix_spawn_file_actions_adddup2(&mut actions.0, 0, 2))?;
        // _np is available since macOS 10.15, unlike the macOS 26 spelling.
        spawn_result(libc::posix_spawn_file_actions_addchdir_np(
            &mut actions.0,
            command.cwd.as_ptr(),
        ))?;
        spawn_result(libc::posix_spawn(
            &mut pid,
            executable.as_ptr(),
            &actions.0,
            &attrs.0,
            argv_ptrs.as_ptr(),
            envp.as_ptr(),
        ))?;
    }
    Ok(pid)
}

impl Pty {
    pub fn spawn(
        command: SpawnCommand,
        size: Size,
        vars: &[(OsString, OsString)],
    ) -> Result<Self, SpawnError> {
        let invalid = || SpawnError::Invalid;
        let env: Vec<_> = vars
            .iter()
            .map(|(key, value)| {
                let name = key.as_bytes();
                if name.is_empty() || name.contains(&b'=') {
                    return Err(invalid());
                }
                let mut entry = name.to_vec();
                entry.push(b'=');
                entry.extend(value.as_bytes());
                CString::new(entry).map_err(|_| invalid())
            })
            .collect::<Result<_, _>>()?;
        let mut name = [0 as libc::c_char; 128];
        // SAFETY: calls use open flags or valid owned fds; TIOCPTYGNAME writes
        // a NUL-terminated pathname to a caller-owned 128-byte buffer.
        let master = unsafe {
            let fd = cvt(libc::posix_openpt(
                libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC | libc::O_NONBLOCK,
            ))?;
            let master = OwnedFd::from_raw_fd(fd);
            cvt(libc::grantpt(fd))?;
            cvt(libc::unlockpt(fd))?;
            cvt(libc::ioctl(fd, TIOCPTYGNAME, name.as_mut_ptr()))?;
            // Explicitly verify the master flags: Darwin posix_openpt only
            // promises O_RDWR / O_NOCTTY in its manual.
            cvt(libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC))?;
            let flags = cvt(libc::fcntl(fd, libc::F_GETFL))?;
            cvt(libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK))?;
            master
        };
        // Darwin 27: TIOCSWINSZ on an unopened master returns ENOTTY, and
        // reopening the last slave resets the size. Hold a non-inheritable
        // seed fd until the child's independent open takes over.
        // SAFETY: name is the live NUL-terminated path returned by TIOCPTYGNAME.
        let (path, seed) = unsafe {
            let path = CStr::from_ptr(name.as_ptr());
            let seed = cvt(libc::open(
                path.as_ptr(),
                libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC,
            ))?;
            (path, OwnedFd::from_raw_fd(seed))
        };
        apply_size(master.as_raw_fd(), size)?;
        let pid = spawn_child(path, &command, &env)?;
        drop(seed);
        Ok(Self {
            master: Some(master),
            pid,
            exit: None,
            group_gone: false,
            root_group: Group::default(),
            reap_limit: None,
            descendants: None,
            cleanup_abandoned: false,
            notices: 0,
            reported: 0,
            #[cfg(test)]
            failed_scans: 0,
        })
    }

    pub fn pid(&self) -> libc::pid_t {
        self.pid
    }
    pub fn master(&self) -> Option<RawFd> {
        self.master.as_ref().map(AsRawFd::as_raw_fd)
    }
    pub fn close_master(&mut self) {
        self.master = None;
    }
    pub fn resize(&self, size: Size) -> io::Result<()> {
        self.master().map_or(Ok(()), |fd| apply_size(fd, size))
    }

    pub fn reap(&mut self) -> Option<Exit> {
        if self.exit.is_some() {
            return self.exit;
        }
        if self.cleanup_abandoned {
            // The close deadline has passed. Capture any available exit
            // status without waiting for another group snapshot.
            self.exit = wait_pid(self.pid, libc::WNOHANG);
            return self.exit;
        }
        // Keep the waitable child (and thus its PID) until the original group
        // has been sampled. After waitpid, that number may be reused.
        match child_waitable(self.pid) {
            Ok(true) => (),
            Err(error) if error.raw_os_error() == Some(libc::ECHILD) => {
                self.group_gone = true;
                self.exit = Some(Exit::Unknown);
                return self.exit;
            }
            _ => return None,
        }
        if !self.group_gone {
            if signal_process_group(self.pid, 0) == GroupStatus::Gone {
                self.group_gone = true;
            } else {
                match self.root_group.remember_root_members(self.pid) {
                    Ok(true) => self.note(SCAN_LIMIT),
                    Ok(false) => (),
                    Err(_) => {
                        self.note(QUERY_FAILURE);
                        let now = Instant::now();
                        if now < *self.reap_limit.get_or_insert(now + CLEANUP_TIMEOUT) {
                            return None;
                        }
                    }
                }
            }
        }
        self.exit = wait_pid(self.pid, libc::WNOHANG);
        self.exit
    }

    fn root_operation(&mut self, signal: c_int) -> GroupStatus {
        if self.group_gone {
            return GroupStatus::Gone;
        }
        let status = self
            .root_group
            .operate(self.pid, signal, self.exit.is_none());
        self.group_gone = status.done();
        self.note_status(&status);
        status
    }

    pub fn signal_group(&mut self, signal: c_int) -> bool {
        !self.root_operation(signal).done()
    }

    fn refresh_close(&mut self) -> bool {
        #[cfg(test)]
        if self.failed_scans > 0 {
            self.failed_scans -= 1;
            self.note(QUERY_FAILURE);
            return false;
        }
        let descendants = self.descendants.get_or_insert_with(Descendants::default);
        let root = self.exit.is_none().then_some(self.pid);
        let root_group = (root.is_none() && !self.group_gone).then_some(&self.root_group);
        let ok = descendants.refresh(self.pid, root, root_group).is_ok();
        if descendants.truncated {
            self.note(SCAN_LIMIT);
        }
        if !ok {
            self.note(QUERY_FAILURE);
        }
        ok
    }

    fn signal_close(&mut self, signal: c_int) -> bool {
        let mut failed = self.root_operation(signal).failed();
        if let Some(descendants) = &mut self.descendants {
            let mut notices = 0;
            descendants.operate(signal, |status| notices |= failure_notice(status));
            self.note(notices);
            failed |= notices != 0;
        }
        failed
    }

    fn closing_groups_alive(&mut self) -> bool {
        let Some(descendants) = &mut self.descendants else {
            return false;
        };
        let mut notices = 0;
        descendants.operate(0, |status| notices |= failure_notice(status));
        let alive = descendants.has_groups();
        self.note(notices);
        alive
    }

    pub(crate) fn cleanup_abandoned(&self) -> bool {
        self.cleanup_abandoned
    }

    fn note_status(&mut self, status: &GroupStatus) {
        self.note(failure_notice(status));
    }

    fn note(&mut self, notices: u8) {
        self.notices |= notices & !self.reported;
        self.reported |= notices;
    }

    pub(crate) fn report_close_issues(&mut self, mut report: impl FnMut(&'static str)) {
        let notices = std::mem::take(&mut self.notices);
        for (flag, message) in [
            (
                SCAN_LIMIT,
                "PTY process scan reached its process or depth limit",
            ),
            (
                QUERY_FAILURE,
                "PTY cleanup could not verify a process or group",
            ),
            (
                DELIVERY_FAILURE,
                "PTY cleanup could not deliver a group signal",
            ),
            (
                CLEANUP_TIMEOUT_NOTICE,
                "PTY cleanup deadline expired with unconfirmed processes",
            ),
            (
                INCOMPLETE_SNAPSHOT,
                "PTY initial process scan timed out; cleanup may be incomplete",
            ),
        ] {
            if notices & flag != 0 {
                report(message);
            }
        }
    }
}

pub(crate) fn child_waitable(pid: libc::pid_t) -> io::Result<bool> {
    let mut info = std::mem::MaybeUninit::<libc::siginfo_t>::zeroed();
    // SAFETY: waitid queries only our child and writes to live siginfo storage.
    cvt(unsafe {
        libc::waitid(
            libc::P_PID,
            pid as libc::id_t,
            info.as_mut_ptr(),
            libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
        )
    })?;
    // SAFETY: the output was zero-initialized and waitid succeeded.
    Ok(unsafe { info.assume_init().si_pid() } != 0)
}

fn failure_notice(status: &GroupStatus) -> u8 {
    match status {
        GroupStatus::QueryFailed => QUERY_FAILURE,
        GroupStatus::DeliveryFailed => DELIVERY_FAILURE,
        _ => 0,
    }
}

fn wait_pid(pid: libc::pid_t, flags: c_int) -> Option<Exit> {
    let mut status = 0;
    loop {
        // SAFETY: wait only for our child; the output points to a local int.
        match cvt(unsafe { libc::waitpid(pid, &mut status, flags) }) {
            Ok(0) => return None,
            Ok(_) if libc::WIFEXITED(status) => return Some(Exit::Code(libc::WEXITSTATUS(status))),
            Ok(_) if libc::WIFSIGNALED(status) => {
                return Some(Exit::Signal(libc::WTERMSIG(status)));
            }
            Ok(_) => (),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => (),
            Err(_) => return Some(Exit::Unknown),
        }
    }
}

pub(crate) fn child_reaped(pid: libc::pid_t) -> bool {
    wait_pid(pid, libc::WNOHANG).is_some()
}

pub(crate) fn reap_after_service(pid: libc::pid_t) {
    if child_reaped(pid) {
        return;
    }
    if std::thread::Builder::new()
        .spawn(move || {
            wait_pid(pid, 0);
        })
        .is_err()
    {
        // A live library host still owns this child if thread creation fails.
        wait_pid(pid, 0);
    }
}

/// Driven by process/EOF events and a one-shot timer, not a blocking wait.
pub struct Closing {
    deadline: Instant,
    signal: c_int,
    retry_at: Instant,
    retry: Duration,
    scan_failed: bool,
    send_failed: bool,
}

impl Closing {
    pub fn start(pty: &mut Pty, now: Instant, grace: Duration) -> Self {
        let now = Instant::now().max(now);
        let mut close = Self {
            deadline: now + INITIAL_SNAPSHOT_TIMEOUT,
            signal: 0,
            retry_at: now,
            retry: CLOSE_RETRY,
            scan_failed: false,
            send_failed: false,
        };
        close.prepare_hup(pty, now, grace);
        close
    }

    #[cfg(test)]
    pub(crate) fn expired(now: Instant) -> Self {
        Self {
            deadline: now,
            signal: libc::SIGKILL,
            retry_at: now + CLEANUP_TIMEOUT,
            retry: CLOSE_RETRY,
            scan_failed: false,
            send_failed: true,
        }
    }

    pub(crate) fn due(&self) -> Instant {
        self.retry_at.min(self.deadline)
    }

    fn prepare_hup(&mut self, pty: &mut Pty, now: Instant, grace: Duration) {
        if now < self.deadline {
            self.scan_failed = !pty.refresh_close();
        }
        let sampled_at = Instant::now().max(now);
        if self.scan_failed {
            if sampled_at < self.deadline {
                self.back_off(sampled_at);
                return;
            }
            pty.note(INCOMPLETE_SNAPSHOT);
        }
        self.signal = libc::SIGHUP;
        self.send_phase(pty, sampled_at, grace);
        if !self.scan_failed && !self.send_failed {
            // Finish an already empty session in the close turn. Further
            // probes use the backoff timer, independently of PTY reads.
            self.retry_at = sampled_at;
        }
    }

    fn send_phase(&mut self, pty: &mut Pty, now: Instant, grace: Duration) {
        self.send_failed = pty.signal_close(self.signal);
        let sent_at = Instant::now().max(now);
        self.deadline = sent_at + grace;
        self.retry = CLOSE_RETRY;
        self.retry_at = sent_at + self.retry;
    }

    fn has_groups(pty: &mut Pty) -> bool {
        let root = pty.signal_group(0);
        let extra = pty.closing_groups_alive();
        root || extra
    }

    pub fn advance(&mut self, pty: &mut Pty, now: Instant, grace: Duration) -> Option<Instant> {
        if now < self.due() {
            return Some(self.due());
        }
        if self.signal == 0 {
            self.prepare_hup(pty, now, grace);
            return Some(self.due());
        }
        if now >= self.deadline && self.signal != libc::SIGKILL {
            self.signal = if self.signal == libc::SIGHUP {
                libc::SIGTERM
            } else {
                libc::SIGKILL
            };
            let duration = if self.signal == libc::SIGKILL {
                CLEANUP_TIMEOUT
            } else {
                grace
            };
            self.scan_failed = !pty.refresh_close();
            self.send_phase(pty, now, duration);
        } else if now >= self.retry_at {
            if self.scan_failed {
                self.scan_failed = !pty.refresh_close();
                self.send_failed = true;
            }
            if self.send_failed {
                // Successful deliveries are remembered per group and phase.
                self.send_failed = pty.signal_close(self.signal);
            }
        }

        if !Self::has_groups(pty) && !self.scan_failed {
            // A recorded child can create a new group as the old one empties.
            // Refresh before reporting completion, even if the root is gone.
            self.scan_failed = !pty.refresh_close();
            if !self.scan_failed && !Self::has_groups(pty) {
                return None;
            }
            if self.signal == libc::SIGKILL {
                self.send_failed |= pty.signal_close(self.signal);
            }
        }
        if self.signal == libc::SIGKILL && now >= self.deadline {
            pty.cleanup_abandoned = true;
            pty.note(CLEANUP_TIMEOUT_NOTICE);
            return None;
        }

        // Orphaned members generate no NOTE_EXIT. Back off both existence
        // probes and failed queries or deliveries.
        if now >= self.retry_at {
            self.back_off(Instant::now().max(now));
        }
        Some(self.due())
    }

    fn back_off(&mut self, now: Instant) {
        self.retry_at = now + self.retry;
        self.retry = (self.retry * 2).min(Duration::from_millis(100));
    }
}

#[cfg(test)]
mod tests;

impl Drop for Pty {
    fn drop(&mut self) {
        // Registration failure or daemon unwinding may skip the close timer.
        if self.cleanup_abandoned {
            return;
        }
        if !self.group_gone
            || self
                .descendants
                .as_ref()
                .is_some_and(Descendants::has_groups)
        {
            self.refresh_close();
            self.signal_close(libc::SIGKILL);
        }
        if self.exit.is_none() {
            let flags = if !self.group_gone && !self.root_operation(libc::SIGKILL).failed() {
                0
            } else {
                libc::WNOHANG
            };
            wait_pid(self.pid, flags);
        }
    }
}

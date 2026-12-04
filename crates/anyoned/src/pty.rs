//! Darwin PTY ownership and process lifecycle. Independent of VT and kqueue.
mod descendants;

use descendants::Descendants;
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
    descendants: Option<Descendants>,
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
            descendants: None,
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
        self.wait(libc::WNOHANG)
    }

    fn wait(&mut self, flags: c_int) -> Option<Exit> {
        if self.exit.is_none() {
            let mut status = 0;
            loop {
                // SAFETY: wait only for our child, output points to a local int.
                match cvt(unsafe { libc::waitpid(self.pid, &mut status, flags) }) {
                    Ok(0) => return None,
                    Ok(_) => {
                        self.exit = Some(if libc::WIFEXITED(status) {
                            Exit::Code(libc::WEXITSTATUS(status))
                        } else if libc::WIFSIGNALED(status) {
                            Exit::Signal(libc::WTERMSIG(status))
                        } else {
                            continue;
                        });
                        break;
                    }
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                    Err(_) => {
                        self.exit = Some(Exit::Unknown);
                        break;
                    }
                }
            }
            self.signal_group(0);
        }
        self.exit
    }

    /// Returns false once the kernel reports the group is gone. Never send
    /// another signal to an ID once it is known to be reusable.
    pub fn signal_group(&mut self, signal: c_int) -> bool {
        if !self.group_gone {
            // An unreaped child pins its PID. After reap, Darwin still reserves
            // the ID while the original group exists. A new PID with that ID
            // means the original group is gone.
            if signal != 0 && self.exit.is_some() {
                // SAFETY: pid is the positive PTY child ID; zero only probes it.
                let result = unsafe { libc::kill(self.pid, 0) };
                if result == 0 || io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH) {
                    self.group_gone = true;
                    return false;
                }
            }
            self.group_gone = !signal_process_group(self.pid, signal);
        }
        !self.group_gone
    }

    fn signal_close(&mut self, signal: c_int) {
        self.descendants
            .get_or_insert_with(Descendants::default)
            .signal_groups(self.pid, self.exit.is_none().then_some(self.pid), signal);
        self.signal_group(signal);
    }

    pub(crate) fn closing_groups_alive(&mut self) -> bool {
        self.descendants
            .as_mut()
            .is_some_and(Descendants::groups_alive)
    }

    pub(crate) fn take_close_limit_notice(&mut self) -> bool {
        self.descendants
            .as_mut()
            .is_some_and(Descendants::take_limit_notice)
    }
}

fn signal_process_group(pgid: libc::pid_t, signal: c_int) -> bool {
    // SAFETY: only negate group IDs greater than 1 to avoid broadcast sends.
    pgid > 1
        && (unsafe { libc::kill(-pgid, signal) } == 0
            || io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH))
}

/// Driven by process/EOF events and a one-shot timer, not a blocking wait.
/// When only orphaned group members remain there is no NOTE_EXIT for them.
pub struct Closing {
    deadline: Instant,
    next_signal: c_int,
    retry: Duration,
}

impl Closing {
    pub fn start(pty: &mut Pty, now: Instant, grace: Duration) -> Self {
        pty.signal_close(libc::SIGHUP);
        Self {
            deadline: Instant::now().max(now) + grace,
            next_signal: libc::SIGTERM,
            retry: CLOSE_RETRY,
        }
    }

    pub fn advance(&mut self, pty: &mut Pty, now: Instant, grace: Duration) -> Option<Instant> {
        if now >= self.deadline && self.next_signal != 0 {
            pty.signal_close(self.next_signal);
            self.next_signal = if self.next_signal == libc::SIGTERM {
                libc::SIGKILL
            } else {
                0
            };
            self.deadline = Instant::now().max(now) + grace;
            self.retry = CLOSE_RETRY;
        }
        let root_alive = pty.signal_group(0);
        let extra_alive = pty.closing_groups_alive();
        if !root_alive && !extra_alive {
            return None;
        }
        if self.next_signal == 0 || pty.exit.is_some() {
            // No NOTE_EXIT will wake us once only descendants remain. Probe
            // their groups without waiting out the next signal's grace period.
            let retry_at = Instant::now().max(now) + self.retry;
            self.retry = (self.retry * 2).min(Duration::from_millis(100));
            return Some(if self.next_signal == 0 {
                retry_at
            } else {
                retry_at.min(self.deadline)
            });
        }
        Some(self.deadline)
    }
}

#[cfg(test)]
mod tests;

impl Drop for Pty {
    fn drop(&mut self) {
        // Emergency cleanup (e.g. kqueue registration failed). Normal close
        // has already cleared the groups and reaped the leader on the IO thread.
        if !self.group_gone
            || self
                .descendants
                .as_ref()
                .is_some_and(Descendants::has_groups)
        {
            self.signal_close(libc::SIGKILL);
        }
        if self.exit.is_none() {
            self.wait(0);
        }
    }
}

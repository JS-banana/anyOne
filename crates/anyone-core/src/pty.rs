//! Darwin PTY ownership and process lifecycle. Independent of VT and kqueue.
use std::ffi::{CString, OsString, c_int, c_ulong};
use std::io::{self, Read};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::time::{Duration, Instant};
use std::{mem, ptr};

// Darwin SDK sys/ttycom.h: _IOC(IOC_OUT, 't', 83, 128), _IO('t', 97).
const TIOCPTYGNAME: c_ulong = 0x4080_7453;
const TIOCSCTTY: c_ulong = 0x2000_7461;
// Darwin SDK sys/signal.h.
const NSIG: c_int = 32;
pub(crate) const CLOSE_GRACE: Duration = Duration::from_secs(2);

#[derive(Clone, Copy)]
pub(crate) struct Size {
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
pub(crate) enum Exit {
    Code(i32),
    Signal(i32),
    Unknown,
}

pub(crate) struct Pty {
    master: Option<OwnedFd>,
    pid: libc::pid_t,
    exit: Option<Exit>,
    group_gone: bool,
}

fn cvt(value: c_int) -> io::Result<c_int> {
    if value == -1 {
        Err(io::Error::last_os_error())
    } else {
        Ok(value)
    }
}

// Move child sources above stdio even if the host started with fd 0/1/2 closed.
fn above_stdio(fd: OwnedFd) -> io::Result<OwnedFd> {
    if fd.as_raw_fd() > 2 {
        return Ok(fd);
    }
    // SAFETY: valid owned fd, and F_DUPFD_CLOEXEC returns a new owned fd.
    let new = cvt(unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 3) })?;
    Ok(unsafe { OwnedFd::from_raw_fd(new) })
}

fn apply_size(fd: RawFd, size: Size) -> io::Result<()> {
    let size = size.winsize().ok_or(io::ErrorKind::InvalidInput)?;
    // SAFETY: fd is live and TIOCSWINSZ takes a borrowed winsize pointer.
    cvt(unsafe { libc::ioctl(fd, libc::TIOCSWINSZ, &size) }).map(|_| ())
}

// Darwin has no public closefrom(2). Use the kernel fd-table ceiling as
// well as the soft limit (which may have been lowered since fds were opened).
fn fd_ceiling() -> io::Result<c_int> {
    let mut max: c_int = 0;
    let mut len = mem::size_of_val(&max);
    // SAFETY: sysctl writes at most len bytes; no write to the sysctl itself.
    cvt(unsafe {
        libc::sysctlbyname(
            c"kern.maxfilesperproc".as_ptr(),
            ptr::from_mut(&mut max).cast(),
            &mut len,
            ptr::null_mut(),
            0,
        )
    })?;
    // SAFETY: getdtablesize has no arguments or memory preconditions.
    Ok(max.max(unsafe { libc::getdtablesize() }))
}

struct ChildSetup<'a> {
    slave: RawFd,
    error_fd: RawFd,
    fd_ceiling: c_int,
    argv: &'a [*const libc::c_char],
    envp: &'a [*const libc::c_char],
    cwd: &'a CString,
    default_action: libc::sigaction,
}

impl ChildSetup<'_> {
    // After fork: only precomputed data and async-signal-safe operations.
    unsafe fn exec(&self) -> ! {
        // SAFETY: we've forked and blocked catchable signals; all pointers
        // and fds were prepared before fork. Darwin's TIOCSCTTY is a kernel
        // ioctl, with no userspace setup. Never unwind or run destructors.
        unsafe {
            if libc::setsid() < 0
                || libc::ioctl(self.slave, TIOCSCTTY, ptr::null::<libc::c_void>()) < 0
            {
                self.fail();
            }
            for fd in 0..=2 {
                if libc::dup2(self.slave, fd) < 0 {
                    self.fail();
                }
            }
            for fd in 3..self.fd_ceiling {
                if fd != self.error_fd {
                    libc::close(fd);
                }
            }
            if libc::chdir(self.cwd.as_ptr()) < 0 {
                self.fail();
            }
            for sig in 1..NSIG {
                if sig != libc::SIGKILL
                    && sig != libc::SIGSTOP
                    && libc::sigaction(sig, &self.default_action, ptr::null_mut()) < 0
                {
                    self.fail();
                }
            }
            if libc::sigprocmask(
                libc::SIG_SETMASK,
                &self.default_action.sa_mask,
                ptr::null_mut(),
            ) < 0
            {
                self.fail();
            }
            libc::execve(*self.argv.as_ptr(), self.argv.as_ptr(), self.envp.as_ptr());
            self.fail();
        }
    }

    unsafe fn fail(&self) -> ! {
        // SAFETY: Darwin errno is thread-local; one small write to our
        // preallocated pipe fits PIPE_BUF. _exit never runs parent code.
        unsafe {
            let errno = (*libc::__error()).to_ne_bytes();
            while libc::write(self.error_fd, errno.as_ptr().cast(), errno.len()) < 0
                && *libc::__error() == libc::EINTR
            {}
            libc::_exit(127);
        }
    }
}

impl Pty {
    pub fn spawn(
        argv: &[OsString],
        cwd: &Path,
        size: Size,
        vars: &[(OsString, OsString)],
    ) -> io::Result<Self> {
        let invalid = || io::Error::from(io::ErrorKind::InvalidInput);
        let path = Path::new(argv.first().ok_or_else(invalid)?);
        if !path.is_absolute()
            || !path.is_file()
            || !cwd.is_absolute()
            || !cwd.is_dir()
            || !size.valid()
        {
            return Err(invalid());
        }
        let argv: Vec<_> = argv
            .iter()
            .map(|s| CString::new(s.as_bytes()))
            .collect::<Result<_, _>>()
            .map_err(|_| invalid())?;
        // SAFETY: argv[0] is a C string and is checked before fork.
        if unsafe { libc::access(argv[0].as_ptr(), libc::X_OK) } != 0 {
            return Err(invalid());
        }
        let cwd = CString::new(cwd.as_os_str().as_bytes()).map_err(|_| invalid())?;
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
            .collect::<io::Result<_>>()?;
        let argv_ptrs: Vec<_> = argv
            .iter()
            .map(|s| s.as_ptr())
            .chain([ptr::null()])
            .collect();
        let env_ptrs: Vec<_> = env
            .iter()
            .map(|s| s.as_ptr())
            .chain([ptr::null()])
            .collect();
        let fd_ceiling = fd_ceiling()?;
        // SAFETY: calls use open flags or valid owned fds; TIOCPTYGNAME writes
        // a NUL-terminated pathname to a caller-owned 128-byte buffer.
        let (master, slave) = unsafe {
            let fd = cvt(libc::posix_openpt(
                libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC | libc::O_NONBLOCK,
            ))?;
            let master = OwnedFd::from_raw_fd(fd);
            cvt(libc::grantpt(fd))?;
            cvt(libc::unlockpt(fd))?;
            let mut name = [0 as libc::c_char; 128];
            cvt(libc::ioctl(fd, TIOCPTYGNAME, name.as_mut_ptr()))?;
            let slave = above_stdio(OwnedFd::from_raw_fd(cvt(libc::open(
                name.as_ptr(),
                libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC,
            ))?))?;
            // Explicitly verify the master flags: Darwin posix_openpt only
            // promises O_RDWR / O_NOCTTY in its manual.
            cvt(libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC))?;
            let flags = cvt(libc::fcntl(fd, libc::F_GETFL))?;
            cvt(libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK))?;
            (master, slave)
        };
        apply_size(master.as_raw_fd(), size)?;
        let (mut error_reader, error_writer) = io::pipe()?;
        let error_writer = above_stdio(error_writer.into())?;
        // SAFETY: zero initializes these C layouts; SIG_DFL is the default
        // handler and sigemptyset initializes the action mask.
        let (default_action, mut all, mut saved) = unsafe {
            let mut action: libc::sigaction = mem::zeroed();
            action.sa_sigaction = libc::SIG_DFL;
            libc::sigemptyset(&mut action.sa_mask);
            (action, mem::zeroed(), mem::zeroed())
        };
        let setup = ChildSetup {
            slave: slave.as_raw_fd(),
            error_fd: error_writer.as_raw_fd(),
            fd_ceiling,
            argv: &argv_ptrs,
            envp: &env_ptrs,
            cwd: &cwd,
            default_action,
        };
        // SAFETY: block signals around fork so no inherited handler can run
        // before the child resets dispositions. Restore this thread's mask
        // immediately in the parent; all child work is in ChildSetup::exec.
        let pid = unsafe {
            libc::sigfillset(&mut all);
            let err = libc::pthread_sigmask(libc::SIG_SETMASK, &all, &mut saved);
            if err != 0 {
                return Err(io::Error::from_raw_os_error(err));
            }
            let pid = libc::fork();
            if pid == 0 {
                setup.exec();
            }
            let result = cvt(pid);
            libc::pthread_sigmask(libc::SIG_SETMASK, &saved, ptr::null_mut());
            result?
        };
        drop(slave);
        drop(error_writer);
        let mut pty = Self {
            master: Some(master),
            pid,
            exit: None,
            group_gone: false,
        };
        let mut errno = [0u8; mem::size_of::<c_int>()];
        loop {
            match error_reader.read(&mut errno[..1]) {
                Ok(0) => return Ok(pty), // exec closed the CLOEXEC writer
                Ok(_) => {
                    error_reader.read_exact(&mut errno[1..])?;
                    pty.wait(0);
                    return Err(io::Error::from_raw_os_error(c_int::from_ne_bytes(errno)));
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            }
        }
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
            // SAFETY: pid is a positive child ID, never 0 or 1; negation
            // addresses a process group, not all processes.
            self.group_gone = unsafe { libc::kill(-self.pid, signal) } == -1
                && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH);
        }
        !self.group_gone
    }
}

/// Driven by process/EOF events and a one-shot timer, not a blocking wait.
/// When only orphaned group members remain there is no NOTE_EXIT for them.
pub(crate) struct Closing {
    deadline: Instant,
    next_signal: c_int,
    retry: Duration,
}

impl Closing {
    pub fn start(pty: &mut Pty, now: Instant, grace: Duration) -> Self {
        pty.signal_group(libc::SIGHUP);
        Self {
            deadline: now + grace,
            next_signal: libc::SIGTERM,
            retry: Duration::from_millis(1),
        }
    }

    pub fn advance(&mut self, pty: &mut Pty, now: Instant, grace: Duration) -> Option<Instant> {
        if !pty.signal_group(0) {
            return None;
        }
        if now >= self.deadline {
            match self.next_signal {
                libc::SIGTERM => {
                    if !pty.signal_group(libc::SIGTERM) {
                        return None;
                    }
                    self.next_signal = libc::SIGKILL;
                    self.deadline = now + grace;
                }
                libc::SIGKILL => {
                    if !pty.signal_group(libc::SIGKILL) {
                        return None;
                    }
                    self.next_signal = 0;
                    self.deadline = now + self.retry;
                }
                _ => {
                    self.retry = (self.retry * 2).min(Duration::from_millis(100));
                    self.deadline = now + self.retry;
                }
            }
        }
        Some(self.deadline)
    }
}

#[cfg(test)]
mod tests;

impl Drop for Pty {
    fn drop(&mut self) {
        // Emergency cleanup (e.g. kqueue registration failed). Normal close
        // has already cleared the group and reaped the leader on the IO thread.
        self.signal_group(libc::SIGKILL);
        if self.exit.is_none() {
            // The child may have failed before creating its process group.
            // SAFETY: pid is a direct child which has not been reaped here.
            unsafe { libc::kill(self.pid, libc::SIGKILL) };
            self.wait(0);
        }
    }
}

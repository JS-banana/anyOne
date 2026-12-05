use super::{SpawnCommand, SpawnError, child_reaped, cvt};
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::fs::File;
use std::io::{self, Read};
use std::mem::MaybeUninit;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::ptr;
use std::time::{Duration, Instant};

const EXEC_TIMEOUT: Duration = Duration::from_secs(2);

pub(super) fn spawn_child(
    slave: &CStr,
    command: &SpawnCommand,
    vars: &[CString],
) -> Result<libc::pid_t, SpawnError> {
    let pointers = |strings: &[CString]| {
        strings
            .iter()
            .map(|s| s.as_ptr())
            .chain([ptr::null()])
            .collect::<Vec<_>>()
    };
    let argv = pointers(&command.argv);
    let envp = pointers(vars);
    let (read, write) = error_pipe()?;

    // Darwin returns a size estimate with room for growth when the buffer
    // is null. The child enumerates its own table to cover concurrent opens.
    // SAFETY: this null-buffer query only returns a size and writes nothing.
    let estimate =
        unsafe { libc::proc_pidinfo(libc::getpid(), libc::PROC_PIDLISTFDS, 0, ptr::null_mut(), 0) };
    if estimate <= 0 {
        return Err(io::Error::last_os_error().into());
    }
    let slots = (estimate as usize / size_of::<libc::proc_fdinfo>()).max(256);
    let mut fds = Vec::<libc::proc_fdinfo>::new();
    fds.try_reserve_exact(slots)
        .map_err(|_| io::Error::from_raw_os_error(libc::ENOMEM))?;
    let fds = &mut fds.spare_capacity_mut()[..slots];

    let mut old_mask = 0;
    let mut all = 0;
    // SAFETY: the sets are valid local storage. Only the calling thread's
    // mask changes so the child cannot run an inherited signal handler.
    let mask_error = unsafe {
        cvt(libc::sigfillset(&mut all))?;
        libc::pthread_sigmask(libc::SIG_SETMASK, &all, &mut old_mask)
    };
    if mask_error != 0 {
        return Err(io::Error::from_raw_os_error(mask_error).into());
    }
    // SAFETY: the child uses only prepared storage and async-signal-safe
    // operations until exec or _exit. It never returns into the caller.
    let pid = unsafe { libc::fork() };
    if pid == 0 {
        exec_in_child(slave, command, &argv, &envp, write.as_raw_fd(), fds);
    }
    let pid = cvt(pid);
    // SAFETY: restore the mask saved by pthread_sigmask on this thread.
    let mask_error =
        unsafe { libc::pthread_sigmask(libc::SIG_SETMASK, &old_mask, ptr::null_mut()) };
    let pid = pid?;
    drop(write);
    if mask_error != 0 {
        return Err(terminate_unstarted_child(
            pid,
            io::Error::from_raw_os_error(mask_error),
        ));
    }
    await_exec(pid, read, Instant::now() + EXEC_TIMEOUT)?;
    Ok(pid)
}

fn error_pipe() -> io::Result<(OwnedFd, OwnedFd)> {
    let mut fds = [-1; 2];
    // SAFETY: pipe writes two new descriptors, taken into ownership on success.
    let [read, mut write] = unsafe {
        cvt(libc::pipe(fds.as_mut_ptr()))?;
        fds.map(|fd| OwnedFd::from_raw_fd(fd))
    };
    // SAFETY: both descriptors are live; fcntl takes integer flags or a
    // minimum fd. The write end must survive rebinding stdio in the child.
    unsafe {
        cvt(libc::fcntl(
            write.as_raw_fd(),
            libc::F_SETFD,
            libc::FD_CLOEXEC,
        ))?;
        cvt(libc::fcntl(
            read.as_raw_fd(),
            libc::F_SETFD,
            libc::FD_CLOEXEC,
        ))?;
        cvt(libc::fcntl(
            read.as_raw_fd(),
            libc::F_SETFL,
            libc::O_NONBLOCK,
        ))?;
        if write.as_raw_fd() <= libc::STDERR_FILENO {
            write = OwnedFd::from_raw_fd(cvt(libc::fcntl(
                write.as_raw_fd(),
                libc::F_DUPFD_CLOEXEC,
                3,
            ))?);
        }
    }
    Ok((read, write))
}

fn await_exec(pid: libc::pid_t, read: OwnedFd, deadline: Instant) -> Result<(), SpawnError> {
    match read_exec_status(read, deadline) {
        // Only the service thread forks in the daemon binary, so another
        // child cannot keep this write end open. An external SIGKILL before
        // exec also yields EOF and is reported as Spawned followed by Exit.
        Ok(None) => Ok(()),
        Ok(Some(errno)) => {
            let error = io::Error::from_raw_os_error(errno);
            // The child calls _exit after writing errno. Bound this wait too,
            // in case the child stops between sending the error and exiting.
            while !child_reaped(pid) {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Err(terminate_unstarted_child(pid, error));
                }
                std::thread::sleep(remaining.min(Duration::from_millis(1)));
            }
            Err(error.into())
        }
        Err(error) => Err(terminate_unstarted_child(pid, error)),
    }
}

fn read_exec_status(read: OwnedFd, deadline: Instant) -> io::Result<Option<c_int>> {
    let mut read = File::from(read);
    let mut poll = libc::pollfd {
        fd: read.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    let mut errno = [0; size_of::<c_int>()];
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(io::Error::from_raw_os_error(libc::ETIMEDOUT));
        }
        let timeout_ms = remaining.as_nanos().div_ceil(1_000_000) as c_int;
        // SAFETY: poll borrows one initialized pollfd for the bounded wait.
        match cvt(unsafe { libc::poll(&mut poll, 1, timeout_ms) }) {
            Ok(0) => continue,
            Ok(_) => (),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }
        // The child writes one errno atomically (smaller than PIPE_BUF).
        match read.read(&mut errno) {
            Ok(0) => return Ok(None),
            Ok(n) if n == errno.len() => return Ok(Some(c_int::from_ne_bytes(errno))),
            Ok(_) => return Err(io::Error::from_raw_os_error(libc::EIO)),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
                ) => {}
            Err(error) => return Err(error),
        }
    }
}

fn terminate_unstarted_child(pid: libc::pid_t, error: io::Error) -> SpawnError {
    // SAFETY: pid is our positive, unreaped child. It may not have called
    // setsid yet, so address the process itself rather than its group.
    unsafe { libc::kill(pid, libc::SIGKILL) };
    if child_reaped(pid) {
        error.into()
    } else {
        // Leave the wait to the service loop if SIGKILL has not taken effect.
        SpawnError::PendingReap { error, pid }
    }
}

fn exec_in_child(
    slave: &CStr,
    command: &SpawnCommand,
    argv: &[*const c_char],
    envp: &[*const c_char],
    error_fd: RawFd,
    fds: &mut [MaybeUninit<libc::proc_fdinfo>],
) -> ! {
    let result = || -> Result<(), c_int> {
        // SAFETY: fork copied all C strings and null-terminated pointer lists.
        // Descriptor and signal operations affect only this child. Darwin's
        // ioctl and proc_pidinfo are thin syscall wrappers with no allocation
        // or userspace locking. All other calls here are async-signal-safe.
        unsafe {
            #[cfg(test)]
            let group_only = command.process_group_only;
            #[cfg(not(test))]
            let group_only = false;
            if group_only {
                child_check(libc::setpgid(0, 0))?;
            } else {
                child_check(libc::setsid())?;
            }
            let fd = child_check(libc::open(slave.as_ptr(), libc::O_RDWR))?;
            // On Darwin, POSIX_SPAWN_SETSID with an open file action left
            // /bin/sleep and zsh without a controlling terminal. Claim it
            // explicitly after becoming the session leader.
            if !group_only {
                child_check(libc::ioctl(
                    fd,
                    libc::TIOCSCTTY.into(),
                    ptr::null_mut::<c_void>(),
                ))?;
            }
            for stdio in 0..=libc::STDERR_FILENO {
                child_check(libc::dup2(fd, stdio))?;
            }
            if fd > libc::STDERR_FILENO {
                child_check(libc::close(fd))?;
            }
            child_check(libc::chdir(command.cwd.as_ptr()))?;

            let empty = 0;
            let action = libc::sigaction {
                sa_sigaction: libc::SIG_DFL,
                sa_mask: empty,
                sa_flags: 0,
            };
            // The Darwin SDK defines signals 1 through SIGUSR2 (NSIG - 1).
            for signal in 1..=libc::SIGUSR2 {
                if !matches!(signal, libc::SIGKILL | libc::SIGSTOP) {
                    child_check(libc::sigaction(signal, &action, ptr::null_mut()))?;
                }
            }
            child_check(libc::sigprocmask(
                libc::SIG_SETMASK,
                &empty,
                ptr::null_mut(),
            ))?;

            let bytes = size_of_val(fds) as c_int;
            let read = libc::proc_pidinfo(
                libc::getpid(),
                libc::PROC_PIDLISTFDS,
                0,
                fds.as_mut_ptr().cast(),
                bytes,
            );
            if read <= 0 {
                return Err(*libc::__error());
            }
            // A full buffer can be truncated. There are no concurrent opens
            // in this child, and failure here prevents exec with a partial list.
            let entry_size = size_of::<libc::proc_fdinfo>();
            if read >= bytes || !(read as usize).is_multiple_of(entry_size) {
                return Err(libc::EOVERFLOW);
            }
            for entry in fds.iter().take(read as usize / entry_size) {
                let fd = entry.assume_init_ref().proc_fd;
                if fd > libc::STDERR_FILENO && fd != error_fd {
                    child_check(libc::close(fd))?;
                }
            }
            child_check(libc::execve(*argv.as_ptr(), argv.as_ptr(), envp.as_ptr()))?;
        }
        Ok(())
    }();
    let errno = result.err().unwrap_or(libc::EIO).to_ne_bytes();
    // SAFETY: the CLOEXEC write end is still open and bytes are initialized.
    // A write this small is atomic. Retry only an interrupt before the write.
    unsafe {
        while libc::write(error_fd, errno.as_ptr().cast(), errno.len()) == -1
            && *libc::__error() == libc::EINTR
        {}
        libc::_exit(127);
    }
}

fn child_check(ret: c_int) -> Result<c_int, c_int> {
    if ret == -1 {
        // SAFETY: the failed syscall set errno in this thread's own slot.
        Err(unsafe { *libc::__error() })
    } else {
        Ok(ret)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pty::wait_pid;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    struct ChildGuard(libc::pid_t);

    impl Drop for ChildGuard {
        fn drop(&mut self) {
            if !child_reaped(self.0) {
                // SAFETY: waitpid confirmed the PID is still our child, and
                // this test has exclusive responsibility for waiting on it.
                unsafe { libc::kill(self.0, libc::SIGKILL) };
                wait_pid(self.0, 0);
            }
        }
    }

    fn errno(error: SpawnError) -> Option<c_int> {
        match error {
            SpawnError::System(error) | SpawnError::PendingReap { error, .. } => {
                error.raw_os_error()
            }
            SpawnError::Invalid => None,
        }
    }

    #[test]
    fn controlling_terminal_setup_error_is_reported() {
        let command = SpawnCommand::prepare(&["/usr/bin/true".into()], Path::new("/tmp")).unwrap();
        let error = spawn_child(c"/dev/null", &command, &[]).unwrap_err();
        assert!(matches!(errno(error), Some(libc::ENODEV | libc::ENOTTY)));
    }

    #[test]
    fn execve_errno_survives_the_handshake() {
        let home = tempfile::tempdir_in("/tmp").unwrap();
        let path = home.path().join("executable");
        std::fs::write(&path, b"#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        let command = SpawnCommand::prepare(&[path.clone().into_os_string()], home.path())
            .unwrap()
            .without_session_leadership();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let error = spawn_child(c"/dev/null", &command, &[]).unwrap_err();
        assert_eq!(errno(error), Some(libc::EACCES));
        std::fs::remove_file(&path).unwrap();
        let error = spawn_child(c"/dev/null", &command, &[]).unwrap_err();
        assert_eq!(errno(error), Some(libc::ENOENT));
    }

    #[test]
    fn hung_child_is_killed_and_reaped_at_exec_deadline() {
        let (read, write) = error_pipe().unwrap();
        // SAFETY: the child holds the pipe open, stops itself and only calls
        // async-signal-safe functions until the parent terminates it.
        let pid = unsafe {
            let pid = libc::fork();
            if pid == 0 {
                libc::raise(libc::SIGSTOP);
                libc::_exit(127);
            }
            pid
        };
        let pid = cvt(pid).unwrap();
        let _child = ChildGuard(pid);
        drop(write);
        let start = Instant::now();
        let error = await_exec(pid, read, start + Duration::from_millis(30)).unwrap_err();
        assert!(start.elapsed() < Duration::from_secs(2));
        if let SpawnError::PendingReap { pid: pending, .. } = &error {
            assert_eq!(*pending, pid);
        }
        assert_eq!(errno(error), Some(libc::ETIMEDOUT));
        let deadline = Instant::now() + Duration::from_secs(2);
        while !child_reaped(pid) {
            assert!(Instant::now() < deadline, "child was not reaped");
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

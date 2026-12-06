//! Launch a detached daemon without modifying process-global signal state.
use std::{
    ffi::{CString, OsStr},
    fs::{DirBuilder, File, OpenOptions, Permissions},
    io::{self, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{
            ffi::OsStrExt,
            fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
        },
    },
    path::{Path, PathBuf},
    ptr,
};

// Darwin SDK sys/spawn.h; libc does not export SETSID here.
const POSIX_SPAWN_SETSID: libc::c_int = 0x0400;

pub(in crate::io) fn replacement_version(binary: &Path) -> io::Result<String> {
    let version = anyoned::executable_identity(binary)?;
    let path = CString::new(binary.as_os_str().as_bytes())?;
    // SAFETY: path is a NUL-terminated string valid for this access check.
    if unsafe { libc::faccessat(libc::AT_FDCWD, path.as_ptr(), libc::X_OK, libc::AT_EACCESS) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(version)
}

pub(super) fn launch(binary: &Path, home: &Path) -> io::Result<Child> {
    let mut log = open_log(home)?;
    match spawn(binary, home, &log) {
        Ok(pid) => Ok(Child(Some(pid))),
        Err(error) => {
            let _ = writeln!(log, "anyoned: posix_spawn: {error}");
            Err(error)
        }
    }
}

fn private_directory(path: &Path, uid: libc::uid_t) -> io::Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(path)?;
    let dir = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)?;
    let meta = dir.metadata()?;
    if meta.uid() != uid {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    if meta.mode() & 0o7777 != 0o700 {
        dir.set_permissions(Permissions::from_mode(0o700))?;
    }
    Ok(())
}

fn open_log(home: &Path) -> io::Result<File> {
    let home: PathBuf = home.components().collect();
    // SAFETY: queries the current effective UID, no arguments.
    let uid = unsafe { libc::geteuid() };
    private_directory(&home, uid)?;
    let run = home.join("run");
    private_directory(&run, uid)?;
    let log = OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open(run.join("anyoned.start.log"))?;
    let meta = log.metadata()?;
    if !meta.is_file() || meta.uid() != uid || meta.nlink() != 1 {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    if meta.mode() & 0o7777 != 0o600 {
        log.set_permissions(Permissions::from_mode(0o600))?;
    }
    if log.as_raw_fd() <= libc::STDERR_FILENO {
        // SAFETY: duplicate a live fd so file actions can freely replace stdio.
        let fd = unsafe { libc::fcntl(log.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 3) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the successful duplicate gives us exclusive ownership.
        return Ok(unsafe { File::from_raw_fd(fd) });
    }
    Ok(log)
}

fn spawn(binary: &Path, home: &Path, log: &File) -> io::Result<libc::pid_t> {
    if !binary.is_absolute() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let binary = CString::new(binary.as_os_str().as_bytes())?;
    let env_home = CString::new(
        [
            OsStr::new("ANYONE_HOME=").as_bytes(),
            home.as_os_str().as_bytes(),
        ]
        .concat(),
    )?;
    let argv = [binary.as_ptr().cast_mut(), ptr::null_mut()];
    // Session environments come from Spawn requests, not the daemon process.
    let envp = [env_home.as_ptr().cast_mut(), ptr::null_mut()];
    let mut pid = 0;
    // SAFETY: initialized Darwin spawn handles are owned by the guards.
    // CString storage, stdio source fd and pointer arrays live through spawn.
    unsafe {
        let mut raw = ptr::null_mut();
        check(libc::posix_spawnattr_init(&mut raw))?;
        let mut attrs = Attrs(raw);
        let (mut all, mut empty) = (0, 0);
        if libc::sigfillset(&mut all) < 0 || libc::sigemptyset(&mut empty) < 0 {
            return Err(io::Error::last_os_error());
        }
        check(libc::posix_spawnattr_setsigdefault(&mut attrs.0, &all))?;
        check(libc::posix_spawnattr_setsigmask(&mut attrs.0, &empty))?;
        let flags = POSIX_SPAWN_SETSID
            | libc::POSIX_SPAWN_CLOEXEC_DEFAULT
            | libc::POSIX_SPAWN_SETSIGDEF
            | libc::POSIX_SPAWN_SETSIGMASK;
        check(libc::posix_spawnattr_setflags(
            &mut attrs.0,
            flags as libc::c_short,
        ))?;

        let mut raw = ptr::null_mut();
        check(libc::posix_spawn_file_actions_init(&mut raw))?;
        let mut actions = Actions(raw);
        for (fd, mode) in [
            (libc::STDIN_FILENO, libc::O_RDONLY),
            (libc::STDOUT_FILENO, libc::O_WRONLY),
        ] {
            check(libc::posix_spawn_file_actions_addopen(
                &mut actions.0,
                fd,
                c"/dev/null".as_ptr(),
                mode,
                0,
            ))?;
        }
        check(libc::posix_spawn_file_actions_adddup2(
            &mut actions.0,
            log.as_raw_fd(),
            libc::STDERR_FILENO,
        ))?;
        check(libc::posix_spawn(
            &mut pid,
            binary.as_ptr(),
            &actions.0,
            &attrs.0,
            argv.as_ptr(),
            envp.as_ptr(),
        ))?;
    }
    Ok(pid)
}

fn check(code: libc::c_int) -> io::Result<()> {
    if code == 0 {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(code))
    }
}

struct Attrs(libc::posix_spawnattr_t);
impl Drop for Attrs {
    fn drop(&mut self) {
        // SAFETY: initialized once, solely owned by this guard.
        unsafe { libc::posix_spawnattr_destroy(&mut self.0) };
    }
}

struct Actions(libc::posix_spawn_file_actions_t);
impl Drop for Actions {
    fn drop(&mut self) {
        // SAFETY: initialized once, solely owned by this guard.
        unsafe { libc::posix_spawn_file_actions_destroy(&mut self.0) };
    }
}

pub(super) struct Child(Option<libc::pid_t>);
impl Child {
    pub(super) fn running(&mut self) -> bool {
        if let Some(pid) = self.0
            && !wait(pid, libc::WNOHANG)
        {
            return true;
        }
        self.0 = None;
        false
    }
}

// Owning a started process is only for reaping it; dropping it never kills it.
impl Drop for Child {
    fn drop(&mut self) {
        if self.running()
            && let Some(pid) = self.0.take()
        {
            // Its lifetime is independent of the connection and IO worker.
            let _ = std::thread::Builder::new()
                .name("anyone-reap".into())
                .spawn(move || {
                    wait(pid, 0);
                });
        }
    }
}

fn wait(pid: libc::pid_t, flags: libc::c_int) -> bool {
    loop {
        // SAFETY: pid is our positive child PID; no exit details are needed.
        let result = unsafe { libc::waitpid(pid, ptr::null_mut(), flags) };
        match result {
            0 => return false,
            -1 if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted => (),
            _ => return true,
        }
    }
}

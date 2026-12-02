use super::Error;
use crate::store;
use std::{
    fs::{self, DirBuilder, File, OpenOptions, Permissions},
    io,
    os::{
        fd::AsRawFd,
        unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    },
    path::Path,
};

/// The file is never unlinked: old and new contenders must flock the same inode.
pub(super) fn acquire(home: &Path) -> Result<File, Error> {
    // SAFETY: no inputs and no memory preconditions.
    let uid = unsafe { libc::geteuid() };
    let run = store::prepare_home(home, uid)?.join("run");
    match DirBuilder::new().mode(0o700).create(&run) {
        Ok(()) => (),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => (),
        Err(error) => return Err(error.into()),
    }
    let metadata = fs::symlink_metadata(&run)?;
    let denied = || Error::System(io::ErrorKind::PermissionDenied);
    if !metadata.is_dir() || metadata.uid() != uid || metadata.mode() & 0o7777 != 0o700 {
        return Err(denied());
    }
    let lock = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(run.join("app.lock"))?;
    let metadata = lock.metadata()?;
    if !metadata.is_file() || metadata.uid() != uid || metadata.nlink() != 1 {
        return Err(denied());
    }
    loop {
        // SAFETY: `lock` owns this live fd; LOCK_NB never waits on the holder.
        if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
            if metadata.mode() & 0o7777 != 0o600 {
                lock.set_permissions(Permissions::from_mode(0o600))?;
            }
            return Ok(lock);
        }
        let error = io::Error::last_os_error();
        match error.kind() {
            io::ErrorKind::Interrupted => continue,
            io::ErrorKind::WouldBlock => return Err(Error::AlreadyRunning),
            _ => return Err(error.into()),
        }
    }
}

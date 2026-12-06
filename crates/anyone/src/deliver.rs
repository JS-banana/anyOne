use super::payload::Delivery;
use std::ffi::CString;
use std::fs::{File, OpenOptions};
use std::io::{self, BufWriter, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;

// filenames use the same hyphenated UUID representation as the workspace.
fn uuid(value: &str) -> bool {
    value.len() == 36
        && value.bytes().enumerate().all(|(index, byte)| match index {
            8 | 13 | 18 | 23 => byte == b'-',
            _ => byte.is_ascii_hexdigit(),
        })
}

pub(crate) fn write(home: &Path, id: &str, delivery: &Delivery) -> io::Result<()> {
    if !uuid(id) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    // SAFETY: getuid takes no arguments and has no preconditions.
    write_for_uid(home, &id.to_ascii_lowercase(), delivery, unsafe {
        libc::getuid()
    })
}

pub(crate) fn write_for_uid(
    home: &Path,
    id: &str,
    delivery: &Delivery,
    uid: u32,
) -> io::Result<()> {
    const DIR: i32 = libc::O_DIRECTORY | libc::O_NOFOLLOW;
    let run = OpenOptions::new()
        .read(true)
        .custom_flags(DIR)
        .open(home.join("run"))?;
    if run.metadata()?.uid() != uid {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let run = run.as_raw_fd();
    // SAFETY: the run directory is live and the name is a NUL-terminated component.
    if unsafe { libc::mkdirat(run, c"tap".as_ptr(), 0o700) } == -1 {
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::AlreadyExists {
            return Err(error);
        }
    }
    // SAFETY: same live fd and component, and a successful open transfers a fresh fd.
    let tap = owned_file(unsafe { libc::openat(run, c"tap".as_ptr(), DIR | libc::O_CLOEXEC) })?;
    let metadata = tap.metadata()?;
    if metadata.uid() != uid || metadata.mode() & 0o077 != 0 {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let tap = tap.as_raw_fd();

    let pid = std::process::id();
    let destination = CString::new(format!("{id}.json")).map_err(io::Error::other)?;
    let scratch = CString::new(format!(".{id}.{pid}.tmp")).map_err(io::Error::other)?;
    // SAFETY: tap is live, scratch is NUL-terminated, and O_CREAT supplies a mode.
    let file = owned_file(unsafe {
        libc::openat(
            tap,
            scratch.as_ptr(),
            libc::O_CLOEXEC | libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL,
            0o600,
        )
    })?;
    let result = (|| {
        let mut writer = BufWriter::new(file);
        serde_json::to_writer(&mut writer, delivery)?;
        writer.flush()?;
        // SAFETY: both paths are NUL-terminated components of the same live directory.
        if unsafe { libc::renameat(tap, scratch.as_ptr(), tap, destination.as_ptr()) } == -1 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    })();
    if result.is_err() {
        // SAFETY: only remove the temporary file that we created with O_EXCL above.
        unsafe { libc::unlinkat(tap, scratch.as_ptr(), 0) };
    }
    result
}

fn owned_file(fd: i32) -> io::Result<File> {
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: callers pass the result of openat, and only transfer ownership once.
    Ok(unsafe { File::from_raw_fd(fd) })
}

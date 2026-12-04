//! Read-only Darwin process snapshots. Call on a background thread, not on
//! the main or PTY I/O thread. These observations do not pin a PID or signal it.

use libc::c_int;
use std::ffi::{OsStr, OsString};
use std::io;
use std::mem::{MaybeUninit, size_of, size_of_val};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::PathBuf;

// macOS SDK sys/proc_info.h; libc exposes vnode_info_path but not this wrapper.
const PROC_PIDFDVNODEPATHINFO: c_int = 2;
#[repr(C)]
struct VnodeFdInfoWithPath {
    open_flags: u32,
    status: u32,
    offset: libc::off_t,
    kind: i32,
    guard_flags: u32,
    info: libc::vnode_info_path,
}

const MAX_FDS: usize = 16 * 1024;

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OldProcess {
    Gone,
    StillRunning,
}

fn valid_pid(pid: i32) -> io::Result<i32> {
    if pid > 0 {
        Ok(pid)
    } else {
        Err(io::ErrorKind::InvalidInput.into())
    }
}

fn missing<T>(error: io::Error) -> io::Result<Option<T>> {
    if error.raw_os_error() == Some(libc::ESRCH) {
        Ok(None)
    } else {
        Err(error)
    }
}

// The caller supplies the output type documented for this libproc flavor.
// Keeping the conversion at each call site makes that pairing explicit.
fn fixed_result<T>(n: c_int) -> io::Result<Option<()>> {
    if n <= 0 {
        missing(io::Error::last_os_error())
    } else if n as usize == size_of::<T>() {
        Ok(Some(()))
    } else {
        Err(io::ErrorKind::InvalidData.into())
    }
}

/// Process start time in microseconds since the Unix epoch, or None for ESRCH.
pub fn start_time(pid: i32) -> io::Result<Option<i64>> {
    let pid = valid_pid(pid)?;
    let mut info = MaybeUninit::<libc::proc_bsdinfo>::uninit();
    // SAFETY: PROC_PIDTBSDINFO takes a writable proc_bsdinfo of exactly this size.
    let n = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTBSDINFO,
            0,
            info.as_mut_ptr().cast(),
            size_of_val(&info) as c_int,
        )
    };
    if fixed_result::<libc::proc_bsdinfo>(n)?.is_none() {
        return Ok(None);
    }
    // SAFETY: libproc reported writing the complete proc_bsdinfo.
    let info = unsafe { info.assume_init() };
    let micros = info
        .pbi_start_tvsec
        .checked_mul(1_000_000)
        .and_then(|secs| secs.checked_add(info.pbi_start_tvusec))
        .and_then(|micros| i64::try_from(micros).ok())
        .ok_or(io::ErrorKind::InvalidData)?;
    Ok(Some(micros))
}

pub fn confirm_old_process(pid: i32, started_at: i64) -> io::Result<OldProcess> {
    Ok(if start_time(pid)? == Some(started_at) {
        OldProcess::StillRunning
    } else {
        OldProcess::Gone
    })
}

fn path_bytes(bytes: &[u8]) -> Option<PathBuf> {
    let end = bytes.iter().position(|&byte| byte == 0)?;
    (end > 0).then(|| PathBuf::from(OsStr::from_bytes(&bytes[..end])))
}

fn vnode_path(info: &libc::vnode_info_path) -> Option<PathBuf> {
    let chars = info.vip_path.as_flattened();
    // SAFETY: c_char and u8 have identical size and alignment, and the complete
    // array was written by libproc. The resulting borrow stays within the array.
    let bytes = unsafe { std::slice::from_raw_parts(chars.as_ptr().cast(), chars.len()) };
    path_bytes(bytes)
}

/// Current working directory, or None if gone or no path can be reported.
pub fn cwd(pid: i32) -> io::Result<Option<PathBuf>> {
    let pid = valid_pid(pid)?;
    let mut info = MaybeUninit::<libc::proc_vnodepathinfo>::uninit();
    // SAFETY: PROC_PIDVNODEPATHINFO writes one proc_vnodepathinfo into this buffer.
    let n = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDVNODEPATHINFO,
            0,
            info.as_mut_ptr().cast(),
            size_of_val(&info) as c_int,
        )
    };
    if fixed_result::<libc::proc_vnodepathinfo>(n)?.is_none() {
        return Ok(None);
    }
    // SAFETY: libproc reported writing the complete proc_vnodepathinfo.
    let info = unsafe { info.assume_init() };
    Ok(vnode_path(&info.pvi_cdir))
}

pub fn executable(pid: i32) -> io::Result<Option<PathBuf>> {
    let pid = valid_pid(pid)?;
    let mut buffer = [0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: libproc receives a writable byte buffer of the advertised length.
    let n = unsafe { libc::proc_pidpath(pid, buffer.as_mut_ptr().cast(), buffer.len() as u32) };
    if n <= 0 {
        return missing(io::Error::last_os_error());
    }
    Ok(path_bytes(&buffer))
}

/// Darwin returns the executable path, argc strings and then the environment.
/// Only copy the argument strings out of the kernel buffer.
pub fn arguments(pid: i32) -> io::Result<Option<Vec<OsString>>> {
    let pid = valid_pid(pid)?;
    let mut argmax: c_int = 0;
    let mut size = size_of_val(&argmax);
    let mut mib = [libc::CTL_KERN, libc::KERN_ARGMAX];
    // SAFETY: the MIB and writable argmax/size fields live through this call.
    if unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            2,
            (&mut argmax as *mut c_int).cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    let capacity = usize::try_from(argmax)
        .ok()
        .filter(|size| (8..=16 * 1024 * 1024).contains(size))
        .ok_or(io::ErrorKind::InvalidData)?;
    let mut bytes = vec![0; capacity];
    size = capacity;
    // KERN_PROCARGS2 in the Darwin SDK's sys/sysctl.h.
    let mut mib = [libc::CTL_KERN, 49, pid];
    // SAFETY: the byte buffer is writable for the advertised capacity.
    if unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            3,
            bytes.as_mut_ptr().cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    } != 0
    {
        return missing(io::Error::last_os_error());
    }
    parse_arguments(bytes.get(..size).ok_or(io::ErrorKind::InvalidData)?)
        .map(Some)
        .ok_or_else(|| io::ErrorKind::InvalidData.into())
}

fn parse_arguments(bytes: &[u8]) -> Option<Vec<OsString>> {
    let (argc, strings) = bytes.split_first_chunk::<4>()?;
    let count = usize::try_from(c_int::from_ne_bytes(*argc)).ok()?;
    let path_end = strings.iter().position(|&byte| byte == 0)?;
    let strings = &strings[path_end + 1..];
    let first = strings.iter().position(|&byte| byte != 0)?;
    let mut arguments = strings[first..].split_inclusive(|&byte| byte == 0);
    // Bound count by the remaining bytes before collecting an allocation.
    if count == 0 || count > strings.len() - first {
        return None;
    }
    (0..count)
        .map(|_| {
            Some(OsString::from_vec(
                arguments.next()?.strip_suffix(&[0])?.to_vec(),
            ))
        })
        .collect()
}

/// Vnode paths in a process's fd table. A closed/replaced fd may be skipped.
/// Returns None if the process vanished or an error if the list exceeded its cap.
pub fn open_files(pid: i32) -> io::Result<Option<Vec<PathBuf>>> {
    let pid = valid_pid(pid)?;
    let mut fds = Vec::<MaybeUninit<libc::proc_fdinfo>>::new();
    let mut capacity = 64;
    let count = loop {
        fds.resize_with(capacity, MaybeUninit::uninit);
        let size = size_of_val(fds.as_slice());
        // SAFETY: errno storage is thread-local; PROC_PIDLISTFDS writes at most
        // `size` bytes into the aligned fdinfo array. Zero can mean an empty list.
        let n = unsafe {
            *libc::__error() = 0;
            libc::proc_pidinfo(
                pid,
                libc::PROC_PIDLISTFDS,
                0,
                fds.as_mut_ptr().cast(),
                size as c_int,
            )
        };
        let error = io::Error::last_os_error();
        match n {
            0 if error.raw_os_error() == Some(0) => return Ok(Some(Vec::new())),
            n if n <= 0 && error.raw_os_error() != Some(libc::ENOMEM) => return missing(error),
            n if n > 0 && (n as usize) < size => {
                let n = n as usize;
                if !n.is_multiple_of(size_of::<libc::proc_fdinfo>()) {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                break n / size_of::<libc::proc_fdinfo>();
            }
            _ if capacity == MAX_FDS => return Err(io::ErrorKind::FileTooLarge.into()),
            _ => capacity = (capacity * 2).min(MAX_FDS),
        }
    };

    let mut paths = Vec::new();
    for fd in fds.into_iter().take(count) {
        // SAFETY: the list call initialized the first `count` whole entries.
        let fd = unsafe { fd.assume_init() };
        if fd.proc_fdtype != libc::PROX_FDTYPE_VNODE as u32 {
            continue;
        }
        let mut info = MaybeUninit::<VnodeFdInfoWithPath>::uninit();
        // SAFETY: this flavor writes a Darwin vnode_fdinfowithpath; the repr(C)
        // buffer above matches sys/proc_info.h and is sized for the whole record.
        let n = unsafe {
            libc::proc_pidfdinfo(
                pid,
                fd.proc_fd,
                PROC_PIDFDVNODEPATHINFO,
                info.as_mut_ptr().cast(),
                size_of_val(&info) as c_int,
            )
        };
        match fixed_result::<VnodeFdInfoWithPath>(n) {
            Ok(Some(())) => {
                // SAFETY: libproc reported writing the complete vnode_fdinfowithpath.
                let info = unsafe { info.assume_init() };
                paths.extend(vnode_path(&info.info));
            }
            Ok(None) => return Ok(None),
            Err(error)
                if matches!(
                    error.raw_os_error(),
                    Some(libc::EBADF | libc::ENOENT | libc::EINVAL)
                ) =>
            {
                // The fd may have closed or changed type since listing it.
            }
            Err(error) => return Err(error),
        }
    }
    Ok(Some(paths))
}

//! Read-only Darwin process snapshots. Call on a background thread, not on
//! the main or PTY I/O thread. These observations do not pin a PID or signal it.

use anyoned::protocol::Uuid;
use libc::c_int;
use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::io;
use std::mem::{MaybeUninit, size_of, size_of_val};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::PathBuf;

pub(crate) mod foreground;
mod invocation;
pub(crate) mod processes;
pub(crate) mod system;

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
    bsd_info(pid)?.map(|info| started_at(&info)).transpose()
}

fn bsd_info(pid: i32) -> io::Result<Option<libc::proc_bsdinfo>> {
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
    Ok(Some(unsafe { info.assume_init() }))
}

fn started_at(info: &libc::proc_bsdinfo) -> io::Result<i64> {
    info.pbi_start_tvsec
        .checked_mul(1_000_000)
        .and_then(|secs| secs.checked_add(info.pbi_start_tvusec))
        .and_then(|micros| i64::try_from(micros).ok())
        .ok_or_else(|| io::ErrorKind::InvalidData.into())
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
    let mut bytes = argument_buffer()?;
    process_strings(pid, &mut bytes)?
        .map(|bytes| parse_arguments(bytes).ok_or_else(|| io::ErrorKind::InvalidData.into()))
        .transpose()
}

fn argument_buffer() -> io::Result<Vec<u8>> {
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
    Ok(vec![0; capacity])
}

fn process_strings(pid: i32, bytes: &mut [u8]) -> io::Result<Option<&[u8]>> {
    let pid = valid_pid(pid)?;
    // KERN_PROCARGS2 in the Darwin SDK's sys/sysctl.h.
    let mut mib = [libc::CTL_KERN, 49, pid];
    let mut retry = true;
    loop {
        let mut size = bytes.len();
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
        } == 0
        {
            return Ok(Some(bytes.get(..size).ok_or(io::ErrorKind::InvalidData)?));
        }
        let error = io::Error::last_os_error();
        // XNU can lose the stack mapping to an exec or an exit mid-copy.
        if !std::mem::take(&mut retry) || error.raw_os_error() != Some(libc::EIO) {
            return missing(error);
        }
    }
}

fn argument_block(bytes: &[u8]) -> Option<(&[u8], usize, &[u8])> {
    let (argc, strings) = bytes.split_first_chunk::<4>()?;
    let count = usize::try_from(c_int::from_ne_bytes(*argc)).ok()?;
    let path_end = strings.iter().position(|&byte| byte == 0)?;
    // XNU's exec_extract_strings aligns argv to the target pointer width.
    // Both native and Rosetta executables on supported macOS are 64-bit.
    // Skipping every NUL would skip empty argv entries and shift into envp.
    let aligned = (path_end + 1).next_multiple_of(8);
    let path = &strings[..path_end];
    let args = strings.get(aligned..)?;
    if path.is_empty()
        || strings[path_end..aligned].iter().any(|&byte| byte != 0)
        || count == 0
        || count > args.len()
    {
        return None;
    }
    Some((path, count, args))
}

fn command_strings(bytes: &[u8]) -> Option<(&[u8], usize, impl Iterator<Item = &[u8]>)> {
    let (path, count, args) = argument_block(bytes)?;
    if args.first() == Some(&0) {
        return None;
    }
    Some((path, count, args.split_inclusive(|&byte| byte == 0)))
}

fn parse_arguments(bytes: &[u8]) -> Option<Vec<OsString>> {
    let (_, count, mut arguments) = command_strings(bytes)?;
    (0..count)
        .map(|_| {
            Some(OsString::from_vec(
                arguments.next()?.strip_suffix(&[0])?.to_vec(),
            ))
        })
        .collect()
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SessionProcess {
    Gone,
    Running,
    Incomplete,
}

fn session_marker(bytes: &[u8], uuid: &[u8]) -> SessionProcess {
    match_marker(bytes, |value| value == uuid)
}

fn match_marker(bytes: &[u8], mut matches: impl FnMut(&[u8]) -> bool) -> SessionProcess {
    let Some((_, count, args)) = argument_block(bytes) else {
        return SessionProcess::Incomplete;
    };
    // Even an empty argv[0] occupies one of the argc slots before envp.
    let mut strings = args.split_inclusive(|&byte| byte == 0);
    if strings
        .nth(count - 1)
        .and_then(|arg| arg.strip_suffix(&[0]))
        .is_none()
    {
        return SessionProcess::Incomplete;
    }
    // XNU truncates KERN_PROCARGS2 at the end of argv for protected
    // processes. An empty environment also cannot prove a complete read.
    let mut complete = false;
    for entry in strings {
        let Some(entry) = entry.strip_suffix(&[0]) else {
            return SessionProcess::Incomplete;
        };
        if entry.is_empty() {
            break;
        }
        if entry
            .strip_prefix(b"ANYONE_SESSION_ID=")
            .is_some_and(&mut matches)
        {
            return SessionProcess::Running;
        }
        complete |= entry.contains(&b'=');
    }
    if complete {
        SessionProcess::Gone
    } else {
        SessionProcess::Incomplete
    }
}

/// Check only the current user's processes and retain only the existence of
/// an exact session marker. Processes can disappear during the scan.
pub(crate) fn session_process(uuid: &[u8]) -> io::Result<SessionProcess> {
    let mut bytes = argument_buffer()?;
    let mut result = SessionProcess::Gone;
    for pid in user_pids()? {
        match process_strings(pid, &mut bytes) {
            Ok(Some(bytes)) => match session_marker(bytes, uuid) {
                SessionProcess::Running => return Ok(SessionProcess::Running),
                SessionProcess::Incomplete => result = SessionProcess::Incomplete,
                SessionProcess::Gone => (),
            },
            // EINVAL can also mean the process vanished during the scan.
            Err(_) if !matches!(start_time(pid), Ok(None)) => {
                result = SessionProcess::Incomplete;
            }
            _ => (),
        }
    }
    Ok(result)
}

fn user_pids() -> io::Result<impl Iterator<Item = i32>> {
    const PROC_UID_ONLY: u32 = 4; // Darwin sys/proc_info.h
    // SAFETY: geteuid has no inputs or memory effects on the Rust side.
    let uid = unsafe { libc::geteuid() };
    let mut pids = vec![0i32; 256];
    let count = loop {
        let capacity = size_of_val(pids.as_slice());
        // SAFETY: the writable buffer contains capacity bytes of aligned PIDs.
        let n = unsafe {
            libc::proc_listpids(
                PROC_UID_ONLY,
                uid,
                pids.as_mut_ptr().cast(),
                capacity as c_int,
            )
        };
        if n <= 0 {
            return Err(io::Error::last_os_error());
        }
        let n = n as usize;
        if n < capacity {
            if !n.is_multiple_of(size_of::<i32>()) {
                return Err(io::ErrorKind::InvalidData.into());
            }
            break n / size_of::<i32>();
        }
        if pids.len() >= 65536 {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        pids.resize(pids.len() * 2, 0);
    };
    Ok(pids.into_iter().take(count).filter(|&pid| pid > 0))
}

/// A tool can leave its group and redirect all descriptors. It can still
/// belong to the original POSIX session, or explicitly carry our exact marker.
/// Never infer membership from argv, a shared path or another user's PID.
pub(crate) fn session_workers(
    targets: &HashSet<Uuid>,
    terminals: &HashMap<i32, Uuid>,
) -> io::Result<HashMap<Uuid, Vec<processes::Fingerprint>>> {
    let mut found = HashMap::new();
    if targets.is_empty() {
        return Ok(found);
    }
    let mut bytes = argument_buffer()?;
    for pid in user_pids()? {
        let mut owner = None;
        if !terminals.is_empty() {
            // SAFETY: getsid only queries this positive PID's session ID.
            let sid = unsafe { libc::getsid(pid) };
            owner = terminals.get(&sid).copied();
        }
        // Protected programs may not expose an environment. An unrelated
        // unreadable process is not evidence of a live tool. The uncertain
        // launch recovery path above still uses its stricter Incomplete result.
        if owner.is_none()
            && let Ok(Some(data)) = process_strings(pid, &mut bytes)
        {
            match_marker(data, |value| {
                owner = value
                    .try_into()
                    .ok()
                    .and_then(Uuid::new)
                    .filter(|id| id.as_bytes() == value && targets.contains(id));
                owner.is_some()
            });
        }
        if let Some(id) = owner
            && let Some(started_at) = start_time(pid)?
        {
            found
                .entry(id)
                .or_insert_with(Vec::new)
                .push(processes::Fingerprint { pid, started_at });
        }
    }
    Ok(found)
}

/// Vnode paths in a process's fd table. A closed/replaced fd may be skipped.
/// Returns None if the process vanished or an error if the list exceeded its cap.
pub fn open_files(pid: i32) -> io::Result<Option<Vec<PathBuf>>> {
    collect_vnodes(pid, None, |_, entry| vnode_path(&entry.info))
}

fn collect_vnodes<T>(
    pid: i32,
    deadline: Option<std::time::Instant>,
    mut select: impl FnMut(i32, &VnodeFdInfoWithPath) -> Option<T>,
) -> io::Result<Option<Vec<T>>> {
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
        if deadline.is_some_and(|limit| std::time::Instant::now() >= limit) {
            return Err(io::ErrorKind::TimedOut.into());
        }
        match vnode_entry(pid, fd.proc_fd) {
            Ok(Some(info)) => {
                paths.extend(select(fd.proc_fd, &info));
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

fn vnode_fd(pid: i32, fd: i32) -> io::Result<Option<libc::vnode_info_path>> {
    Ok(vnode_entry(pid, fd)?.map(|entry| entry.info))
}

fn vnode_entry(pid: i32, fd: i32) -> io::Result<Option<VnodeFdInfoWithPath>> {
    let mut info = MaybeUninit::<VnodeFdInfoWithPath>::uninit();
    // SAFETY: the flavor writes one vnode_fdinfowithpath into the matching
    // repr(C) buffer and is given the buffer's exact size.
    let n = unsafe {
        libc::proc_pidfdinfo(
            pid,
            fd,
            PROC_PIDFDVNODEPATHINFO,
            info.as_mut_ptr().cast(),
            size_of_val(&info) as c_int,
        )
    };
    if fixed_result::<VnodeFdInfoWithPath>(n)?.is_none() {
        return Ok(None);
    }
    // SAFETY: libproc reported writing the complete record.
    Ok(Some(unsafe { info.assume_init() }))
}

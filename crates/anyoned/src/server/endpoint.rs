use super::{
    SOCKET_NAME,
    poll::{Queue, cvt, retry},
};
use std::ffi::CString;
use std::fs::{self, DirBuilder, File, Metadata, OpenOptions, Permissions};
use std::io::{self, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::{
    ffi::OsStrExt,
    fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    net::{UnixListener, UnixStream},
};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const LOCK_NAME: &str = "anyoned.lock";
const LOG_NAME: &str = "anyoned.log";
const LOG_LIMIT: u64 = 1024 * 1024;
const UNIX_PATH_BYTES: usize = 104; // Darwin sockaddr_un.sun_path, including the NUL.

#[derive(Debug)]
pub struct InstanceLockHeld;

impl InstanceLockHeld {
    pub const EXIT_CODE: u8 = 75;
}

impl std::fmt::Display for InstanceLockHeld {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("anyoned lock is already held")
    }
}

impl std::error::Error for InstanceLockHeld {}

pub(super) fn socket_path(home: &Path) -> io::Result<PathBuf> {
    let path = home.join("run").join(SOCKET_NAME);
    let bytes = path.as_os_str().as_bytes();
    if bytes.len() >= UNIX_PATH_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "anyoned socket path is {} bytes ({} including NUL); maximum is {UNIX_PATH_BYTES} including NUL",
                bytes.len(),
                bytes.len() + 1
            ),
        ));
    }
    if bytes.contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "anyoned socket path contains NUL",
        ));
    }
    Ok(path)
}

pub(super) struct Endpoint {
    socket: Option<BoundSocket>, // Drop/unlink before releasing the lock below.
    path: PathBuf,
    directory: File,
    pub log: Log,
    uid: libc::uid_t,
    lock: File,
}

impl Endpoint {
    pub fn open(home: &Path, queue: &Queue) -> io::Result<Self> {
        let home: PathBuf = home.components().collect();
        let path = socket_path(&home)?;
        let dir = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
        // SAFETY: no arguments, reads the effective UID of this process.
        let uid = unsafe { libc::geteuid() };
        private_directory(&home, uid)?;
        private_directory(dir, uid)?;
        let directory = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_EVTONLY)
            .open(dir)?;
        let dir_metadata = directory.metadata()?;
        verify_directory(&dir_metadata, uid)?;
        verify_identity(&dir_metadata, &fs::symlink_metadata(dir)?)?;
        let lock_path = dir.join(LOCK_NAME);
        let lock = private_file(&lock_path, uid, false)?;
        // SAFETY: live fd, LOCK_NB avoids blocking the daemon on another owner.
        retry(|| cvt(unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) }))
            .map_err(|err| {
                if err.kind() == io::ErrorKind::WouldBlock {
                    io::Error::new(io::ErrorKind::AddrInUse, InstanceLockHeld)
                } else {
                    err
                }
            })?;
        verify_identity(&lock.metadata()?, &fs::symlink_metadata(&lock_path)?)?;
        let mut log = Log::new(dir, uid);
        queue.watch(
            directory.as_raw_fd() as usize,
            0,
            libc::EVFILT_VNODE,
            libc::EV_ADD | libc::EV_CLEAR,
            libc::NOTE_WRITE
                | libc::NOTE_DELETE
                | libc::NOTE_RENAME
                | libc::NOTE_REVOKE
                | libc::NOTE_ATTRIB,
        )?;
        match fs::symlink_metadata(&path) {
            Ok(meta) => remove_owned_socket(&path, &meta, uid)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => (),
            Err(error) => return Err(error),
        }
        let socket = BoundSocket::bind(path.clone(), queue, uid, true)?;
        log.record("daemon started");
        Ok(Self {
            socket: Some(socket),
            path,
            directory,
            log,
            uid,
            lock,
        })
    }

    pub fn accept(&self) -> io::Result<UnixStream> {
        let socket = self.socket.as_ref().ok_or(io::ErrorKind::NotConnected)?;
        socket.listener.accept().map(|(stream, _)| stream)
    }

    pub fn set_accepting(&mut self, queue: &Queue, enabled: bool) -> io::Result<()> {
        let Some(socket) = &self.socket else {
            return if enabled {
                Err(io::ErrorKind::NotConnected.into())
            } else {
                Ok(())
            };
        };
        let result = watch_listener(queue, &socket.listener, enabled);
        if result.is_err() {
            // Closing the listener removes any stale readiness filter. The
            // next recovery attempt can rebind; accepted streams stay live.
            self.socket = None;
        }
        result
    }

    pub fn check_peer(&mut self, socket: UnixStream) -> Option<UnixStream> {
        accept_peer(socket, self.uid, &mut self.log)
    }

    pub fn refresh(&mut self, queue: &Queue, accepting: bool) -> io::Result<()> {
        let dir = self.path.parent().ok_or(io::ErrorKind::InvalidInput)?;
        let meta = fs::symlink_metadata(dir)?;
        verify_directory(&meta, self.uid)?;
        verify_identity(&self.directory.metadata()?, &meta)?;
        verify_identity(
            &self.lock.metadata()?,
            &fs::symlink_metadata(dir.join(LOCK_NAME))?,
        )?;
        match fs::symlink_metadata(&self.path) {
            Ok(meta) => {
                if let Some(socket) = &self.socket {
                    verify_identity(&socket.metadata, &meta)?;
                    return self.set_accepting(queue, accepting);
                }
                // No listener remains, but an earlier unlink may have failed.
                // The runtime directory and held lock were verified above.
                remove_owned_socket(&self.path, &meta, self.uid)?;
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                if let Some(mut old) = self.socket.take() {
                    old.unlink_on_drop = false;
                }
            }
            Err(err) => return Err(err),
        }
        self.socket = Some(BoundSocket::bind(
            self.path.clone(),
            queue,
            self.uid,
            accepting,
        )?);
        self.log.record("rebound missing socket");
        Ok(())
    }
}

fn is_owned_socket(meta: &Metadata, uid: libc::uid_t) -> bool {
    meta.file_type().is_socket() && meta.uid() == uid
}

fn remove_owned_socket(path: &Path, meta: &Metadata, uid: libc::uid_t) -> io::Result<()> {
    if !is_owned_socket(meta, uid) {
        return Err(denied("not an owned socket at the anyoned socket path"));
    }
    fs::remove_file(path)
}

struct BoundSocket {
    path: PathBuf,
    listener: UnixListener,
    metadata: Metadata,
    unlink_on_drop: bool,
}

impl BoundSocket {
    fn bind(path: PathBuf, queue: &Queue, uid: libc::uid_t, accepting: bool) -> io::Result<Self> {
        let listener = UnixListener::bind(&path)?;
        let metadata = fs::symlink_metadata(&path).inspect_err(|_| {
            // BoundSocket's inode-aware Drop guard is not installed yet.
            // Clean up only if we can still verify a same-UID socket; a
            // persistent filesystem error leaves cleanup to the next refresh.
            if let Ok(meta) = fs::symlink_metadata(&path) {
                let _ = remove_owned_socket(&path, &meta, uid);
            }
        })?;
        if !is_owned_socket(&metadata, uid) {
            return Err(denied("unexpected socket identity after bind"));
        }
        let socket = Self {
            path,
            listener,
            metadata,
            unlink_on_drop: true,
        };
        chmod_no_follow(&socket.path, 0o600)?;
        let meta = fs::symlink_metadata(&socket.path)?;
        verify_identity(&socket.metadata, &meta)?;
        if meta.mode() & 0o7777 != 0o600 {
            return Err(denied("anyoned socket must have mode 0600"));
        }
        no_sigpipe(socket.listener.as_raw_fd())?;
        socket.listener.set_nonblocking(true)?;
        watch_listener(queue, &socket.listener, accepting)?;
        Ok(socket)
    }
}

fn watch_listener(queue: &Queue, listener: &UnixListener, enabled: bool) -> io::Result<()> {
    queue.watch(
        listener.as_raw_fd() as usize,
        0,
        libc::EVFILT_READ,
        libc::EV_ADD
            | if enabled {
                libc::EV_ENABLE
            } else {
                libc::EV_DISABLE
            },
        0,
    )
}

impl Drop for BoundSocket {
    fn drop(&mut self) {
        // Do not unlink a replacement path that we did not bind.
        if self.unlink_on_drop
            && fs::symlink_metadata(&self.path)
                .is_ok_and(|meta| verify_identity(&self.metadata, &meta).is_ok())
        {
            let _ = fs::remove_file(&self.path);
        }
    }
}

pub(super) fn no_sigpipe(fd: RawFd) -> io::Result<()> {
    let enabled: libc::c_int = 1;
    // SAFETY: caller keeps the socket open; the option reads a single int.
    cvt(unsafe {
        libc::setsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_NOSIGPIPE,
            std::ptr::from_ref(&enabled).cast(),
            size_of_val(&enabled) as libc::socklen_t,
        )
    })?;
    Ok(())
}

pub(super) fn size_output_buffer(fd: RawFd) {
    // Fit a full output frame and leave room for the next one while the peer
    // wakes up. The per-session ring still applies its own backpressure.
    let bytes: libc::c_int = 128 * 1024;
    // SAFETY: fd is an accepted Unix socket, and the option reads one int.
    unsafe {
        libc::setsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_SNDBUF,
            std::ptr::from_ref(&bytes).cast(),
            size_of_val(&bytes) as libc::socklen_t,
        );
    }
}

fn accept_peer(socket: UnixStream, uid: libc::uid_t, log: &mut Log) -> Option<UnixStream> {
    if check_peer(socket.as_raw_fd(), uid).is_ok() {
        Some(socket)
    } else {
        log.record("rejected socket peer: UID check failed");
        None
    }
}

fn check_peer(fd: RawFd, uid: libc::uid_t) -> io::Result<()> {
    let (mut peer, mut group) = (0, 0);
    // SAFETY: fd is a live connected Unix socket; both outputs are writable.
    cvt(unsafe { libc::getpeereid(fd, &mut peer, &mut group) })?;
    if peer != uid {
        return Err(denied("anyoned peer UID mismatch"));
    }
    Ok(())
}

fn private_directory(path: &Path, uid: libc::uid_t) -> io::Result<()> {
    DirBuilder::new().mode(0o700).recursive(true).create(path)?;
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_dir() || meta.uid() != uid {
        return Err(denied("anyoned directory is not an owned real directory"));
    }
    if meta.mode() & 0o7777 != 0o700 {
        chmod_no_follow(path, 0o700)?;
        let updated = fs::symlink_metadata(path)?;
        verify_identity(&meta, &updated)?;
        verify_directory(&updated, uid)?;
    }
    Ok(())
}

fn verify_directory(meta: &Metadata, uid: libc::uid_t) -> io::Result<()> {
    if meta.is_dir() && meta.uid() == uid && meta.mode() & 0o7777 == 0o700 {
        Ok(())
    } else {
        Err(denied(
            "anyoned directory must be owned, real, and mode 0700",
        ))
    }
}

fn verify_identity(first: &Metadata, second: &Metadata) -> io::Result<()> {
    if first.dev() == second.dev() && first.ino() == second.ino() {
        Ok(())
    } else {
        Err(denied("anyoned runtime path was replaced"))
    }
}

fn chmod_no_follow(path: &Path, mode: libc::mode_t) -> io::Result<()> {
    let path = CString::new(path.as_os_str().as_bytes())?;
    // SAFETY: live NUL-terminated pathname; lchmod does not follow a final symlink.
    cvt(unsafe { libc::lchmod(path.as_ptr(), mode) })?;
    Ok(())
}

fn private_file(path: &Path, uid: libc::uid_t, append: bool) -> io::Result<File> {
    let file = OpenOptions::new()
        .write(!append)
        .append(append)
        .create(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.uid() != uid || meta.nlink() != 1 {
        return Err(denied("anyoned lock/log is not an owned regular file"));
    }
    if meta.mode() & 0o7777 != 0o600 {
        file.set_permissions(Permissions::from_mode(0o600))?;
    }
    Ok(file)
}

fn denied(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, message)
}

pub(super) struct Log {
    path: PathBuf,
    file: Option<File>,
    uid: libc::uid_t,
    len: u64,
    retry_at: Option<Instant>,
}

impl Log {
    fn new(dir: &Path, uid: libc::uid_t) -> Self {
        Self {
            path: dir.join(LOG_NAME),
            file: None,
            uid,
            len: 0,
            retry_at: None,
        }
    }

    pub fn record(&mut self, message: &'static str) {
        // Only fixed diagnostics reach the log. On failure, drop the file
        // and retry on a later diagnostic, without a standalone idle wake.
        let now = Instant::now();
        if self.retry_at.is_some_and(|due| now < due) {
            return;
        }
        self.retry_at = None;
        if self.append(message.as_bytes()).is_err() {
            self.file = None;
            self.retry_at = Some(now + Duration::from_secs(1));
        }
    }

    fn append(&mut self, message: &[u8]) -> io::Result<()> {
        if self.file.is_none() {
            let file = private_file(&self.path, self.uid, true)?;
            self.len = file.metadata()?.len();
            self.file = Some(file);
        }
        let file = self.file.as_mut().ok_or(io::ErrorKind::NotConnected)?;
        let bytes = message.len() as u64 + 1;
        if self.len.saturating_add(bytes) > LOG_LIMIT {
            verify_identity(&file.metadata()?, &fs::symlink_metadata(&self.path)?)?;
            if self.len > LOG_LIMIT {
                file.set_len(LOG_LIMIT)?;
            }
            fs::rename(&self.path, self.path.with_file_name("anyoned.log.1"))?;
            *file = private_file(&self.path, self.uid, true)?;
            self.len = 0;
        }
        file.write_all(message)?;
        file.write_all(b"\n")?;
        self.len += bytes;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn refresh_rebinds_an_owned_stale_socket_without_a_listener() {
        let home = tempfile::tempdir_in("/tmp").unwrap();
        let queue = Queue::new().unwrap();
        let mut endpoint = Endpoint::open(home.path(), &queue).unwrap();
        let mut old = endpoint.socket.take().unwrap();
        old.unlink_on_drop = false; // Model a failed unlink on the previous listener.
        drop(old);
        assert!(
            fs::symlink_metadata(&endpoint.path)
                .unwrap()
                .file_type()
                .is_socket()
        );
        assert_eq!(
            endpoint.accept().unwrap_err().kind(),
            io::ErrorKind::NotConnected
        );

        endpoint.refresh(&queue, true).unwrap();
        let mut peer = UnixStream::connect(&endpoint.path).unwrap();
        let mut accepted = endpoint.accept().unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        accepted.write_all(b"ok").unwrap();
        let mut bytes = [0; 2];
        peer.read_exact(&mut bytes).unwrap();
        assert_eq!(&bytes, b"ok");
    }

    #[test]
    fn refresh_preserves_regular_files_and_symlinks_without_a_listener() {
        let home = tempfile::tempdir_in("/tmp").unwrap();
        let queue = Queue::new().unwrap();
        let mut endpoint = Endpoint::open(home.path(), &queue).unwrap();
        endpoint.socket = None;

        fs::write(&endpoint.path, b"keep this file").unwrap();
        assert_eq!(
            endpoint.refresh(&queue, true).unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
        assert_eq!(fs::read(&endpoint.path).unwrap(), b"keep this file");
        fs::remove_file(&endpoint.path).unwrap();

        let target = home.path().join("target.sock");
        let _target = UnixListener::bind(&target).unwrap();
        std::os::unix::fs::symlink(&target, &endpoint.path).unwrap();
        assert_eq!(
            endpoint.refresh(&queue, true).unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
        assert_eq!(fs::read_link(&endpoint.path).unwrap(), target);
        assert!(
            fs::symlink_metadata(&target)
                .unwrap()
                .file_type()
                .is_socket()
        );
    }

    #[test]
    fn rejected_peer_is_closed_and_logged_using_real_socket_credentials() {
        let home = tempfile::tempdir_in("/tmp").unwrap();
        let queue = Queue::new().unwrap();
        let mut endpoint = Endpoint::open(home.path(), &queue).unwrap();
        let (remote, mut client) = UnixStream::pair().unwrap();
        let simulated_uid = endpoint.uid.wrapping_add(1);
        assert!(accept_peer(remote, simulated_uid, &mut endpoint.log).is_none());
        assert_eq!(client.read(&mut [0]).unwrap(), 0);
        assert!(
            fs::read_to_string(endpoint.log.path.clone())
                .unwrap()
                .contains("UID check failed")
        );
    }

    #[test]
    fn log_rolls_over_to_a_single_private_backup() {
        let home = tempfile::tempdir_in("/tmp").unwrap();
        let queue = Queue::new().unwrap();
        let mut endpoint = Endpoint::open(home.path(), &queue).unwrap();
        let log = &mut endpoint.log;
        let backup = log.path.with_file_name("anyoned.log.1");
        log.file.as_ref().unwrap().set_len(LOG_LIMIT).unwrap();
        log.len = LOG_LIMIT;
        log.record("new log");
        assert_eq!(fs::read(&log.path).unwrap(), b"new log\n");
        assert_eq!(fs::metadata(&backup).unwrap().len(), LOG_LIMIT);
        assert_eq!(fs::metadata(&backup).unwrap().mode() & 0o7777, 0o600);
        log.file.as_ref().unwrap().set_len(LOG_LIMIT).unwrap();
        log.len = LOG_LIMIT;
        log.record("third log");
        assert_eq!(fs::read(&log.path).unwrap(), b"third log\n");
        let rolled = fs::read(backup).unwrap();
        assert!(rolled.starts_with(b"new log\n"));
        assert_eq!(rolled.len() as u64, LOG_LIMIT);
    }

    #[test]
    fn log_failure_backs_off_and_can_resume() {
        let home = tempfile::tempdir_in("/tmp").unwrap();
        let queue = Queue::new().unwrap();
        let mut endpoint = Endpoint::open(home.path(), &queue).unwrap();
        let log = &mut endpoint.log;
        let backup = log.path.with_file_name("anyoned.log.1");
        fs::create_dir(&backup).unwrap();
        log.file.as_ref().unwrap().set_len(LOG_LIMIT).unwrap();
        log.len = LOG_LIMIT;
        log.record("rotation will fail");
        assert!(log.file.is_none());
        let retry = log
            .retry_at
            .expect("rotation failure should schedule retry");
        if Instant::now() < retry {
            log.record("backed off");
            assert!(log.file.is_none());
        }
        fs::remove_dir(&backup).unwrap();
        log.retry_at = Some(Instant::now());
        log.record("recovered");
        assert_eq!(fs::read(&log.path).unwrap(), b"recovered\n");
    }
}

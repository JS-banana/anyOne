//! Launch a detached daemon without modifying process-global signal state.
use super::Attempt;
use std::{
    ffi::{CString, OsStr, c_void},
    fmt,
    fs::{DirBuilder, File, OpenOptions, Permissions},
    io::{self, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{
            ffi::OsStrExt,
            fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
            process::ExitStatusExt,
        },
    },
    path::{Path, PathBuf},
    process::ExitStatus,
    ptr,
};

// Darwin SDK sys/spawn.h; libc does not export SETSID here.
const POSIX_SPAWN_SETSID: libc::c_int = 0x0400;
const OPEN: &str = "/usr/bin/open";
const START_LOG: &str = "run/anyoned.start.log";

pub(in crate::io) fn replacement_version(binary: &Path) -> io::Result<String> {
    let version = anyoned::executable_identity(binary)?;
    let path = CString::new(binary.as_os_str().as_bytes())?;
    // SAFETY: path is a NUL-terminated string valid for this access check.
    if unsafe { libc::faccessat(libc::AT_FDCWD, path.as_ptr(), libc::X_OK, libc::AT_EACCESS) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(version)
}

#[derive(Clone, Copy)]
pub(super) enum Target<'a> {
    Direct(&'a Path),
    App(&'a Path),
}

pub(super) enum Started {
    Direct(Child),
    LockContended,
    App(File),
}

#[derive(Clone, Copy)]
pub(super) enum StartupStage {
    Open,
    Socket,
    Handshake,
}

#[derive(Debug)]
pub(super) struct StartupFailure(pub(super) String);

impl fmt::Display for StartupFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for StartupFailure {}

pub(super) fn report_start_error(
    mut log: &File,
    home: &Path,
    stage: StartupStage,
    error: io::Error,
) -> io::Error {
    if error.kind() == io::ErrorKind::Interrupted {
        return error;
    }
    let step = match stage {
        StartupStage::Open => OPEN,
        StartupStage::Socket => "the daemon socket",
        StartupStage::Handshake => "the daemon handshake",
    };
    let label = match stage {
        StartupStage::Open => "open",
        StartupStage::Socket => "socket",
        StartupStage::Handshake => "handshake",
    };
    crate::diag::report(
        crate::diag::Stage::DaemonStart,
        &format_args!("waiting for {label}: {}", error.kind()),
        error.raw_os_error(),
    );
    let detail = StartupFailure(format!(
        "anyoned startup failed while waiting for {step}: {error}. See {}",
        home.join(START_LOG).display()
    ));
    let _ = writeln!(log, "{detail}");
    io::Error::new(error.kind(), detail)
}

impl<'a> Target<'a> {
    pub(super) fn new(binary: &'a Path) -> Self {
        let bundle = (|| {
            let macos = binary.parent()?;
            let contents = macos.parent()?;
            let app = contents.parent()?;
            (binary.is_absolute()
                && macos.file_name()? == "MacOS"
                && contents.file_name()? == "Contents"
                && app.extension()? == "app"
                && bundle_executable_matches(app, binary.file_name()?))
            .then_some(app)
        })();
        bundle.map_or(Self::Direct(binary), Self::App)
    }

    pub(super) fn launch(self, home: &Path, attempt: &Attempt<'_>) -> io::Result<Started> {
        let mut log = open_log(home)?;
        match self {
            Self::Direct(binary) => {
                let result = spawn_direct(binary, home, &log);
                if let Err(error) = &result {
                    let _ = writeln!(log, "anyoned: posix_spawn: {error}");
                }
                result.map(Started::Direct)
            }
            Self::App(bundle) => {
                launch_app(bundle, home, &log, attempt)
                    .map_err(|error| report_start_error(&log, home, StartupStage::Open, error))?;
                Ok(Started::App(log))
            }
        }
    }
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFBundleExecutableKey: *const c_void;
    fn CFURLCreateFromFileSystemRepresentation(
        allocator: *const c_void,
        bytes: *const u8,
        len: isize,
        is_directory: u8,
    ) -> *const c_void;
    fn CFBundleCopyInfoDictionaryInDirectory(url: *const c_void) -> *const c_void;
    fn CFDictionaryGetValue(dictionary: *const c_void, key: *const c_void) -> *const c_void;
    fn CFStringCreateWithBytes(
        allocator: *const c_void,
        bytes: *const u8,
        len: isize,
        encoding: u32,
        is_external: u8,
    ) -> *const c_void;
    fn CFEqual(a: *const c_void, b: *const c_void) -> u8;
    fn CFRelease(value: *const c_void);
}

fn bundle_executable_matches(bundle: &Path, name: &OsStr) -> bool {
    const UTF8: u32 = 0x0800_0100; // kCFStringEncodingUTF8
    let path = bundle.as_os_str().as_bytes();
    let name = name.as_bytes();
    // SAFETY: the slices back the inputs for both create calls. Each non-null
    // create/copy result is released once. The dictionary owns the borrowed value.
    unsafe {
        let url = CFURLCreateFromFileSystemRepresentation(
            ptr::null(),
            path.as_ptr(),
            path.len() as isize,
            1,
        );
        if url.is_null() {
            return false;
        }
        let info = CFBundleCopyInfoDictionaryInDirectory(url);
        CFRelease(url);
        if info.is_null() {
            return false;
        }
        let actual = CFDictionaryGetValue(info, kCFBundleExecutableKey);
        let expected =
            CFStringCreateWithBytes(ptr::null(), name.as_ptr(), name.len() as isize, UTF8, 0);
        let matches = !actual.is_null() && !expected.is_null() && CFEqual(actual, expected) != 0;
        if !expected.is_null() {
            CFRelease(expected);
        }
        CFRelease(info);
        matches
    }
}

fn spawn_direct(binary: &Path, home: &Path, log: &File) -> io::Result<Child> {
    if !binary.is_absolute() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let argv = [CString::new(binary.as_os_str().as_bytes())?];
    // Session environments come from Spawn requests, not the daemon process.
    spawn(&argv, &[home_env(home)?], log, false)
}

fn launch_app(bundle: &Path, home: &Path, log: &File, attempt: &Attempt<'_>) -> io::Result<()> {
    let argv = open_arguments(bundle, home)?;
    let mut child = spawn(&argv, &[], log, true)?;
    loop {
        if let Some(status) = child.try_wait()? {
            return if status.success() {
                Ok(())
            } else {
                Err(io::Error::other(status.to_string()))
            };
        }
        let delay = match attempt.slice() {
            Ok(delay) => delay,
            Err(error) => {
                if let Some(pid) = child.0 {
                    // SAFETY: try_wait just observed our unreaped open process.
                    // LaunchServices owns any daemon it has already started.
                    unsafe { libc::kill(pid, libc::SIGKILL) };
                }
                return Err(error);
            }
        };
        std::thread::sleep(delay);
    }
}

fn home_env(home: &Path) -> io::Result<CString> {
    Ok(CString::new(
        [
            anyoned::HOME_VAR.as_bytes(),
            b"=",
            home.as_os_str().as_bytes(),
        ]
        .concat(),
    )?)
}

fn open_arguments(bundle: &Path, home: &Path) -> io::Result<Vec<CString>> {
    if !bundle.is_absolute() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let log = home.join(START_LOG);
    let env = home_env(home)?;
    [
        OPEN.as_bytes(),
        b"-g",
        b"-j",
        b"-n",
        b"--env",
        env.as_bytes(),
        b"--stdout",
        log.as_os_str().as_bytes(),
        b"--stderr",
        log.as_os_str().as_bytes(),
        bundle.as_os_str().as_bytes(),
    ]
    .into_iter()
    .map(|arg| CString::new(arg).map_err(io::Error::from))
    .collect()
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
        .open(home.join(START_LOG))?;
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

fn spawn(argv: &[CString], env: &[CString], log: &File, log_stdout: bool) -> io::Result<Child> {
    let pointers = |strings: &[CString]| {
        strings
            .iter()
            .map(|s| s.as_ptr().cast_mut())
            .chain(std::iter::once(ptr::null_mut()))
            .collect::<Vec<_>>()
    };
    let binary = argv[0].as_ptr();
    let argv = pointers(argv);
    let envp = pointers(env);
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
        check(libc::posix_spawn_file_actions_addopen(
            &mut actions.0,
            libc::STDIN_FILENO,
            c"/dev/null".as_ptr(),
            libc::O_RDONLY,
            0,
        ))?;
        if log_stdout {
            check(libc::posix_spawn_file_actions_adddup2(
                &mut actions.0,
                log.as_raw_fd(),
                libc::STDOUT_FILENO,
            ))?;
        } else {
            check(libc::posix_spawn_file_actions_addopen(
                &mut actions.0,
                libc::STDOUT_FILENO,
                c"/dev/null".as_ptr(),
                libc::O_WRONLY,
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
            binary,
            &actions.0,
            &attrs.0,
            argv.as_ptr(),
            envp.as_ptr(),
        ))?;
    }
    Ok(Child(Some(pid)))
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
        self.0.is_some() && matches!(self.try_wait(), Ok(None))
    }

    pub(super) fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        let Some(pid) = self.0 else {
            return Err(io::Error::from_raw_os_error(libc::ECHILD));
        };
        let status = wait(pid, libc::WNOHANG);
        if !matches!(status, Ok(None)) {
            self.0 = None;
        }
        status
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
                    let _ = wait(pid, 0);
                });
        }
    }
}

fn wait(pid: libc::pid_t, flags: libc::c_int) -> io::Result<Option<ExitStatus>> {
    loop {
        let mut status = 0;
        // SAFETY: pid is our positive child PID and status is writable.
        match unsafe { libc::waitpid(pid, &mut status, flags) } {
            0 => return Ok(None),
            -1 => {
                let error = io::Error::last_os_error();
                if error.kind() != io::ErrorKind::Interrupted {
                    return Err(error);
                }
            }
            _ => return Ok(Some(ExitStatus::from_raw(status))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::temp;
    use std::{
        fs,
        time::{Duration, Instant},
    };

    #[test]
    fn selects_only_a_bundles_main_executable() {
        let home = temp();
        let app = home.path().join("anyOne.app/Contents/Helpers/Tools.app");
        let bin = app.join("Contents/MacOS");
        fs::create_dir_all(&bin).unwrap();
        fs::write(
            app.join("Contents/Info.plist"),
            r#"<?xml version="1.0"?><plist version="1.0"><dict>
            <key>CFBundleExecutable</key><string>Tools</string>
            </dict></plist>"#,
        )
        .unwrap();
        let main = bin.join("Tools");
        let other = bin.join("anyoned");
        fs::write(&main, []).unwrap();
        fs::write(&other, []).unwrap();
        assert!(matches!(Target::new(&main), Target::App(path) if path == app));
        assert!(matches!(Target::new(&other), Target::Direct(path) if path == other));
        fs::remove_file(app.join("Contents/Info.plist")).unwrap();
        assert!(matches!(Target::new(&main), Target::Direct(path) if path == main));
        for binary in [
            "/Build/target/debug/anyoned",
            "/Build/not-an-app/Contents/MacOS/anyoned",
            "/Build/anyOne.app/Contents/Helpers/anyoned",
            "/Build/anyOne.app/Contents/MacOS/bin/anyoned",
        ] {
            let binary = Path::new(binary);
            assert!(matches!(Target::new(binary), Target::Direct(path) if path == binary));
        }
    }

    #[test]
    fn open_arguments_preserve_spaces_in_paths() {
        let app = "/tmp/An App.app";
        let home = "/tmp/测试 Home";
        let args = open_arguments(Path::new(app), Path::new(home)).unwrap();
        assert_eq!(
            args.iter()
                .map(|arg| arg.to_str().unwrap())
                .collect::<Vec<_>>(),
            [
                "/usr/bin/open",
                "-g",
                "-j",
                "-n",
                "--env",
                "ANYONE_HOME=/tmp/测试 Home",
                "--stdout",
                "/tmp/测试 Home/run/anyoned.start.log",
                "--stderr",
                "/tmp/测试 Home/run/anyoned.start.log",
                app,
            ]
        );
    }

    #[test]
    fn unsuccessful_open_returns_status_and_logs_its_output() {
        let home = temp();
        let app = home.path().join("No Such Application.app");
        let attempt = Attempt {
            deadline: Instant::now() + Duration::from_secs(5),
            stopping: &|| false,
        };
        let Err(error) = Target::App(&app).launch(home.path(), &attempt) else {
            panic!("expected open to fail");
        };
        let error = error.to_string();
        assert!(
            error.contains(OPEN) && error.contains("exit status"),
            "{error}"
        );
        let path = home.path().join(START_LOG);
        assert!(error.contains(&path.display().to_string()));
        assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
        let log = fs::read_to_string(path).unwrap();
        assert!(log.contains("No Such Application.app"), "{log}");
        assert!(log.contains(&error), "{log}");
    }

    #[test]
    fn timeout_stages_are_logged_and_kept_in_the_core_error() {
        let records = crate::diag::tests::recorded();
        let home = temp();
        let path = home.path().join(START_LOG);
        let log = open_log(home.path()).unwrap();
        for (stage, step) in [
            (StartupStage::Open, "/usr/bin/open"),
            (StartupStage::Socket, "the daemon socket"),
            (StartupStage::Handshake, "the daemon handshake"),
        ] {
            let error =
                report_start_error(&log, home.path(), stage, io::ErrorKind::TimedOut.into());
            assert_eq!(error.kind(), io::ErrorKind::TimedOut);
            let detail = error.to_string();
            assert!(detail.contains(&format!("waiting for {step}")), "{detail}");
            assert!(detail.contains("timed out"), "{detail}");
            assert!(detail.contains(&path.display().to_string()), "{detail}");
            assert!(fs::read_to_string(&path).unwrap().contains(&detail));
            assert_eq!(
                super::super::connect_error(error),
                crate::io::Error::DaemonStartup(detail)
            );
        }
        // The system log gets each stage and the error kind, but not the path.
        use crate::diag::{Level, tests::*};
        let records = snapshot(records);
        for label in ["open", "socket", "handshake"] {
            let line = format!("daemon-start: waiting for {label}: timed out");
            assert!(has(&records, Level::Error, &line), "{records:?}");
        }
        let home = home.path().display().to_string();
        assert!(!records.iter().any(|(_, text)| text.contains(&home)));
    }

    #[test]
    fn a_failed_connection_is_recorded_with_its_errno_before_it_becomes_a_system_error() {
        let records = crate::diag::tests::recorded();
        let refused = io::Error::from_raw_os_error(libc::ECONNREFUSED);
        assert_eq!(
            super::super::connect_error(refused),
            crate::io::Error::System
        );
        let line = format!(
            "daemon-connect: connection refused (errno {})",
            libc::ECONNREFUSED
        );
        let records = crate::diag::tests::snapshot(records);
        let error = crate::diag::Level::Error;
        assert!(
            crate::diag::tests::has(&records, error, &line),
            "{records:?}"
        );
    }
}

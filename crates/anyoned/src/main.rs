use anyoned::{
    bench_stats,
    server::{Config, InstanceLockHeld, Server},
};
use std::fs::OpenOptions;
use std::io::{self, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::path::PathBuf;
use std::process::ExitCode;

// Darwin pthread/qos.h; libc does not expose this entry point.
const QOS_CLASS_UTILITY: u32 = 0x11;
unsafe extern "C" {
    fn pthread_set_qos_class_self_np(class: u32, relative_priority: libc::c_int) -> libc::c_int;
}

fn setup_signals_and_qos() -> io::Result<()> {
    // SAFETY: this is the binary's main thread, before starting the server.
    // The local signal set is initialized before use, and no old mask is requested.
    let result = unsafe {
        let mut mask = 0;
        libc::sigemptyset(&mut mask);
        libc::sigaddset(&mut mask, libc::SIGTERM);
        libc::pthread_sigmask(libc::SIG_BLOCK, &mask, std::ptr::null_mut())
    };
    if result != 0 {
        return Err(io::Error::from_raw_os_error(result));
    }
    // SAFETY: restore the default disposition after Rust runtime startup;
    // each server socket suppresses SIGPIPE locally.
    if unsafe { libc::signal(libc::SIGPIPE, libc::SIG_DFL) } == libc::SIG_ERR {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: changes QoS of this thread only; relative priority 0 is valid.
    let result = unsafe { pthread_set_qos_class_self_np(QOS_CLASS_UTILITY, 0) };
    if result != 0 {
        return Err(io::Error::from_raw_os_error(result));
    }
    Ok(())
}

fn redirect_stdio() -> io::Result<()> {
    let null = OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/null")?;
    let null: OwnedFd = if null.as_raw_fd() <= 2 {
        // SAFETY: null is live; allocate outside stdio so its owner cannot
        // close one of the descriptors just redirected by dup2 below.
        let fd = unsafe { libc::fcntl(null.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 3) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: fcntl returned a fresh descriptor.
        unsafe { OwnedFd::from_raw_fd(fd) }
    } else {
        null.into()
    };
    for stdio in 0..=2 {
        // SAFETY: null is live, and replacing stdio is intentional in this bin.
        if unsafe { libc::dup2(null.as_raw_fd(), stdio) } < 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

fn run() -> io::Result<()> {
    let home = std::env::var_os(anyoned::HOME_VAR)
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .filter(|p| !p.is_empty())
                .map(|home| PathBuf::from(home).join(anyoned::DEFAULT_HOME))
        })
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "ANYONE_HOME and HOME are unset"))?;
    let mut config = Config::new(&home);
    config.watch_sigterm = true;
    setup_signals_and_qos()?;
    let server = Server::open(config)?;
    redirect_stdio()?;
    let result = server.serve(None);
    if bench_stats::ENABLED
        && let Ok(window) = std::fs::read_to_string(home.join(bench_stats::WINDOW))
        && let Ok(seconds) = window.parse::<f64>()
    {
        let path = home.join(bench_stats::FILE);
        let partial = path.with_extension("tmp");
        std::fs::write(&partial, bench_stats::report(seconds))?;
        std::fs::rename(partial, path)?;
    }
    result
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            let _ = writeln!(io::stderr().lock(), "anyoned: {error}");
            if error
                .get_ref()
                .is_some_and(|error| error.is::<InstanceLockHeld>())
            {
                ExitCode::from(InstanceLockHeld::EXIT_CODE)
            } else {
                ExitCode::FAILURE
            }
        }
    }
}

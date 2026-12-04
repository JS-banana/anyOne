use std::io::{self, Read};
use std::os::fd::AsRawFd;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

// Shared by the opt-in scan and concurrent-PTY benchmarks.
pub const WORKER_TREE: &str = r#"
    POSIX::setsid() >= 0 or die "setsid: $!";
    $SIG{HUP} = $SIG{TERM} = "IGNORE";
    for (1 .. 47) {
        my $pid = fork();
        defined $pid or die "fork: $!";
        if ($pid == 0) {
            idle($bus);
            POSIX::_exit(0);
        }
    }
    print $bus "READY $$\n";
    1 while wait() > 0;
"#;

pub fn count() -> usize {
    let result = Command::new("/bin/ps")
        .args(["-axo", "pid="])
        .output()
        .unwrap();
    assert!(result.status.success());
    result
        .stdout
        .split(|&byte| byte == b'\n')
        .filter(|line| !line.is_empty())
        .count()
}

pub struct Load(Option<Child>);

impl Load {
    pub fn reach(target: usize) -> Self {
        let needed = target.saturating_sub(count());
        if needed == 0 {
            return Self(None);
        }
        Self::spawn(needed, needed).expect("process load did not become ready")
    }

    fn spawn(needed: usize, fork_limit: usize) -> io::Result<Self> {
        let child = Command::new("/usr/bin/perl")
            .args([
                "-MPOSIX",
                "-e",
                r#"
                for (1 .. $ARGV[0]) {
                    my $pid = $_ <= $ARGV[1] ? fork() : undef;
                    if (!defined $pid) {
                        close STDOUT;
                        1 while wait() > 0;
                        exit 1;
                    }
                    if ($pid == 0) {
                        close STDOUT;
                        my $byte;
                        sysread(STDIN, $byte, 1);
                        POSIX::_exit(0);
                    }
                }
                $| = 1;
                print "ready\n";
                1 while wait() > 0;
            "#,
                &needed.to_string(),
                &fork_limit.to_string(),
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let mut load = Self(Some(child));
        let stdout = load.0.as_mut().unwrap().stdout.take().unwrap();
        read_ready(stdout, Duration::from_secs(10))?;
        Ok(load)
    }
}

fn read_ready(mut source: impl Read + AsRawFd, timeout: Duration) -> io::Result<()> {
    let deadline = Instant::now() + timeout;
    let mut line = [0; 6];
    let mut filled = 0;
    let mut watch = libc::pollfd {
        fd: source.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    while filled < line.len() {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        // SAFETY: poll borrows one live descriptor and writable pollfd storage.
        let rc = unsafe { libc::poll(&mut watch, 1, remaining.as_millis() as libc::c_int + 1) };
        if rc < 0 {
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                return Err(error);
            }
        } else if rc > 0 {
            let n = source.read(&mut line[filled..])?;
            if n == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            filled += n;
        }
    }
    if &line != b"ready\n" {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(())
}

#[test]
fn partial_fork_failure_closes_the_readiness_pipe() {
    assert!(
        matches!(Load::spawn(2, 1), Err(error) if error.kind() == io::ErrorKind::UnexpectedEof)
    );
}

#[test]
fn readiness_wait_has_a_deadline() {
    let (read, _open) = std::os::unix::net::UnixStream::pair().unwrap();
    assert_eq!(
        read_ready(read, Duration::from_millis(10))
            .unwrap_err()
            .kind(),
        io::ErrorKind::TimedOut
    );
}

impl Drop for Load {
    fn drop(&mut self) {
        if let Some(child) = &mut self.0 {
            // Every forked process only inherits the read end of stdin.
            drop(child.stdin.take());
            let _ = child.wait();
        }
    }
}

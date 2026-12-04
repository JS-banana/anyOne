use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};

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
        let child = Command::new("/usr/bin/perl")
            .args([
                "-MPOSIX",
                "-e",
                r#"
                for (1 .. $ARGV[0]) {
                    my $pid = fork();
                    defined $pid or die "fork: $!";
                    if ($pid == 0) {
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
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut load = Self(Some(child));
        let stdout = load.0.as_mut().unwrap().stdout.take().unwrap();
        let mut line = String::new();
        BufReader::new(stdout).read_line(&mut line).unwrap();
        assert_eq!(line.trim(), "ready");
        load
    }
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

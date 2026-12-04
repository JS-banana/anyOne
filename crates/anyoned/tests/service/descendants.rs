use super::*;
use anyoned::pty::CLOSE_GRACE;
use std::io;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command};

// The detached process publishes its PID before exec. Keep the marker until
// teardown so unwinding can clean it up even if startup assertions failed.
struct DetachedSleep(PathBuf);

impl DetachedSleep {
    fn pid(&self) -> Option<i32> {
        fs::read_to_string(&self.0)
            .ok()?
            .trim()
            .parse()
            .ok()
            .filter(|&pid| pid > 1)
    }

    fn ready(&self) -> i32 {
        eventually(|| self.pid().is_some());
        let pid = self.pid().unwrap();
        // SAFETY: getpgid is a query of the PID published by the fixture.
        assert_eq!(unsafe { libc::getpgid(pid) }, pid);
        pid
    }

    fn assert_gone(mut self, pid: i32) {
        eventually(|| pid_gone(pid));
        assert_gone(pid);
        self.0.clear();
    }
}

impl Drop for DetachedSleep {
    fn drop(&mut self) {
        if let Some(pid) = self.pid() {
            // SAFETY: the PID came from this test's private marker and is
            // expected to head the isolated group created by its own setsid.
            if unsafe { libc::getpgid(pid) } == pid {
                // SAFETY: signal only the recorded fixture PID, not a group.
                unsafe { libc::kill(pid, libc::SIGKILL) };
            }
            let deadline = Instant::now() + Duration::from_secs(2);
            while !pid_gone(pid) && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }
}

fn pid_gone(pid: i32) -> bool {
    // SAFETY: signal zero only checks if the specific PID exists.
    let result = unsafe { libc::kill(pid, 0) };
    result == -1 && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
}

fn detached_sleep(dispositions: &str, root: &str) -> String {
    detached_worker(
        &format!(
            r#"
            {dispositions}
            open my $marker, ">", "detached.pid" or die "open: $!";
            print {{$marker}} "$$\n";
            close $marker or die "close: $!";
            exec "/bin/sleep", 60 or die "exec: $!";
        "#
        ),
        root,
    )
}

fn detached_worker(worker: &str, root: &str) -> String {
    format!(
        r#"
        /usr/bin/perl -MPOSIX -e '
            POSIX::setsid() >= 0 or die "setsid: $!";
            {worker}
        ' </dev/null >/dev/null 2>&1 &
        {root}
    "#
    )
}

fn close(client: &mut Client, uuid: Uuid) {
    client.ok(Request::Close {
        request_id: 3,
        uuid,
    });
}

fn wait_detached(client: &mut Client, uuid: Uuid) {
    client.until(|message| *message == Message::Detached { uuid });
    assert!(client.list().is_empty());
}

struct Unrelated(Child);

impl Drop for Unrelated {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn close_hups_detached_sleep_and_leaves_unrelated_group_alone() {
    let daemon = Daemon::new();
    let mut client = daemon.client();
    let mut unrelated = Unrelated(
        Command::new("/bin/sleep")
            .arg("60")
            .process_group(0)
            .spawn()
            .unwrap(),
    );
    let unrelated_pid = unrelated.0.id() as i32;
    let sleeper = DetachedSleep(daemon.home().join("detached.pid"));
    let id = uuid(41);
    let root = client.spawn(daemon.home(), id, &detached_sleep("", "wait"));
    let pid = sleeper.ready();
    let start = Instant::now();
    close(&mut client, id);
    wait_detached(&mut client, id);
    let elapsed = start.elapsed();
    eprintln!("HUP close took {elapsed:?}");
    assert!(elapsed < CLOSE_GRACE);
    assert!(pid_gone(root));
    sleeper.assert_gone(pid);
    assert!(unrelated.0.try_wait().unwrap().is_none());
    drop(unrelated);
    assert!(pid_gone(unrelated_pid));
    assert_gone(unrelated_pid);
}

#[test]
fn close_terms_detached_sleep_after_root_is_reaped() {
    let daemon = Daemon::new();
    let mut client = daemon.client();
    let mut observer = daemon.client();
    let sleeper = DetachedSleep(daemon.home().join("detached.pid"));
    let id = uuid(42);
    let root = client.spawn(
        daemon.home(),
        id,
        &detached_sleep(r#"$SIG{HUP} = "IGNORE";"#, "wait"),
    );
    let pid = sleeper.ready();
    let start = Instant::now();
    close(&mut client, id);
    client.until(|message| matches!(message, Message::Exit { uuid, .. } if *uuid == id));
    assert!(pid_gone(root));
    let parent = Command::new("/bin/ps")
        .args(["-o", "ppid=", "-p", &pid.to_string()])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8(parent.stdout).unwrap().trim(), "1");
    let sessions = observer.list();
    assert_eq!(sessions.len(), 1);
    assert!(!sessions[0].group_alive);
    observer.error(Request::Shutdown { request_id: 4 }, ErrorCode::Busy);
    wait_detached(&mut client, id);
    let elapsed = start.elapsed();
    eprintln!("TERM close took {elapsed:?}");
    assert!(
        (CLOSE_GRACE..CLOSE_GRACE * 2).contains(&elapsed),
        "TERM close took {elapsed:?}"
    );
    sleeper.assert_gone(pid);
}

#[test]
fn close_kills_detached_sleep_that_ignores_hup_and_term() {
    let daemon = Daemon::new();
    let mut client = daemon.client();
    let sleeper = DetachedSleep(daemon.home().join("detached.pid"));
    let id = uuid(43);
    let root = client.spawn(
        daemon.home(),
        id,
        &detached_sleep(r#"$SIG{HUP} = $SIG{TERM} = "IGNORE";"#, "wait"),
    );
    let pid = sleeper.ready();
    let start = Instant::now();
    close(&mut client, id);
    wait_detached(&mut client, id);
    let elapsed = start.elapsed();
    eprintln!("KILL close took {elapsed:?}");
    assert!(elapsed >= CLOSE_GRACE * 2);
    assert!(pid_gone(root));
    sleeper.assert_gone(pid);
}

#[test]
fn close_finds_a_new_group_created_during_the_hup_grace_period() {
    let daemon = Daemon::new();
    let mut client = daemon.client();
    let worker = DetachedSleep(daemon.home().join("detached.pid"));
    let late = DetachedSleep(daemon.home().join("late.pid"));
    let id = uuid(45);
    let script = detached_worker(
        r#"
        sub ready {
            open my $marker, ">", $_[0] or die "open: $!";
            print {$marker} "$$\n";
            close $marker or die "close: $!";
        }
        $SIG{HUP} = sub {
            my $child = fork();
            defined $child or die "fork: $!";
            if ($child == 0) {
                POSIX::setsid() >= 0 or die "setsid: $!";
                ready("late.pid");
                exec "/bin/sleep", 60 or die "exec: $!";
            }
        };
        ready("detached.pid");
        sleep 60;
        sleep 60;
    "#,
        "wait",
    );
    let root = client.spawn(daemon.home(), id, &script);
    let pid = worker.ready();
    close(&mut client, id);
    let late_pid = late.ready();
    wait_detached(&mut client, id);
    assert!(pid_gone(root));
    worker.assert_gone(pid);
    late.assert_gone(late_pid);
}

#[test]
fn normal_root_exit_leaves_detached_sleep_running() {
    let daemon = Daemon::new();
    let mut client = daemon.client();
    let sleeper = DetachedSleep(daemon.home().join("detached.pid"));
    let id = uuid(44);
    let root = client.spawn(daemon.home(), id, &detached_sleep("", "IFS= read -r line"));
    let pid = sleeper.ready();
    client.send(Request::Input {
        request_id: 3,
        uuid: id,
        bytes: b"done\n".to_vec(),
    });
    client.until(|message| {
        *message
            == Message::Exit {
                uuid: id,
                exit: Exit::Code(0),
            }
    });
    assert!(pid_gone(root));
    client.ok(Request::Close {
        request_id: 4,
        uuid: id,
    });
    wait_detached(&mut client, id);
    assert!(!pid_gone(pid));
    drop(sleeper);
    assert!(pid_gone(pid));
    assert_gone(pid);
}

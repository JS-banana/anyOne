use super::*;
use anyoned::pty::CLOSE_GRACE;
use std::io;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command};

#[path = "../support/close_fixture.rs"]
mod fixture;

fn pid_gone(pid: i32) -> bool {
    // SAFETY: signal zero only checks if the specific PID exists.
    let result = unsafe { libc::kill(pid, 0) };
    result == -1 && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
}

fn close(client: &mut Client, uuid: Uuid) {
    client.ok(Request::Close {
        request_id: 3,
        uuid,
    });
}

fn wait_detached(client: &mut Client, uuid: Uuid, groups: &[i32]) {
    client.until(|message| *message == Message::Detached { uuid });
    for &pgid in groups {
        assert_gone(pgid);
    }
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
fn close_hups_detached_worker_and_leaves_unrelated_group_alone() {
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
    let listener = fixture::Listener::new(daemon.home());
    let script = fixture::script(
        r#"
        POSIX::setsid() >= 0 or die "setsid: $!";
        $SIG{HUP} = sub { print $bus "HUP\n"; exit 0 };
        print $bus "READY $$\n";
        idle($bus);
    "#,
        "wait",
    );
    let id = uuid(41);
    let root = client.spawn(daemon.home(), id, &script);
    let mut worker = listener.accept();
    let pid = worker.ready();
    let start = Instant::now();
    close(&mut client, id);
    wait_detached(&mut client, id, &[pid]);
    assert_eq!(worker.event(), "HUP");
    assert!(start.elapsed() < CLOSE_GRACE);
    assert!(pid_gone(root));
    eventually(|| pid_gone(pid));
    assert!(unrelated.0.try_wait().unwrap().is_none());
    drop(unrelated);
    assert!(pid_gone(unrelated_pid));
    assert_gone(unrelated_pid);
}

#[test]
fn close_terms_detached_worker_after_root_is_reaped() {
    let daemon = Daemon::new();
    let mut client = daemon.client();
    let listener = fixture::Listener::new(daemon.home());
    let script = fixture::script(
        r#"
        POSIX::setsid() >= 0 or die "setsid: $!";
        my $root = getppid();
        $SIG{HUP} = sub { print $bus "HUP\n" };
        $SIG{TERM} = sub {
            my $reaped = !kill(0, $root) && $!{ESRCH};
            print $bus "TERM ", getppid(), " ", $root, " ", ($reaped ? "ESRCH" : "present"), "\n";
            exit 0;
        };
        print $bus "READY $$\n";
        idle($bus);
    "#,
        "wait",
    );
    let id = uuid(42);
    let root = client.spawn(daemon.home(), id, &script);
    let mut worker = listener.accept();
    let pid = worker.ready();
    close(&mut client, id);
    client.until(|message| matches!(message, Message::Exit { uuid, .. } if *uuid == id));
    wait_detached(&mut client, id, &[pid]);
    assert_eq!(worker.event(), "HUP");
    assert_eq!(worker.event(), format!("TERM 1 {root} ESRCH"));
    assert_eq!(worker.event(), "");
    assert!(pid_gone(root));
    eventually(|| pid_gone(pid));
}

#[test]
fn close_kills_detached_worker_that_survives_hup_and_term() {
    let daemon = Daemon::new();
    let mut client = daemon.client();
    let listener = fixture::Listener::new(daemon.home());
    let script = fixture::script(
        r#"
        POSIX::setsid() >= 0 or die "setsid: $!";
        $SIG{HUP} = sub { print $bus "HUP\n" };
        $SIG{TERM} = sub { print $bus "TERM\n" };
        print $bus "READY $$\n";
        idle($bus);
    "#,
        "wait",
    );
    let id = uuid(43);
    let root = client.spawn(daemon.home(), id, &script);
    let mut worker = listener.accept();
    let pid = worker.ready();
    close(&mut client, id);
    wait_detached(&mut client, id, &[pid]);
    assert_eq!(worker.event(), "HUP");
    assert_eq!(worker.event(), "TERM");
    // The test still owns its end of the socket, so EOF did not stop the worker.
    assert_eq!(worker.event(), "");
    assert!(pid_gone(root));
    eventually(|| pid_gone(pid));
}

#[test]
fn close_finds_a_new_group_created_during_the_hup_grace_period() {
    let daemon = Daemon::new();
    let mut client = daemon.client();
    let listener = fixture::Listener::new(daemon.home());
    let script = fixture::script(
        r#"
        POSIX::setsid() >= 0 or die "setsid: $!";
        $SIG{HUP} = sub {
            my $child = fork();
            defined $child or die "fork: $!";
            if ($child == 0) {
                close $bus;
                POSIX::setsid() >= 0 or die "setsid: $!";
                $bus = connect_fixture();
                print $bus "READY $$\n";
                idle($bus);
                exit 0;
            }
        };
        print $bus "READY $$\n";
        idle($bus);
    "#,
        "wait",
    );
    let id = uuid(45);
    let root = client.spawn(daemon.home(), id, &script);
    let mut worker = listener.accept();
    let pid = worker.ready();
    close(&mut client, id);
    let mut late = listener.accept();
    let late_pid = late.ready();
    wait_detached(&mut client, id, &[pid, late_pid]);
    assert!(pid_gone(root));
    eventually(|| pid_gone(pid) && pid_gone(late_pid));
}

#[test]
fn close_rescans_when_the_last_root_group_member_calls_setsid() {
    close_rescans_after_setsid(false);
}

#[test]
fn close_after_root_reap_seeds_rescan_for_worker_that_calls_setsid() {
    close_rescans_after_setsid(true);
}

fn close_rescans_after_setsid(reap_first: bool) {
    let daemon = Daemon::new();
    let mut client = daemon.client();
    let listener = fixture::Listener::new(daemon.home());
    let script = fixture::script(
        r#"
        $SIG{HUP} = "IGNORE";
        print $bus "READY $$\n";
        my $arm;
        sysread($bus, $arm, 1) or exit 0;
        $SIG{HUP} = sub {
            $SIG{HUP} = "IGNORE";
            POSIX::setsid() >= 0 or die "setsid: $!";
            print $bus "SETSID\n";
        };
        $SIG{TERM} = sub { print $bus "TERM ", getppid(), "\n"; exit 0 };
        print $bus "ARMED\n";
        idle($bus);
    "#,
        if reap_first {
            "IFS= read -r line; exit 7"
        } else {
            "wait"
        },
    );
    let id = uuid(46);
    let pgid = client.spawn(daemon.home(), id, &script);
    let mut worker = listener.accept();
    let pid = worker.ready();
    // SAFETY: getpgid only queries the child reported by the fixture.
    assert_eq!(unsafe { libc::getpgid(pid) }, pgid);
    if reap_first {
        client.send(Request::Input {
            request_id: 3,
            uuid: id,
            bytes: b"done\n".to_vec(),
        });
        client.until(|message| {
            *message
                == Message::Exit {
                    uuid: id,
                    exit: Exit::Code(7),
                }
        });
        assert!(pid_gone(pgid));
        assert!(client.list()[0].group_alive);
    }
    // Closing the controlling terminal can send HUP on natural root exit.
    // Migrate only on the HUP from the explicit Close request.
    worker.write_all(b"a").unwrap();
    assert_eq!(worker.event(), "ARMED");
    close(&mut client, id);
    wait_detached(&mut client, id, &[pgid, pid]);
    assert_eq!(worker.event(), "SETSID");
    assert_eq!(worker.event(), "TERM 1");
    assert!(pid_gone(pgid));
    eventually(|| pid_gone(pid));
}

#[test]
fn normal_root_exit_leaves_detached_worker_running() {
    let daemon = Daemon::new();
    let mut client = daemon.client();
    let listener = fixture::Listener::new(daemon.home());
    let script = fixture::script(
        r#"
        POSIX::setsid() >= 0 or die "setsid: $!";
        print $bus "READY $$\n";
        idle($bus);
    "#,
        "IFS= read -r line",
    );
    let id = uuid(44);
    let root = client.spawn(daemon.home(), id, &script);
    let mut worker = listener.accept();
    let pid = worker.ready();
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
    close(&mut client, id);
    wait_detached(&mut client, id, &[]);
    assert!(!pid_gone(pid));
    drop(worker);
    eventually(|| pid_gone(pid));
    assert_gone(pid);
}

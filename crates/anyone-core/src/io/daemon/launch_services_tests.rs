use super::*;
use crate::{
    agents::tap_executable,
    io::{
        Error, RemoteEvent, RestartList, Runtime,
        test_support::{RealDaemon, eventually, recv, send, temp},
    },
};
use anyoned::protocol::{Size, Uuid};
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc,
    thread,
};
use tempfile::TempDir;

const TEST: &str = "io::daemon::launch_services_tests::launch_services_lifecycle";
const HOST_HOME: &str = "ANYONE_LAUNCH_SERVICES_TEST_HOST";
const DAEMON_ID: &str = "dev.anyone.app.daemon";
const UUID: [u8; 36] = *b"8c9f7d03-dd42-499d-8f42-7c245c3e95e8";

#[test]
#[ignore = "requires the signed App bundle from scripts/bundle-app.sh --check"]
fn launch_services_lifecycle() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let app = root.canonicalize().unwrap().join("build/check/anyOne.app");
    let daemon_app = app.join("Contents/Helpers/anyoned.app");
    let binary = daemon_app.join("Contents/MacOS/anyoned");
    if let Some(home) = env::var_os(HOST_HOME) {
        run_host(Path::new(&home), &binary);
        return;
    }
    if !gui_session() {
        println!("Skipping LaunchServices lifecycle test: no accessible macOS GUI session");
        return;
    }

    assert!(binary.is_file(), "run scripts/bundle-app.sh --check first");
    let tap = tap_executable(&binary);
    assert_eq!(tap, app.join("Contents/Helpers/anyone"));
    assert!(replacement_version(&tap).is_ok());

    let mut cleanup = Cleanup::new(temp());
    let home = cleanup.home().to_owned();
    let home = home.as_path();
    let direct = root.join("target/release/anyoned").canonicalize().unwrap();
    let (direct_peer, direct_pid, elapsed) = start(home, &direct);
    println!("Direct spawn to hello: {elapsed:.1?}");
    println!("Direct daemon: {}", ps(direct_pid));
    drop(direct_peer);

    let host = home.join("Host.app");
    let host_id = host_id(home);
    // Run the core in the test binary under a separate Foreground registration.
    make_app(&host, &host_id, &env::current_exe().unwrap(), false);
    let host_log = home.join("host.log");
    cleanup.pending = Pending::Host;
    let status = Command::new("/usr/bin/open")
        .args(["-g", "-j", "-n", "--env"])
        .arg(format!("{HOST_HOME}={}", home.display()))
        .arg("--stdout")
        .arg(&host_log)
        .arg("--stderr")
        .arg(&host_log)
        .arg(&host)
        .args(["--args", "--ignored", "--exact", TEST, "--nocapture"])
        .stdin(Stdio::null())
        .status()
        .unwrap();
    assert!(status.success(), "open test host: {status}");

    let ready = home.join("ready");
    eventually(|| {
        ready.exists()
            || fs::read_to_string(&host_log).is_ok_and(|s| s.contains("test result: FAILED"))
    });
    let host_output = fs::read_to_string(&host_log).unwrap_or_default();
    let pids = fs::read_to_string(ready).unwrap_or_else(|_| panic!("host failed:\n{host_output}"));
    println!("{host_output}");
    let [host_pid, daemon_pid, sleep_pid] = pids
        .split_whitespace()
        .map(|pid| pid.parse::<i32>().unwrap())
        .collect::<Vec<_>>()
        .try_into()
        .unwrap();
    assert_ne!(daemon_pid, direct_pid);
    assert!(observe::start_time(direct_pid).unwrap().is_none());
    let [host_asn, daemon_asn] = ["host.asn", "daemon.asn"].map(|name| {
        fs::read_to_string(home.join(name)).expect("host must record both registration numbers")
    });

    eventually(|| {
        observe::start_time(host_pid).unwrap().is_none() && app_info(&host_asn).unwrap().is_none()
    });
    println!("Host PID {host_pid} exited and {host_asn} disappeared");
    let info = app_info(&daemon_asn)
        .unwrap()
        .expect("daemon registration after host exit");
    assert!(info.contains(&format!("pid = {daemon_pid} ")));
    println!("Daemon after host exit: {}", ps(daemon_pid));
    println!("Sleep after host exit:  {}", ps(sleep_pid));

    let Handshake::Ready(socket, None, _) = connect(home, Some(&binary), false, || false).unwrap()
    else {
        panic!("expected to reconnect to the same daemon");
    };
    assert_eq!(peer_pid(&socket).unwrap(), daemon_pid);
    let mut socket = blocking(socket).unwrap();
    send(&mut socket, Request::List { request_id: 3 }).unwrap();
    let Message::Sessions {
        request_id: 3,
        sessions,
    } = recv(&mut socket).unwrap()
    else {
        panic!("expected the session inventory");
    };
    assert_eq!(sessions.len(), 1);
    let session = &sessions[0];
    assert_eq!(session.uuid, uuid());
    assert_eq!(session.pid, sleep_pid);
    assert!(session.group_alive && session.exit.is_none());
    println!("List after reconnect: PID {sleep_pid}, group alive, no exit status");

    cleanup.finish(socket, Some(&daemon_asn)).unwrap();
    eventually(|| observe::start_time(sleep_pid).unwrap().is_none());
    println!("After socket close and shutdown: both PIDs and {daemon_asn} are gone");

    let mut cold_cleanup = Cleanup::new(
        tempfile::Builder::new()
            .prefix("at cold ")
            .tempdir_in("/tmp")
            .unwrap(),
    );
    let cold_home = cold_cleanup.home().to_owned();
    cold_cleanup.pending = Pending::App;
    let (peer, pid, elapsed) = start(&cold_home, &binary);
    println!("LaunchServices cold launch to hello: {elapsed:.1?}");
    assert_eq!(ps_ids(pid), (1, pid));
    let (asn, _) = daemon_registration(pid)
        .unwrap()
        .expect("cold daemon registration");
    cold_cleanup.finish(peer, Some(&asn)).unwrap();

    cleanup_waits_for_a_late_daemon(&binary);
    socket_timeout_reaches_spawn_and_restart();
}

fn run_host(home: &Path, binary: &Path) {
    let host_pid = std::process::id() as i32;
    let host_id = host_id(home);
    let host = app_info(&host_pid.to_string())
        .unwrap()
        .expect("test process must be registered");
    assert!(host.contains("type=\"Foreground\""));
    assert!(host.contains(&format!("bundleID=\"{host_id}\"")));
    fs::write(home.join("host.asn"), asn(&host).unwrap()).unwrap();
    fs::write(home.join("host.pid.tmp"), host_pid.to_string()).unwrap();
    fs::rename(home.join("host.pid.tmp"), home.join("host.pid")).unwrap();
    println!("Registered host: {host}");
    let (mut peer, daemon_pid, elapsed) = start(home, binary);
    println!("Automatic replacement through LaunchServices to hello: {elapsed:.1?}");
    let (daemon_asn, daemon) = daemon_registration(daemon_pid)
        .unwrap()
        .expect("daemon registration");
    assert!(daemon.contains("type=\"BackgroundOnly\""));
    fs::write(home.join("daemon.asn"), daemon_asn).unwrap();
    println!("Registered daemon: {daemon}");
    assert_eq!(ps_ids(daemon_pid), (1, daemon_pid));
    assert_eq!(
        fs::read_to_string(home.join("run/anyoned.log"))
            .unwrap()
            .matches("daemon started")
            .count(),
        2
    );

    send(
        &mut peer,
        Request::Spawn {
            request_id: 2,
            uuid: uuid(),
            argv: vec!["/bin/sleep".into(), "600".into()],
            cwd: home.to_str().unwrap().into(),
            env: vec![("TERM".into(), "xterm-256color".into())],
            size: Size {
                cols: 80,
                rows: 24,
                cell_w: 8,
                cell_h: 16,
            },
        },
    )
    .unwrap();
    let Message::Spawned {
        request_id: 2, pid, ..
    } = recv(&mut peer).unwrap()
    else {
        panic!("expected the sleep session to start");
    };
    assert_eq!(ps_ids(pid), (daemon_pid, pid));
    // SAFETY: getsid only queries the just-spawned test session's PID.
    assert_eq!(unsafe { libc::getsid(pid) }, pid);
    let ready = home.join("ready.tmp");
    fs::write(&ready, format!("{host_pid} {daemon_pid} {pid}")).unwrap();
    fs::rename(ready, home.join("ready")).unwrap();
}

fn start(home: &Path, binary: &Path) -> (UnixStream, i32, Duration) {
    let start = Instant::now();
    let state = connect(home, Some(binary), true, || false).unwrap_or_else(|error| {
        let log = fs::read_to_string(home.join("run/anyoned.start.log")).unwrap_or_default();
        panic!("{error}\n{log}");
    });
    let elapsed = start.elapsed();
    let Handshake::Ready(socket, None, _) = state else {
        let log = fs::read_to_string(home.join("run/anyoned.start.log")).unwrap_or_default();
        panic!("expected matching daemon identity, got {state:?}\n{log}");
    };
    let pid = peer_pid(&socket).unwrap();
    (blocking(socket).unwrap(), pid, elapsed)
}

fn gui_session() -> bool {
    // SAFETY: geteuid takes no arguments and does not modify process state.
    let uid = unsafe { libc::geteuid() };
    Command::new("/bin/launchctl")
        .args(["print", &format!("gui/{uid}")])
        .output()
        .is_ok_and(|out| out.status.success())
        && Command::new("/usr/bin/lsappinfo")
            .arg("list")
            .output()
            .is_ok_and(|out| out.status.success())
}

fn host_id(home: &Path) -> String {
    format!(
        "dev.anyone.test.{}",
        home.file_name().unwrap().to_str().unwrap()
    )
}

fn make_app(app: &Path, bundle_id: &str, source: &Path, background: bool) -> PathBuf {
    let contents = app.join("Contents");
    fs::create_dir_all(contents.join("MacOS")).unwrap();
    let binary = contents.join("MacOS/fixture");
    fs::copy(source, &binary).unwrap();
    let background = if background { "<true/>" } else { "<false/>" };
    fs::write(
        contents.join("Info.plist"),
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>fixture</string>
<key>CFBundleIdentifier</key><string>{bundle_id}</string>
<key>CFBundleName</key><string>anyOne LaunchServices Test</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>LSBackgroundOnly</key>{background}
</dict></plist>"#
        ),
    )
    .unwrap();
    assert!(
        Command::new("/usr/bin/codesign")
            .args(["--force", "--sign", "-"])
            .arg(app)
            .status()
            .unwrap()
            .success()
    );
    binary
}

fn app_info(app: &str) -> io::Result<Option<String>> {
    let out = Command::new("/usr/bin/lsappinfo")
        .args(["info", "-app", app])
        .output()?;
    if !out.status.success() {
        return Err(io::Error::other(out.status.to_string()));
    }
    let info = String::from_utf8_lossy(&out.stdout);
    Ok((!info.trim().is_empty()).then(|| info.into_owned()))
}

fn asn(info: &str) -> Option<String> {
    let (_, serial) = info.lines().next()?.rsplit_once(" ASN:")?;
    Some(format!("ASN:{}", serial.trim()))
}

fn daemon_registration(pid: libc::pid_t) -> io::Result<Option<(String, String)>> {
    let Some(info) = app_info(&pid.to_string())? else {
        return Ok(None);
    };
    if !info.contains(&format!("bundleID=\"{DAEMON_ID}\"")) {
        return Ok(None);
    }
    Ok(asn(&info).map(|asn| (asn, info)))
}

fn ps(pid: i32) -> String {
    let output = Command::new("/bin/ps")
        .args([
            "-p",
            &pid.to_string(),
            "-o",
            "ppid=,pgid=,pid=,tty=,tpgid=,command=",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "expected PID {pid} to still be alive"
    );
    String::from_utf8(output.stdout).unwrap().trim().into()
}

fn ps_ids(pid: i32) -> (i32, i32) {
    let row = ps(pid);
    let mut fields = row.split_whitespace();
    (
        fields.next().unwrap().parse().unwrap(),
        fields.next().unwrap().parse().unwrap(),
    )
}

fn uuid() -> Uuid {
    Uuid::new(UUID).unwrap()
}

fn blocking(socket: UnixStream) -> io::Result<UnixStream> {
    socket.set_nonblocking(false)?;
    socket.set_read_timeout(Some(Duration::from_secs(2)))?;
    socket.set_write_timeout(Some(Duration::from_secs(2)))?;
    Ok(socket)
}

fn close_and_shutdown(socket: &mut UnixStream, attempt: &Attempt<'_>) -> io::Result<()> {
    send(
        socket,
        Request::Close {
            request_id: 4,
            uuid: uuid(),
        },
    )?;
    match recv(socket)? {
        Message::Ok { request_id: 4 }
        | Message::Error {
            request_id: 4,
            code: ErrorCode::UnknownSession,
            ..
        } => (),
        reply => return Err(io::Error::other(format!("close: {reply:?}"))),
    }
    loop {
        send(socket, Request::Shutdown { request_id: 5 })?;
        match recv(socket)? {
            Message::Ok { request_id: 5 } => return Ok(()),
            Message::Error {
                request_id: 5,
                code: ErrorCode::Busy,
                ..
            } => {
                thread::sleep(attempt.slice()?);
            }
            reply => return Err(io::Error::other(format!("shutdown: {reply:?}"))),
        }
    }
}

fn stop_and_wait(socket: UnixStream, asn: Option<&str>, attempt: &Attempt<'_>) -> io::Result<()> {
    let pid = peer_pid(&socket)?;
    let started_at = observe::start_time(pid)?;
    close_and_shutdown(&mut blocking(socket)?, attempt)?;
    loop {
        let alive = started_at.is_some() && observe::start_time(pid)? == started_at;
        let registered = match asn {
            Some(asn) => app_info(asn)?.is_some(),
            None => false,
        };
        if !alive && !registered {
            return Ok(());
        }
        thread::sleep(attempt.slice()?);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Pending {
    Direct,
    Host,
    App,
    Done,
}

struct Cleanup {
    dir: Option<TempDir>,
    pending: Pending,
}

impl Cleanup {
    fn new(dir: TempDir) -> Self {
        Self {
            dir: Some(dir),
            pending: Pending::Direct,
        }
    }

    fn home(&self) -> &Path {
        self.dir.as_ref().unwrap().path()
    }

    fn finish(&mut self, socket: UnixStream, asn: Option<&str>) -> io::Result<()> {
        let attempt = Attempt {
            deadline: Instant::now() + Duration::from_secs(8),
            stopping: &|| false,
        };
        stop_and_wait(socket, asn, &attempt)?;
        self.pending = Pending::Done;
        Ok(())
    }

    fn recover(&mut self) -> io::Result<()> {
        if self.pending == Pending::Done {
            return Ok(());
        }

        let home = self.home();
        if self.pending == Pending::Host {
            // The host may still be replacing the direct daemon. Wait for it to
            // exit before inspecting the socket, while allowing for a late open.
            let attempt = Attempt {
                deadline: Instant::now() + Duration::from_secs(8),
                stopping: &|| false,
            };
            while let Ok(delay) = attempt.slice() {
                if let Ok(pid) = fs::read_to_string(home.join("host.pid"))
                    && let Ok(pid) = pid.parse()
                    && observe::start_time(pid)?.is_none()
                {
                    break;
                }
                thread::sleep(delay);
            }
        }

        let attempt = Attempt {
            deadline: Instant::now() + Duration::from_secs(8),
            stopping: &|| false,
        };
        loop {
            match connect_existing(home, || false) {
                Ok(Handshake::Ready(socket, _, _)) => {
                    let pid = peer_pid(&socket)?;
                    let asn = daemon_registration(pid)?.map(|(asn, _)| asn);
                    stop_and_wait(socket, asn.as_deref(), &attempt)?;
                    if self.pending == Pending::Direct || asn.is_some() {
                        self.pending = Pending::Done;
                        return Ok(());
                    }
                }
                Ok(Handshake::Absent) if self.pending == Pending::Direct => return Ok(()),
                Err(error) if self.pending == Pending::Direct => return Err(error),
                _ => (),
            }
            thread::sleep(attempt.slice()?);
        }
    }
}

impl Drop for Cleanup {
    fn drop(&mut self) {
        if let Err(error) = self.recover()
            && let Some(dir) = self.dir.take()
        {
            // A request handed to LaunchServices can outlive the test's deadline.
            // Keep the home if we could not confirm that instance's shutdown.
            eprintln!(
                "Could not confirm test daemon cleanup in {}: {error}",
                dir.keep().display()
            );
        }
    }
}

fn cleanup_waits_for_a_late_daemon(binary: &Path) {
    let mut cleanup = Cleanup::new(temp());
    let home = cleanup.home().to_owned();
    cleanup.pending = Pending::App;
    thread::scope(|scope| {
        scope.spawn(|| {
            thread::sleep(Duration::from_millis(200));
            let attempt = Attempt {
                deadline: Instant::now() + APP_START_TIMEOUT,
                stopping: &|| false,
            };
            assert!(matches!(
                launch::Target::new(binary).launch(&home, &attempt).unwrap(),
                launch::Started::App(_)
            ));
        });
        cleanup.recover().unwrap();
    });
    assert!(cleanup.pending == Pending::Done);
    println!("Failure cleanup waited for the delayed daemon and its ASN to disappear");
}

fn socket_timeout_reaches_spawn_and_restart() {
    let daemon = RealDaemon::new();
    let home = daemon.home();
    let (old, old_pid, _) = start(home, daemon.executable());
    drop(old);
    let fixtures = temp();
    let binary = make_app(
        &fixtures.path().join("Silent.app"),
        &host_id(fixtures.path()),
        Path::new("/usr/bin/true"),
        true,
    );
    let (tx, rx) = mpsc::channel();
    let runtime = Runtime::start_with_remote(
        Box::new(|_, _| {}),
        Some(binary),
        Some(home.into()),
        Some(Box::new(move |event| {
            let _ = tx.send(event);
        })),
    )
    .unwrap();
    let Error::DaemonStartup(detail) = runtime
        .spawn(crate::io::Spawn {
            argv: vec!["/usr/bin/true".into()],
            cwd: home.into(),
            size: Size {
                cols: 80,
                rows: 24,
                cell_w: 8,
                cell_h: 16,
            },
        })
        .err()
        .expect("silent helper should time out")
    else {
        panic!("expected the startup timeout detail after automatic replacement");
    };
    assert!(observe::start_time(old_pid).unwrap().is_none());
    assert!(matches!(
        rx.recv_timeout(Duration::from_secs(2)).unwrap(),
        RemoteEvent::DaemonReplacementPending(_)
    ));
    let log = home.join("run/anyoned.start.log");
    assert!(
        detail.contains("waiting for the daemon socket: timed out"),
        "{detail}"
    );
    assert!(detail.contains(&log.display().to_string()), "{detail}");
    assert!(fs::read_to_string(&log).unwrap().contains(&detail));

    runtime.list_restarted_daemon().unwrap();
    let RemoteEvent::DaemonRestartList(RestartList::After, Err(Error::DaemonStartup(retry))) = rx
        .recv_timeout(APP_START_TIMEOUT + Duration::from_secs(2))
        .unwrap()
    else {
        panic!("expected the same startup timeout on the update retry");
    };
    assert_eq!(retry, detail);
    assert_eq!(fs::read_to_string(log).unwrap().matches(&detail).count(), 2);
    println!("{detail}");
}

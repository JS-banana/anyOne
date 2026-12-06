use super::*;
use crate::{
    agents::tap_executable,
    io::test_support::{eventually, recv, send, temp},
};
use anyoned::protocol::{Size, Uuid};
use std::{
    env, fs,
    path::Path,
    process::{Command, Stdio},
    thread,
};

const TEST: &str = "io::daemon::launch_services_tests::launch_services_lifecycle";
const HOST_HOME: &str = "ANYONE_LAUNCH_SERVICES_TEST_HOST";
const DAEMON_ID: &str = "dev.anyone.app.daemon";
const UUID: [u8; 36] = *b"8c9f7d03-dd42-499d-8f42-7c245c3e95e8";

#[test]
#[ignore = "requires the signed App bundle from scripts/bundle-app.sh"]
fn launch_services_lifecycle() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let app = root.canonicalize().unwrap().join("build/anyOne.app");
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

    assert!(binary.is_file(), "run scripts/bundle-app.sh first");
    let tap = tap_executable(&binary);
    assert_eq!(tap, app.join("Contents/Helpers/anyone"));
    assert!(replacement_version(&tap).is_ok());

    let dir = temp();
    let home = dir.path();
    let _cleanup = Cleanup(home);
    let direct = root.join("target/release/anyoned").canonicalize().unwrap();
    let (direct_peer, direct_pid, elapsed) = start(home, &direct);
    println!("Direct spawn to hello: {elapsed:.1?}");
    println!("Direct daemon: {}", ps(direct_pid));
    drop(direct_peer);

    let host = home.join("Host.app");
    let host_id = host_id(home);
    make_host(&host, &host_id);
    let host_log = home.join("host.log");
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

    eventually(|| {
        observe::start_time(host_pid).unwrap().is_none() && registration(&host_id, &host).is_none()
    });
    println!("Host PID {host_pid} exited and its LaunchServices registration disappeared");
    println!("Daemon after host exit: {}", ps(daemon_pid));
    println!("Sleep after host exit:  {}", ps(sleep_pid));

    let Handshake::Ready(socket, None) = connect(home, Some(&binary), false, || false).unwrap()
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

    close_and_shutdown(home).unwrap();
    eventually(|| {
        observe::start_time(daemon_pid).unwrap().is_none()
            && observe::start_time(sleep_pid).unwrap().is_none()
            && registration(DAEMON_ID, &daemon_app).is_none()
    });
    println!("After socket close and shutdown: both PIDs and the daemon registration are gone");

    let cold_home = home.join("cold home");
    let _cold_cleanup = Cleanup(&cold_home);
    let (peer, pid, elapsed) = start(&cold_home, &binary);
    println!("LaunchServices cold launch to hello: {elapsed:.1?}");
    assert_eq!(ps_ids(pid), (1, pid));
    drop(peer);
    close_and_shutdown(&cold_home).unwrap();
    eventually(|| {
        observe::start_time(pid).unwrap().is_none()
            && registration(DAEMON_ID, &daemon_app).is_none()
    });
}

fn run_host(home: &Path, binary: &Path) {
    let host_pid = std::process::id() as i32;
    let host_app = home.join("Host.app");
    let host_id = host_id(home);
    let host = registration(&host_id, &host_app).expect("test process must be a registered app");
    assert!(host.contains("type=\"Foreground\""));
    println!("Registered host: {host}");
    let (mut peer, daemon_pid, elapsed) = start(home, binary);
    println!("Automatic replacement through LaunchServices to hello: {elapsed:.1?}");
    let daemon_app = binary.ancestors().nth(3).unwrap();
    let daemon =
        registration(DAEMON_ID, daemon_app).expect("expected the daemon's own registration");
    assert!(daemon.contains("type=\"BackgroundOnly\""));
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
    let Handshake::Ready(socket, None) = state else {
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

fn make_host(app: &Path, bundle_id: &str) {
    let contents = app.join("Contents");
    fs::create_dir_all(contents.join("MacOS")).unwrap();
    // The test binary itself runs the core under a separate Foreground App registration.
    fs::copy(env::current_exe().unwrap(), contents.join("MacOS/host")).unwrap();
    fs::write(
        contents.join("Info.plist"),
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>host</string>
<key>CFBundleIdentifier</key><string>{bundle_id}</string>
<key>CFBundleName</key><string>anyOne LaunchServices Test</string>
<key>CFBundlePackageType</key><string>APPL</string>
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
}

fn registration(bundle_id: &str, app: &Path) -> Option<String> {
    let out = Command::new("/usr/bin/lsappinfo")
        .arg("list")
        .output()
        .unwrap();
    assert!(out.status.success());
    let listing = String::from_utf8_lossy(&out.stdout);
    let id = format!("bundleID=\"{bundle_id}\"");
    let path = format!("bundle path=\"{}\"", app.display());
    let lines: Vec<_> = listing.lines().map(str::trim).collect();
    lines
        .windows(4)
        .find(|row| row[0] == id && row[1] == path)
        .map(|row| row.join("\n"))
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

fn close_and_shutdown(home: &Path) -> io::Result<()> {
    let Handshake::Ready(socket, _) = connect_existing(home, || false)? else {
        return Ok(());
    };
    let mut socket = blocking(socket)?;
    send(
        &mut socket,
        Request::Close {
            request_id: 4,
            uuid: uuid(),
        },
    )?;
    match recv(&mut socket)? {
        Message::Ok { request_id: 4 }
        | Message::Error {
            request_id: 4,
            code: ErrorCode::UnknownSession,
            ..
        } => (),
        reply => return Err(io::Error::other(format!("close: {reply:?}"))),
    }
    let attempt = Attempt {
        deadline: Instant::now() + Duration::from_secs(6),
        stopping: &|| false,
    };
    loop {
        send(&mut socket, Request::Shutdown { request_id: 5 })?;
        match recv(&mut socket)? {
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

struct Cleanup<'a>(&'a Path);

impl Drop for Cleanup<'_> {
    fn drop(&mut self) {
        if let Err(error) = close_and_shutdown(self.0) {
            eprintln!("Failed to clean up isolated daemon: {error}");
        }
    }
}

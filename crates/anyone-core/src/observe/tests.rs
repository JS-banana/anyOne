use super::*;
use std::fs::File;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};

struct Sleeper(Child);

impl Drop for Sleeper {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn start_time_matches_ps_and_detects_pid_reuse() {
    let pid = std::process::id() as i32;
    let start = start_time(pid).unwrap().unwrap();
    let stamp = Command::new("/bin/ps")
        .env("LC_ALL", "C")
        .env("TZ", "UTC")
        .args(["-o", "lstart=", "-p", &pid.to_string()])
        .output()
        .unwrap();
    assert!(stamp.status.success());
    let stamp = std::str::from_utf8(&stamp.stdout).unwrap();
    let seconds = Command::new("/bin/date")
        .env("LC_ALL", "C")
        .env("TZ", "UTC")
        .args(["-j", "-f", "%a %b %e %T %Y", stamp.trim(), "+%s"])
        .output()
        .unwrap();
    assert!(seconds.status.success());
    let seconds: i64 = std::str::from_utf8(&seconds.stdout)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert_eq!(start / 1_000_000, seconds);
    assert_eq!(
        confirm_old_process(pid, start).unwrap(),
        OldProcess::StillRunning
    );
    assert_eq!(
        confirm_old_process(pid, start + 1).unwrap(),
        OldProcess::Gone
    );
    assert_eq!(
        start_time(-1).unwrap_err().kind(),
        io::ErrorKind::InvalidInput
    );
}

#[test]
fn exited_process_is_missing() {
    let mut child = Command::new("/usr/bin/true").spawn().unwrap();
    let pid = child.id() as i32;
    assert!(child.wait().unwrap().success());
    assert_eq!(start_time(pid).unwrap(), None);
    assert_eq!(confirm_old_process(pid, 0).unwrap(), OldProcess::Gone);
    assert_eq!(open_files(pid).unwrap(), None);
}

#[test]
fn opens_vnodes_and_grows_past_initial_capacity() {
    let temp = tempfile::Builder::new()
        .prefix("obs")
        .tempdir_in("/tmp")
        .unwrap();
    let paths = (0..96)
        .map(|i| temp.path().join(i.to_string()))
        .collect::<Vec<_>>();
    let _files = paths
        .iter()
        .map(|path| File::create(path).unwrap())
        .collect::<Vec<_>>();
    let files = open_files(std::process::id() as i32).unwrap().unwrap();
    for path in paths {
        assert!(files.contains(&path.canonicalize().unwrap()));
    }
}

#[test]
fn writable_rollout_requires_a_non_stdio_writer_in_the_actual_sessions_root() {
    use std::io::Write;
    use std::os::unix::fs::MetadataExt;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let tmp = tempfile::tempdir_in("/tmp").unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let dir = root.join("2026/12/12");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("rollout-2026-12-12T10-10-10-12345678-1234-1234-1234-123456789abc.jsonl");
    std::fs::write(&path, b"probe").unwrap();
    let pid = std::process::id() as i32;
    let _read = File::open(&path).unwrap();
    assert!(
        processes::writable_rollouts(pid, &root, deadline)
            .unwrap()
            .unwrap()
            .is_empty()
    );
    // A read/write resume fd can be at EOF before it wrote a single byte.
    use std::io::{Seek, SeekFrom};
    let mut write = File::options().read(true).append(true).open(&path).unwrap();
    assert_eq!(write.seek(SeekFrom::End(0)).unwrap(), 5);
    assert!(
        processes::writable_rollouts(pid, &root, deadline)
            .unwrap()
            .unwrap()
            .is_empty()
    );
    write.write_all(b"\n").unwrap();
    let files = processes::writable_rollouts(pid, &root, deadline)
        .unwrap()
        .unwrap();
    assert_eq!(files.len(), 1);
    let (file, offset) = &files[0];
    assert_eq!(file.path, path);
    assert_eq!(file.inode, write.metadata().unwrap().ino());
    assert_eq!(file.device, write.metadata().unwrap().dev());
    assert_eq!(*offset, 6);
    assert_eq!(file.len, 6);
    assert!(
        processes::writable_rollouts(pid, &dir, deadline)
            .unwrap()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn observes_child_cwd_and_executable() {
    let temp = tempfile::Builder::new()
        .prefix("obs")
        .tempdir_in("/tmp")
        .unwrap();
    let child = Sleeper(
        Command::new("/bin/sleep")
            .arg("30")
            .current_dir(temp.path())
            .stdin(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let pid = child.0.id() as i32;
    assert_eq!(cwd(pid).unwrap(), Some(temp.path().canonicalize().unwrap()));
    assert_eq!(
        executable(pid).unwrap().as_deref(),
        Some(std::path::Path::new("/bin/sleep"))
    );
    assert_eq!(arguments(pid).unwrap().unwrap(), ["/bin/sleep", "30"]);
}

#[test]
fn parses_darwin_arguments_without_copying_the_environment() {
    let mut buffer = 3i32.to_ne_bytes().to_vec();
    buffer.extend_from_slice(b"/path/to/node\0\0\0node\0/path/to/pi\0\0PRIVATE=fixture\0");
    let argv = parse_arguments(&buffer).unwrap();
    assert_eq!(argv, ["node", "/path/to/pi", ""]);
    assert_eq!(
        crate::agents::AgentKind::from_process(&argv, None),
        crate::agents::AgentKind::Pi
    );
    assert!(parse_arguments(&buffer[..12]).is_none());
    let mut truncated = 2i32.to_ne_bytes().to_vec();
    truncated.extend_from_slice(b"/node\0\0\0node\0unterminated");
    assert!(parse_arguments(&truncated).is_none());
}

#[test]
fn discovers_node_after_it_rewrites_argv_to_pi() {
    use crate::{agents::AgentKind, test_support::eventually};
    use processes::{InvocationArgs, Source, Stdout};

    let temp = tempfile::Builder::new()
        .prefix("obs")
        .tempdir_in("/tmp")
        .unwrap();
    let dir = temp.path().canonicalize().unwrap();
    let output = dir.join("stdout");
    let child = match Command::new("node")
        .args([
            "-e",
            "process.title=\"pi\"; setTimeout(()=>{},5000)",
            "--",
            "-p",
            "x",
        ])
        .current_dir(&dir)
        .env_clear()
        .envs(std::env::var_os("PATH").map(|path| ("PATH", path)))
        .stdin(Stdio::null())
        .stdout(File::create(&output).unwrap())
        .spawn()
    {
        Ok(child) => Sleeper(child),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            eprintln!("skipping rewritten title test: node was not found on PATH");
            return;
        }
        Err(error) => panic!("could not start node: {error}"),
    };
    let pid = child.0.id() as i32;
    eventually(|| {
        arguments(pid).is_ok_and(|args| {
            args.is_some_and(|args| {
                args.len() > 1 && args[0] == "pi" && args[1..].iter().all(|arg| arg.is_empty())
            })
        })
    });
    let session = crate::test_support::uuid();
    let (owner, candidate) = InvocationArgs::new()
        .unwrap()
        .read(pid, Source::Descendant(session))
        .unwrap()
        .unwrap();
    assert_eq!(owner, session);
    assert_eq!(candidate.details.agent, AgentKind::Pi);
    assert!(candidate.details.model.is_none());
    assert!(candidate.details.effort.is_none());
    assert!(candidate.details.output.is_none());
    assert_eq!(candidate.details.cwd, Some(dir));
    let Some(Stdout::NonTerminal(Some(stdout))) = candidate.stdout else {
        panic!("rewritten title discovery must retain the sampled stdout file");
    };
    assert_eq!(stdout.path, output);
}

#[test]
fn session_environment_scan_matches_only_the_exact_marker() {
    let uuid = b"99a48fb0-903d-4f14-878e-201481a3b977";
    let text = std::str::from_utf8(uuid).unwrap();
    let child = Sleeper(crate::test_support::session_marker_child(text));
    crate::test_support::eventually(|| {
        matches!(session_process(uuid), Ok(SessionProcess::Running))
    });
    let absent = b"99a48fb0-903d-4f14-878e-201481a3b978";
    let times = |id, expected| {
        let mut values = (0..12)
            .map(|_| {
                let start = std::time::Instant::now();
                assert_eq!(
                    session_process(id).unwrap() == SessionProcess::Running,
                    expected
                );
                start.elapsed()
            })
            .collect::<Vec<_>>();
        values.sort();
        (values[values.len() / 2], *values.last().unwrap())
    };
    eprintln!(
        "proc environment scan (P50, max): hit {:?}, full miss {:?}",
        times(uuid, true),
        times(absent, false)
    );
    drop(child);
    assert_ne!(session_process(uuid).unwrap(), SessionProcess::Running);
}

#[test]
#[ignore = "child process for testing read-only session marker scans"]
fn session_marker_child_fixture() {
    if std::env::var_os("ANYONE_SESSION_ID").is_some() {
        let _ = io::Read::read(&mut io::stdin(), &mut [0]);
    }
}

#[test]
fn session_marker_distinguishes_hidden_environment_from_a_complete_miss() {
    let mut buffer = 2i32.to_ne_bytes().to_vec();
    buffer.extend_from_slice(b"/path/to/agent\0\0agent\0ANYONE_SESSION_ID=match\0");
    assert_eq!(
        session_marker(&buffer, b"match"),
        SessionProcess::Incomplete
    );
    buffer.extend_from_slice(b"HOME=/fixture\0");
    assert_eq!(session_marker(&buffer, b"match"), SessionProcess::Gone);
    buffer.extend_from_slice(b"ANYONE_SESSION_ID=match\0");
    assert_eq!(session_marker(&buffer, b"match"), SessionProcess::Running);
    assert_eq!(
        session_marker(&buffer[..buffer.len() - 1], b"match"),
        SessionProcess::Incomplete
    );
}

#[test]
fn empty_darwin_argv_zero_does_not_shift_into_the_environment() {
    let uuid = crate::test_support::uuid();
    let id = std::str::from_utf8(uuid.as_bytes()).unwrap();
    let child = Sleeper(
        Command::new(std::env::current_exe().unwrap())
            .arg0("")
            .args([
                "--exact",
                "observe::tests::session_marker_child_fixture",
                "--ignored",
            ])
            .env_clear()
            .env("ANYONE_SESSION_ID", id)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let mut buffer = argument_buffer().unwrap();
    let bytes = process_strings(child.0.id() as i32, &mut buffer)
        .unwrap()
        .unwrap();
    assert_eq!(&bytes[..4], &4i32.to_ne_bytes());
    let path_end = bytes[4..].iter().position(|&byte| byte == 0).unwrap();
    let offset = 4 + (path_end + 1).next_multiple_of(8);
    let marker = format!("ANYONE_SESSION_ID={id}\0");
    assert!(
        bytes[offset..]
            .starts_with(b"\0--exact\0observe::tests::session_marker_child_fixture\0--ignored\0")
    );
    let mut skipped = bytes[offset + 1..].split_inclusive(|&b| b == 0);
    assert_eq!(skipped.nth(3), Some(marker.as_bytes()));
    assert!(parse_arguments(bytes).is_none());
    // argv[0] is not a usable command, but the environment still starts
    // after exactly argc strings, including the empty one.
    assert_eq!(
        session_marker(bytes, uuid.as_bytes()),
        SessionProcess::Running
    );
    let found = session_workers(&HashSet::from([uuid]), &HashMap::new()).unwrap();
    assert_eq!(found[&uuid][0].pid, child.0.id() as i32);
    let mut args = 2i32.to_ne_bytes().to_vec();
    args.extend_from_slice(b"/bin/sh\0\0ANYONE_SESSION_ID=fixture\0HOME=/fixture\0");
    assert_eq!(session_marker(&args, b"fixture"), SessionProcess::Gone);
}

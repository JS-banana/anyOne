use super::*;
use std::fs::File;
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
}

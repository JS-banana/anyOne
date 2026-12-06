use super::*;
use std::fs;
use std::os::unix::fs::PermissionsExt;

#[test]
fn parses_porcelain_and_numstat_records() {
    let mut status = parse_status(
        concat!(
            "# branch.oid deadbeef\0# branch.head topic\0# branch.ab +1 -0\0",
            "1 .M N... 100644 100644 100644 a b space and\nnewline\0",
            "1 .D N... 100644 100644 000000 a b deletion\0",
            "2 R. N... 100644 100644 100644 a b R100 renamed\0? old\nname\0",
            "2 C. N... 100644 100644 100644 a b C100 copied\0source\0",
            "u DU N... 100644 000000 100644 000000 a b c conflict\0",
            "? untracked\0! ignored\0",
        )
        .as_bytes(),
    )
    .unwrap();

    assert_eq!(status.head, b"topic");
    assert_eq!(status.files.len(), 6);
    assert_eq!(status.files[Path::new("copied")].kind, ChangeKind::Copied);
    assert_eq!(
        status.files[Path::new("conflict")].kind,
        ChangeKind::Conflicted
    );
    assert!(!status.files[Path::new("conflict")].available);
    assert!(!status.files[Path::new("deletion")].available);
    assert_eq!(
        status.files[Path::new("untracked")].kind,
        ChangeKind::Untracked
    );
    assert_eq!(
        apply_numstat(
            b"4\t3\tspace and\nnewline\0-\t-\tcopied\0\x31\t2\t\0? old\nname\0renamed\0",
            &mut status.files,
        ),
        Some((5, 5))
    );
    assert_eq!(
        status.files[Path::new("space and\nnewline")].lines,
        Some((4, 3))
    );
    assert_eq!(status.files[Path::new("renamed")].lines, Some((1, 2)));
    assert_eq!(status.files[Path::new("copied")].lines, None);
}

struct Repo {
    temp: tempfile::TempDir,
    env: Vec<(OsString, OsString)>,
    git: PathBuf,
}

impl Repo {
    fn new() -> Self {
        let temp = tempfile::tempdir_in("/tmp").unwrap();
        let mut env: Vec<_> = env::vars_os()
            .filter(|(key, _)| !key.as_bytes().starts_with(b"GIT_"))
            .collect();
        env.extend([
            ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
            ("GIT_CONFIG_GLOBAL".into(), "/dev/null".into()),
        ]);
        let git = Probe {
            env: &env,
            deadline: Instant::now() + TIMEOUT,
            max_output: MAX_OUTPUT,
        }
        .git_path()
        .expect("these tests require installed Git");
        let repo = Self { temp, env, git };
        repo.run(&["init", "-q", "-b", "test"]);
        repo
    }

    fn path(&self) -> &Path {
        self.temp.path()
    }

    fn run(&self, args: &[&str]) -> Vec<u8> {
        let output = Command::new(&self.git)
            .current_dir(self.path())
            .env_clear()
            .envs(self.env.iter().cloned())
            .args([
                "--no-optional-locks",
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "user.email=test@example.invalid",
                "-c",
                "user.name=Test",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        output.stdout
    }

    fn write(&self, path: &str, data: &[u8]) {
        fs::write(self.path().join(path), data).unwrap();
    }

    fn collect(&self) -> GitSummary {
        collect_changes(self.path(), &self.env).unwrap().unwrap()
    }
}

#[test]
fn collects_real_working_tree_changes_with_ambient_git_overrides() {
    let mut repo = Repo::new();
    repo.write("modified", b"a\nb\n");
    repo.write("deleted", b"one\ntwo\n");
    repo.write("old name\n", b"renamed\n");
    repo.write("binary", b"\0old");
    repo.run(&["add", "."]);
    repo.run(&["commit", "-qm", "initial"]);

    repo.write("modified", b"a\nc\nd\n");
    repo.run(&["add", "modified"]);
    repo.write("modified", b"a\nc\nd\ne\n");
    repo.write("added", b"new\nfile\n");
    repo.run(&["add", "added"]);
    fs::remove_file(repo.path().join("deleted")).unwrap();
    repo.run(&["mv", "old name\n", "new name\n"]);
    repo.write("binary", b"\0new");
    fs::create_dir(repo.path().join("new folder")).unwrap();
    repo.write("new folder/one", b"one\n");
    repo.write("new folder/two", b"two\n");
    let other = Repo::new();
    repo.env.extend([
        ("GIT_DIR".into(), other.path().join(".git").into_os_string()),
        (
            "GIT_COMMON_DIR".into(),
            other.path().join(".git").into_os_string(),
        ),
        ("GIT_WORK_TREE".into(), other.path().as_os_str().to_owned()),
        (
            "GIT_INDEX_FILE".into(),
            other.path().join(".git/index").into_os_string(),
        ),
        (
            "GIT_OBJECT_DIRECTORY".into(),
            other.path().join(".git/objects").into_os_string(),
        ),
    ]);

    let summary = repo.collect();
    assert_eq!(summary.branch, "test");
    assert_eq!(summary.changed_files, 7);
    assert_eq!((summary.lines_added, summary.lines_removed), (5, 3));
    assert_eq!(
        summary
            .files
            .iter()
            .map(|f| (f.path.to_str().unwrap(), f.kind, f.lines, f.available))
            .collect::<Vec<_>>(),
        vec![
            ("added", ChangeKind::Added, Some((2, 0)), true),
            ("deleted", ChangeKind::Deleted, Some((0, 2)), false),
            ("binary", ChangeKind::Modified, None, true),
            ("modified", ChangeKind::Modified, Some((3, 1)), true),
            ("new name\n", ChangeKind::Renamed, Some((0, 0)), true),
            ("new folder/one", ChangeKind::Untracked, Some((0, 0)), true),
            ("new folder/two", ChangeKind::Untracked, Some((0, 0)), true),
        ]
    );
}

#[test]
fn unborn_detached_clean_and_non_repository() {
    let repo = Repo::new();
    repo.write("new", b"first\n");
    repo.run(&["add", "new"]);
    repo.write("new", b"first\nsecond\n");
    let summary = repo.collect();
    assert_eq!(summary.branch, "test");
    assert_eq!(
        (
            summary.changed_files,
            summary.lines_added,
            summary.lines_removed
        ),
        (1, 2, 0)
    );
    repo.run(&["add", "new"]);
    repo.run(&["commit", "-qm", "initial"]);
    repo.run(&["checkout", "--detach", "-q"]);
    let branch = repo.run(&["rev-parse", "--short", "HEAD"]);
    let summary = repo.collect();
    assert_eq!(summary.branch.as_bytes(), lines::<1>(&branch).unwrap()[0]);
    assert_eq!(summary.changed_files, 0);
    let non_repo = tempfile::tempdir_in("/tmp").unwrap();
    assert_eq!(collect_changes(non_repo.path(), &repo.env).unwrap(), None);
}

#[test]
fn timestamp_only_change_does_not_refresh_or_lock_index() {
    let repo = Repo::new();
    repo.write("tracked", b"unchanged\n");
    repo.run(&["add", "tracked"]);
    repo.run(&["commit", "-qm", "initial"]);
    repo.run(&["config", "diff.autoRefreshIndex", "true"]);

    let git_dir = repo.path().join(".git");
    let index = git_dir.join("index");
    let lock = git_dir.join("index.lock");
    let index_bytes = fs::read(&index).unwrap();
    let modified = |path: &Path| fs::metadata(path).unwrap().modified().unwrap();
    let index_mtime = modified(&index);
    let past = index_mtime - Duration::from_secs(60);
    fs::File::open(repo.path().join("tracked"))
        .unwrap()
        .set_modified(past)
        .unwrap();
    // Backdate the directory so even a lock created and removed during the
    // probe would leave a different mtime regardless of timestamp resolution.
    fs::File::open(&git_dir)
        .unwrap()
        .set_modified(past)
        .unwrap();
    let git_dir_mtime = modified(&git_dir);
    assert!(!lock.exists());

    assert_eq!(repo.collect().changed_files, 0);
    assert_eq!(fs::read(&index).unwrap(), index_bytes);
    assert_eq!(modified(&index), index_mtime);
    assert_eq!(modified(&git_dir), git_dir_mtime);
    assert!(!lock.exists());
}

#[test]
fn probes_do_not_write_inherited_trace_files() {
    let mut repo = Repo::new();
    let trace_files = [
        "GIT_TRACE",
        "GIT_TRACE_SETUP",
        "GIT_TRACE_PERFORMANCE",
        "GIT_TRACE2_EVENT",
    ]
    .map(|key| (key, repo.path().join(".git").join(key)));
    repo.env.extend(
        trace_files
            .iter()
            .map(|(key, path)| ((*key).into(), path.as_os_str().to_owned())),
    );

    assert_eq!(
        discover_project(repo.path(), &repo.env)
            .unwrap()
            .branch
            .as_deref(),
        Some("test")
    );
    assert_eq!(repo.collect().changed_files, 0);
    for (_, path) in trace_files {
        assert!(!path.exists(), "unexpected trace file: {}", path.display());
    }
}

#[test]
fn missing_promisor_blob_fails_without_calling_the_remote() {
    let mut repo = Repo::new();
    repo.write("tracked", b"old\n");
    repo.run(&["add", "tracked"]);
    repo.run(&["commit", "-qm", "initial"]);
    let hash = repo.run(&["rev-parse", "HEAD:tracked"]);
    let [hash] = lines(&hash).unwrap();
    let hash = std::str::from_utf8(hash).unwrap();
    let git_dir = repo.path().join(".git");
    fs::remove_file(git_dir.join("objects").join(&hash[..2]).join(&hash[2..])).unwrap();
    repo.write("tracked", b"changed\n");

    // The promisor remote is a local fixture that records any fetch attempt.
    let remote = git_dir.join("remote-probe");
    fs::write(
        &remote,
        b"#!/bin/sh\n: > \"${0%/*}/remote-called\"\nexit 1\n",
    )
    .unwrap();
    fs::set_permissions(&remote, fs::Permissions::from_mode(0o700)).unwrap();
    repo.run(&["config", "protocol.ext.allow", "always"]);
    repo.run(&["config", "remote.origin.promisor", "true"]);
    repo.run(&[
        "config",
        "remote.origin.url",
        &format!("ext::{}", remote.display()),
    ]);
    repo.env.push(("GIT_NO_LAZY_FETCH".into(), "0".into()));

    assert!(collect_changes(repo.path(), &repo.env).is_err());
    assert!(!git_dir.join("remote-called").exists());
}

#[test]
fn caps_rows_after_sorting_but_counts_every_file() {
    let repo = Repo::new();
    for index in 0..501 {
        repo.write(&format!("file-{index:03}"), b"one\n");
    }
    repo.run(&["add", "."]);
    let summary = repo.collect();
    assert_eq!(
        (
            summary.changed_files,
            summary.lines_added,
            summary.files.len()
        ),
        (501, 501, 500)
    );
    assert_eq!(summary.files.last().unwrap().path, Path::new("file-499"));
}

#[test]
fn ten_thousand_untracked_files_keep_only_five_hundred_slots() {
    let repo = Repo::new();
    fs::create_dir(repo.path().join("untracked")).unwrap();
    for index in 0..10_000 {
        repo.write(&format!("untracked/file-{index:05}"), b"");
    }

    let summary = repo.collect();
    assert_eq!(summary.changed_files, 10_000);
    assert_eq!(summary.files.len(), 500);
    assert!(summary.files.capacity() <= 500);
}

#[test]
fn timeout_kills_git_and_its_child_group() {
    let temp = tempfile::tempdir_in("/tmp").unwrap();
    let git = temp.path().join("git");
    fs::write(
        &git,
        b"#!/bin/sh\ncd \"${0%/*}\" || exit 1\n( echo started > started; /bin/sleep 2.3; echo leaked > leaked ) &\nwait\n",
    ).unwrap();
    fs::set_permissions(&git, fs::Permissions::from_mode(0o700)).unwrap();
    let start = Instant::now();
    assert!(
        collect_changes(
            temp.path(),
            &[("PATH".into(), temp.path().as_os_str().to_owned())]
        )
        .is_err()
    );
    assert!(start.elapsed() >= TIMEOUT - Duration::from_millis(10));
    assert!(temp.path().join("started").exists());
    std::thread::sleep(Duration::from_millis(450));
    assert!(!temp.path().join("leaked").exists());
}

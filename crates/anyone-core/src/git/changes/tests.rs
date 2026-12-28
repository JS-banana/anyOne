use super::*;
#[path = "../../../tests/support/slow_git.rs"]
mod slow_git;
use std::fs;
use std::os::unix::fs::PermissionsExt;

mod reading;

#[test]
fn parses_porcelain_and_numstat_records() {
    let mut status = parse_status(
        concat!(
            "# branch.oid deadbeef\0# branch.head topic\0# branch.ab +1 -0\0",
            "1 .M N... 100644 100644 100644 a b space and\nnewline\0",
            "1 .D N... 100644 100644 000000 a b deletion\0",
            "u DU N... 100644 000000 100644 000000 a b c conflict\0",
            "? untracked\0! ignored\0",
        )
        .as_bytes(),
    )
    .unwrap();
    assert_eq!(status.head, b"topic");
    apply_diff(
        b":100644 100644 a 0 M\0space and\nnewline\0\
        :100644 000000 a 0 D\0deletion\0\
        :100644 100644 a a R100\0? old\nname\0renamed\0\
        :100644 100644 a a C100\0source\0copied\0\
        :100644 100644 a 0 M\0unchanged\0\
        :100644 100644 a 0 M\0bad\xff\0\
        4\t3\tspace and\nnewline\0\
        0\t2\tdeletion\0\
        -\t-\t\0source\0copied\0\
        1\t2\t\0? old\nname\0renamed\0\
        2\t1\tbad\xff\0",
        &mut status,
    )
    .unwrap();
    assert_eq!(status.files.len(), 7);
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
        status.files[Path::new("space and\nnewline")].lines,
        Some((4, 3))
    );
    assert_eq!(status.files[Path::new("renamed")].lines, Some((1, 2)));
    assert_eq!(status.files[Path::new("copied")].lines, None);
    assert_eq!(
        status.files[Path::new(OsStr::from_bytes(b"bad\xff"))].lines,
        Some((2, 1))
    );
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
fn a_staged_edit_cancelled_by_the_worktree_has_no_net_change() {
    let repo = Repo::new();
    repo.write("stable", b"original\n");
    repo.run(&["add", "."]);
    repo.run(&["commit", "-qm", "base"]);
    repo.write("stable", b"in the index\n");
    repo.write("temporary", b"not in the final tree\n");
    repo.run(&["add", "."]);
    repo.write("stable", b"original\n");
    fs::remove_file(repo.path().join("temporary")).unwrap();
    let summary = repo.collect();
    assert_eq!((summary.lines_added, summary.lines_removed), (0, 0));
    assert_eq!(summary.files, vec![]);
    assert_eq!(summary.changed_files, 0);

    // A mode-only change and an empty file really do change the tree.
    fs::set_permissions(
        repo.path().join("stable"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    repo.write("empty", b"");
    repo.run(&["add", "empty"]);
    let summary = repo.collect();
    assert_eq!(summary.changed_files, 2);
    assert_eq!(summary.files[0].kind, ChangeKind::Added);
    assert_eq!(summary.files[1].kind, ChangeKind::Modified);
    assert_eq!((summary.lines_added, summary.lines_removed), (0, 0));
}

#[test]
fn a_staged_rename_followed_by_removal_is_a_deletion_of_the_original() {
    let repo = Repo::new();
    repo.write("before", b"original\n");
    repo.run(&["add", "."]);
    repo.run(&["commit", "-qm", "base"]);
    repo.run(&["mv", "before", "after"]);
    fs::remove_file(repo.path().join("after")).unwrap();
    let summary = repo.collect();
    assert_eq!(summary.changed_files, 1);
    let change = &summary.files[0];
    assert_eq!(change.kind, ChangeKind::Deleted);
    assert_eq!(change.path, Path::new("before"));
    assert_eq!(change.lines, Some((0, 1)));
    assert!(!change.available);
}

#[test]
fn conflicts_survive_a_clean_worktree_and_never_count_conflict_markers() {
    let repo = Repo::new();
    repo.write("both", b"shared\n");
    repo.run(&["add", "."]);
    repo.run(&["commit", "-qm", "base"]);
    repo.run(&["switch", "-qc", "topic"]);
    repo.write("both", b"topic\n");
    repo.run(&["commit", "-qam", "topic"]);
    repo.run(&["switch", "-q", "test"]);
    repo.write("both", b"ours\n");
    repo.run(&["commit", "-qam", "ours"]);
    repo.run(&["read-tree", "-m", "HEAD~", "HEAD", "topic"]);
    for contents in [
        b"<<<<<<< ours\nours\n=======\ntopic\n>>>>>>> topic\n".as_slice(),
        b"ours\n",
    ] {
        repo.write("both", contents);
        let summary = repo.collect();
        assert_eq!(summary.changed_files, 1);
        assert_eq!(summary.files[0].kind, ChangeKind::Conflicted);
        assert!(matches!(
            summary.preview_request(Path::new("both")),
            Err(preview::Problem::Conflict)
        ));
        assert_eq!((summary.lines_added, summary.lines_removed), (0, 0));
    }
}

#[test]
fn recreating_a_rename_source_counts_only_its_net_edit_and_the_new_target() {
    let repo = Repo::new();
    repo.write("before[12]", b"original\nsecond\n");
    repo.write("before1", b"separate\n");
    repo.write("other-old", b"unrelated\n");
    repo.run(&["add", "."]);
    repo.run(&["commit", "-qm", "base"]);
    repo.run(&["mv", "before[12]", "after"]);
    repo.run(&["mv", "other-old", "other-new"]);
    repo.write("before[12]", b"original\nsecond\n");
    repo.write("before1", b"still here\n");
    let summary = repo.collect();
    assert_eq!(summary.changed_files, 3);
    assert_eq!((summary.lines_added, summary.lines_removed), (3, 1));
    assert_eq!(summary.files[0].path, Path::new("after"));
    assert_eq!(summary.files[0].kind, ChangeKind::Added);
    assert_eq!(summary.files[2].kind, ChangeKind::Renamed);
    repo.write("before[12]", b"updated\nsecond\n");
    let summary = repo.collect();
    assert_eq!(summary.changed_files, 4);
    assert_eq!((summary.lines_added, summary.lines_removed), (4, 2));
    assert!(
        summary
            .files
            .iter()
            .any(|file| file.path == Path::new("before[12]") && file.kind == ChangeKind::Modified)
    );
}

#[test]
fn a_staged_deletion_still_compares_a_same_named_worktree_file_to_head() {
    let repo = Repo::new();
    repo.write("same", b"old\n");
    repo.run(&["add", "."]);
    repo.run(&["commit", "-qm", "initial"]);
    repo.run(&["rm", "--cached", "same"]);
    repo.write("same", b"new\n");
    let summary = repo.collect();
    assert_eq!(summary.changed_files, 1);
    assert_eq!((summary.lines_added, summary.lines_removed), (1, 1));
    assert_eq!(summary.files[0].kind, ChangeKind::Modified);
    assert!(summary.files[0].available);
    repo.write("same", b"old\n");
    assert_eq!(repo.collect().changed_files, 0);
    fs::set_permissions(repo.path().join("same"), fs::Permissions::from_mode(0o755)).unwrap();
    let summary = repo.collect();
    assert_eq!(summary.changed_files, 1);
    assert_eq!(summary.files[0].lines, Some((0, 0)));
    repo.write("same", b"\0raw");
    assert_eq!(repo.collect().files[0].lines, None);
}

#[test]
fn unchanged_binary_data_is_not_an_edit_even_with_a_different_staged_blob() {
    let repo = Repo::new();
    repo.write("binary", b"\0base");
    repo.run(&["add", "."]);
    repo.run(&["commit", "-qm", "initial"]);
    repo.write("binary", b"\0other");
    repo.run(&["add", "."]);
    repo.write("binary", b"\0base");
    assert_eq!(repo.collect().changed_files, 0);
    repo.write("binary", b"\0edit");
    let changes = repo.collect();
    assert_eq!(changes.changed_files, 1);
    assert_eq!(changes.files[0].lines, None);
}

#[test]
fn working_tree_probes_do_not_invoke_clean_filters_textconv_or_external_diff() {
    let repo = Repo::new();
    repo.write("data", b"initial\n");
    repo.write("other", b"old\n");
    repo.write(
        ".gitattributes",
        b"data filter=local diff=custom\nother filter=Mixed.Case\n",
    );
    repo.run(&["add", "."]);
    repo.run(&["commit", "-qm", "base"]);
    for key in [
        "filter.local.clean",
        "filter.Mixed.Case.process",
        "diff.custom.textconv",
        "diff.external",
    ] {
        repo.run(&["config", key, "touch .git/ran-filter; exit 1"]);
    }
    repo.run(&["config", "filter.local.required", "true"]);
    repo.write("data", b"changed longer\n");
    repo.write("other", b"other\n");
    let result = collect_changes(repo.path(), &repo.env);
    assert!(!repo.path().join(".git/ran-filter").exists());
    let summary = result.unwrap().unwrap();
    assert_eq!((summary.lines_added, summary.lines_removed), (2, 2));
    for file in &summary.files {
        summary
            .preview_request(&file.path)
            .unwrap()
            .read(preview::Mode::Diff, &repo.env)
            .unwrap();
    }
    assert!(!repo.path().join(".git/ran-filter").exists());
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
fn linked_worktree_uses_its_own_head_and_rejects_a_different_common_directory() {
    let repo = Repo::new();
    fs::create_dir(repo.path().join("src")).unwrap();
    repo.write("src/same.txt", b"primary\n");
    repo.run(&["add", "."]);
    repo.run(&["commit", "-qm", "base"]);
    let other = tempfile::tempdir_in("/tmp").unwrap();
    let linked = other.path().join("linked");
    repo.run(&["worktree", "add", "-qb", "topic", linked.to_str().unwrap()]);
    let common = repo.path().join(".git").canonicalize().unwrap();
    let child = linked.join("src");
    let file = Path::new("src/same.txt");
    fs::write(linked.join(file), b"changed\nin topic\n").unwrap();
    let scoped = collect_worktree(&child, Some(&common), &repo.env)
        .unwrap()
        .unwrap();
    assert_eq!(scoped.cwd(), child);
    assert_eq!(scoped.worktree(), linked.canonicalize().unwrap());
    assert_eq!(scoped.branch, "topic");
    assert_eq!(
        (
            scoped.changed_files,
            scoped.lines_added,
            scoped.lines_removed
        ),
        (1, 2, 1)
    );
    assert_eq!(scoped.files[0].path, file);
    assert_eq!(repo.collect().changed_files, 0);
    assert!(collect_worktree(&child, Some(other.path()), &repo.env).is_err());
    assert!(scoped.can_open(file));
    assert!(!scoped.can_open(Path::new("src/../src/same.txt")));
    repo.run(&["switch", "-qc", "other-primary"]);
    assert!(scoped.current(), "the other checkout has its own HEAD");
    repo.run(&[
        "-C",
        linked.to_str().unwrap(),
        "switch",
        "-qc",
        "other-linked",
    ]);
    assert!(!scoped.current() && !scoped.can_open(file));
    let updated = collect_worktree(&child, Some(&common), &repo.env)
        .unwrap()
        .unwrap();
    assert_eq!(updated.branch, "other-linked");
    assert!(updated.can_open(file));
    fs::rename(&child, linked.join("retired")).unwrap();
    fs::create_dir(&child).unwrap();
    fs::write(linked.join(file), b"different\n").unwrap();
    assert!(!updated.current() && !updated.can_open(file));
}

#[test]
fn an_open_requires_the_original_file_and_no_symlink_in_any_component() {
    let repo = Repo::new();
    fs::create_dir(repo.path().join("src")).unwrap();
    repo.write("src/note", b"original");
    std::os::unix::fs::symlink("/dev/null", repo.path().join("outside")).unwrap();
    let summary = repo.collect();
    let file = Path::new("src/note");
    assert!(summary.can_open(file));
    assert!(!summary.can_open(Path::new("outside")));
    fs::rename(repo.path().join("src/note"), repo.path().join("retained")).unwrap();
    repo.write("src/note", b"original");
    assert!(!summary.can_open(file));
    let replacement = repo.collect();
    assert!(replacement.can_open(file));
    fs::rename(repo.path().join("src"), repo.path().join("moved")).unwrap();
    std::os::unix::fs::symlink("moved", repo.path().join("src")).unwrap();
    assert!(!replacement.can_open(file));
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
    slow_git::install(temp.path());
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

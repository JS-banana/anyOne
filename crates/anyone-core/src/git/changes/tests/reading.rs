use super::*;
use preview::{LineKind as Kind, Mode, Problem};
use std::os::unix::fs::symlink;

impl Repo {
    fn commit(&self) {
        self.run(&["add", "."]);
        self.run(&["commit", "-qm", "preview base"]);
    }
}

fn request(list: &GitSummary, name: &str) -> preview::Request {
    list.preview_request(Path::new(name)).unwrap()
}

#[test]
fn preview_renders_the_net_edit_with_line_numbers_and_keeps_a_rename_source() {
    let repo = Repo::new();
    repo.write(
        "before.md",
        b"# A\none\ntwo\nthree\nfour\nfive\nsix\nseven\n",
    );
    repo.commit();
    repo.run(&["mv", "before.md", "now.md"]);
    repo.write("now.md", b"staged only\n");
    repo.run(&["add", "."]);
    repo.write(
        "now.md",
        "# A\none\n修改\nthree\nfour\nfive\nsix\nseven\n".as_bytes(),
    );
    let index = fs::read(repo.path().join(".git/index")).unwrap();
    let list = repo.collect();
    let req = request(&list, "now.md");
    let diff = req.read(Mode::Diff, &repo.env).unwrap();
    assert_eq!(diff.mode, Mode::Diff);
    assert_eq!(diff.previous_path.as_deref(), Some(Path::new("before.md")));
    assert!(diff.allows_diff && !diff.truncated && diff.head.is_some());
    assert_eq!(diff.lines[0].kind, Kind::Hunk);
    assert_eq!(diff.lines[0].text, "@@ -1,6 +1,6 @@");
    let rows: Vec<_> = diff
        .lines
        .iter()
        .map(|l| (l.kind, l.old, l.new, l.text.as_str()))
        .collect();
    assert_eq!(
        &rows[1..5],
        &[
            (Kind::Context, 1, 1, "# A"),
            (Kind::Context, 2, 2, "one"),
            (Kind::Removed, 3, 0, "two"),
            (Kind::Added, 0, 3, "修改"),
        ]
    );
    assert!(!diff.lines.iter().any(|l| l.text.contains("staged")));
    let source = req.read(Mode::Source, &repo.env).unwrap();
    assert_eq!(source.mode, Mode::Source);
    assert_eq!(source.lines[0].text, "# A");
    assert_eq!(source.lines[7].new, 8);
    assert_eq!(fs::read(repo.path().join(".git/index")).unwrap(), index);
}

#[test]
fn preview_of_new_untracked_restored_and_deleted_files_uses_the_right_side() {
    let repo = Repo::new();
    repo.write("deleted", b"retained\n");
    repo.write("restored", b"old\n");
    repo.commit();
    repo.run(&["rm", "-q", "deleted", "restored"]);
    repo.write("restored", b"updated\n");
    repo.write("notes.md", "# 标题\r\n`text`\nlast".as_bytes());
    repo.write("new", b"added\n");
    repo.run(&["add", "new"]);
    let list = repo.collect();
    let removed = request(&list, "deleted");
    let doc = removed.read(Mode::Diff, &repo.env).unwrap();
    assert_eq!(doc.mode, Mode::Base);
    assert_eq!(
        (doc.lines[0].old, doc.lines[0].new, &*doc.lines[0].text),
        (1, 0, "retained")
    );
    assert!(!doc.allows_diff);
    let source = request(&list, "notes.md")
        .read(Mode::Diff, &repo.env)
        .unwrap();
    assert_eq!(source.mode, Mode::Source);
    assert_eq!(source.lines[0].text, "# 标题");
    assert!(!source.allows_diff);
    let new = request(&list, "new").read(Mode::Diff, &repo.env).unwrap();
    assert_eq!(new.lines[0].text, "@@ -0,0 +1,1 @@");
    let net = request(&list, "restored")
        .read(Mode::Diff, &repo.env)
        .unwrap();
    assert!(
        net.lines
            .iter()
            .any(|l| l.kind == Kind::Removed && l.text == "old")
    );
    repo.write("deleted", b"other\n");
    assert!(matches!(
        removed.read(Mode::Diff, &repo.env),
        Err(Problem::Changed)
    ));
}

#[test]
fn preview_never_retargets_raw_path_bytes_or_follows_links_and_fifos() {
    use std::os::unix::ffi::OsStringExt;
    let repo = Repo::new();
    fs::create_dir(repo.path().join("sub")).unwrap();
    let raw = PathBuf::from(OsString::from_vec(b"sub/no-\xff".to_vec()));
    // APFS rejects ill-formed UTF-8. A replacement-character name on
    // disk must never be accepted for an incoming ill-formed row key.
    repo.write("sub/-a\n\tname", b"raw");
    repo.write("sub/no-�", b"other");
    repo.write("sub/a", b"one");
    symlink("sub/a", repo.path().join("shortcut")).unwrap();
    let list = repo.collect();
    assert!(matches!(list.preview_request(&raw), Err(Problem::Missing)));
    assert!(list.preview_request(Path::new("sub//a")).is_err());
    assert!(list.preview_request(Path::new("../sub/a")).is_err());
    assert!(matches!(
        list.preview_request(Path::new("shortcut")),
        Err(Problem::Unsafe)
    ));
    let untracked = list
        .preview_request(Path::new("sub/-a\n\tname"))
        .unwrap()
        .read(Mode::Source, &repo.env)
        .unwrap();
    assert_eq!(untracked.lines[0].text, "raw");
    let req = request(&list, "sub/a");
    fs::rename(repo.path().join("sub"), repo.path().join("original")).unwrap();
    symlink("original", repo.path().join("sub")).unwrap();
    assert!(matches!(
        req.read(Mode::Source, &repo.env),
        Err(Problem::Unsafe)
    ));
    fs::remove_file(repo.path().join("sub")).unwrap();
    fs::rename(repo.path().join("original"), repo.path().join("sub")).unwrap();
    let target = repo.path().join("sub/a");
    fs::remove_file(&target).unwrap();
    assert!(matches!(
        req.read(Mode::Source, &repo.env),
        Err(Problem::Missing)
    ));
    assert!(
        Command::new("/usr/bin/mkfifo")
            .arg(&target)
            .status()
            .unwrap()
            .success()
    );
    // A rejected preview must not create a reader even for an instant.
    let mut writer = Command::new("/bin/sh")
        .env_clear()
        .current_dir(repo.path())
        .args(["-c", ": > ready; exec 3>sub/a; : > opened"])
        .spawn()
        .unwrap();
    let ready = repo.path().join("ready");
    let until = Instant::now() + Duration::from_secs(2);
    while !ready.exists() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(5));
    }
    let outcome = req.read(Mode::Source, &repo.env);
    std::thread::sleep(Duration::from_millis(50));
    let _ = writer.kill();
    let _ = writer.wait();
    assert!(ready.exists());
    assert!(matches!(outcome, Err(Problem::Changed | Problem::Unsafe)));
    assert!(!repo.path().join("opened").exists());
}

#[test]
fn previews_stop_when_the_file_is_unreadable_or_the_checkout_is_replaced() {
    let repo = Repo::new();
    repo.write("main", b"root");
    repo.commit();
    let checkout = tempfile::tempdir_in("/tmp").unwrap();
    let original = checkout.path().join("work");
    repo.run(&[
        "worktree",
        "add",
        "-qb",
        "sibling",
        original.to_str().unwrap(),
    ]);
    let file = original.join("main");
    fs::write(&file, b"sibling only").unwrap();
    let list = collect_changes(&original, &repo.env).unwrap().unwrap();
    let req = request(&list, "main");
    let source = req.read(Mode::Source, &repo.env).unwrap();
    assert_eq!(source.lines[0].text, "sibling only");
    fs::set_permissions(&file, fs::Permissions::from_mode(0o000)).unwrap();
    assert!(matches!(
        req.read(Mode::Source, &repo.env),
        Err(Problem::Denied | Problem::Changed)
    ));
    fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
    let req = request(
        &collect_changes(&original, &repo.env).unwrap().unwrap(),
        "main",
    );
    fs::rename(&original, checkout.path().join("retired")).unwrap();
    symlink(repo.path(), &original).unwrap();
    assert!(matches!(
        req.read(Mode::Source, &repo.env),
        Err(Problem::Changed)
    ));
}

#[test]
fn preview_rejects_replacements_commits_and_unsupported_inputs() {
    let repo = Repo::new();
    repo.write("seed", b"seed");
    repo.commit();
    repo.write("other", b"something");
    repo.write("binary", b"file\0binary");
    repo.write("broken", b"text \xff\xff");
    repo.write("empty", b"");
    let list = repo.collect();
    let fails = |name: &str, reason| {
        assert_eq!(
            request(&list, name).read(Mode::Source, &repo.env).err(),
            Some(reason)
        )
    };
    fails("binary", Problem::Binary);
    fails("broken", Problem::Encoding);
    let file = request(&list, "empty");
    assert!(file.read(Mode::Source, &repo.env).unwrap().lines.is_empty());
    repo.write("new-file", b"something");
    fs::rename(repo.path().join("new-file"), repo.path().join("other")).unwrap();
    fails("other", Problem::Changed);
    repo.run(&["commit", "--allow-empty", "-qm", "advance"]);
    fails("empty", Problem::Changed);
}

#[test]
fn preview_limits_both_inputs_and_the_expanded_diff_without_invalid_utf8() {
    let repo = Repo::new();
    let wide = "汉".repeat(350_000);
    repo.write("large-removed", wide.as_bytes());
    repo.write("base", wide.as_bytes());
    repo.write("diff", "old\n".repeat(4000).as_bytes());
    repo.write("current", b"previous\n");
    repo.commit();
    repo.run(&["rm", "-q", "large-removed"]);
    repo.write("base", b"small\n");
    repo.write("current", wide.as_bytes());
    repo.write("diff", "new\n".repeat(4000).as_bytes());
    repo.write("many", "abcd\n".repeat(5001).as_bytes());
    repo.write("exact", "line\n".repeat(5000).as_bytes());
    let list = repo.collect();
    let show = |name: &str| request(&list, name).read(Mode::Diff, &repo.env).unwrap();
    let deleted = show("large-removed");
    assert_eq!(deleted.mode, Mode::Base);
    assert!(deleted.truncated && deleted.lines[0].text.ends_with('汉'));
    assert_eq!(deleted.lines[0].text.len(), 1_048_575);
    let larger = show("current");
    assert_eq!(larger.mode, Mode::Source);
    assert!(larger.truncated && !larger.allows_diff);
    let small = show("base");
    assert_eq!(small.mode, Mode::Source);
    assert_eq!(small.lines[0].kind, Kind::Note);
    assert_eq!(small.lines[1].text, "small");
    let diff = show("diff");
    assert_eq!(diff.mode, Mode::Diff);
    assert!(diff.truncated);
    assert_eq!(diff.lines.len(), 5000);
    let many = show("many");
    assert_eq!(many.lines.len(), 5000);
    assert!(many.truncated);
    assert!(!show("exact").truncated);
}

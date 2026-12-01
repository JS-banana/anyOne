use anyone_core::git::{ProjectIdentity, discover_project};
use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};
use tempfile::Builder;

fn env_for(home: &Path, path: &Path) -> Vec<(OsString, OsString)> {
    vec![
        ("PATH".into(), path.as_os_str().into()),
        ("HOME".into(), home.as_os_str().into()),
        ("GIT_CONFIG_GLOBAL".into(), "/dev/null".into()),
        ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
        ("LC_ALL".into(), "C".into()),
    ]
}

fn installed_git() -> PathBuf {
    let selected = Command::new("/usr/bin/xcode-select")
        .arg("-p")
        .output()
        .unwrap();
    assert!(
        selected.status.success(),
        "tests require installed Xcode or CLT"
    );
    let developer_dir = String::from_utf8(selected.stdout).unwrap();
    let git = Path::new(developer_dir.trim_end_matches('\n')).join("usr/bin/git");
    assert!(git.is_file());
    git
}

fn git(bin: &Path, env: &[(OsString, OsString)], dir: &Path, args: &[&str]) -> Output {
    let output = Command::new(bin)
        .args([
            "--no-optional-locks",
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "-c",
            "core.hooksPath=/dev/null",
        ])
        .arg("-C")
        .arg(dir)
        .args(args)
        .env_clear()
        .envs(env.iter().map(|(k, v)| (k, v)))
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

fn non_git(identity: ProjectIdentity, dir: &Path) {
    assert_eq!(identity.key, dir.canonicalize().unwrap());
    assert_eq!(identity.root_path, identity.key);
    assert_eq!(
        identity.name,
        identity.root_path.file_name().unwrap().to_str().unwrap()
    );
    assert_eq!(identity.git_common_dir, None);
    assert_eq!(identity.branch, None);
}

#[test]
fn groups_linked_worktrees_and_subdirectories_and_uses_short_detached_head() {
    let temp = Builder::new().tempdir_in("/tmp").unwrap();
    let main = temp.path().join("main-project");
    let linked = temp.path().join("linked");
    fs::create_dir(&main).unwrap();
    let bin = installed_git();
    let mut env = env_for(temp.path(), bin.parent().unwrap());
    git(&bin, &env, &main, &["init", "--template=", "-b", "trunk"]);
    git(
        &bin,
        &env,
        &main,
        &["commit", "--allow-empty", "-m", "first"],
    );
    git(
        &bin,
        &env,
        &main,
        &["worktree", "add", "-b", "topic", linked.to_str().unwrap()],
    );
    let nested = linked.join("src/deep");
    fs::create_dir_all(&nested).unwrap();

    let primary = discover_project(&main, &env).unwrap();
    assert_eq!(primary.key, main.join(".git").canonicalize().unwrap());
    assert_eq!(primary.root_path, main.canonicalize().unwrap());
    assert_eq!(primary.name, "main-project");
    assert_eq!(primary.git_common_dir.as_ref(), Some(&primary.key));
    assert_eq!(primary.branch.as_deref(), Some("trunk"));
    let secondary = discover_project(&linked, &env).unwrap();
    assert_eq!(secondary.key, primary.key);
    assert_eq!(secondary.root_path, primary.root_path);
    assert_eq!(secondary.name, primary.name);
    assert_eq!(secondary.git_common_dir, primary.git_common_dir);
    assert_eq!(secondary.branch.as_deref(), Some("topic"));
    assert_eq!(discover_project(&nested, &env).unwrap(), secondary);

    git(&bin, &env, &linked, &["switch", "--detach"]);
    let detached = discover_project(&linked, &env).unwrap();
    let short = git(&bin, &env, &linked, &["rev-parse", "--short", "HEAD"]);
    assert_eq!(detached.key, primary.key);
    assert_eq!(
        detached.branch.as_deref(),
        Some(
            String::from_utf8(short.stdout)
                .unwrap()
                .trim_end_matches('\n')
        )
    );

    // An installed developer directory also works if PATH only has Apple's shim.
    env.iter_mut().find(|(k, _)| k == "PATH").unwrap().1 = "/usr/bin".into();
    let developer_dir = bin.parent().unwrap().parent().unwrap().parent().unwrap();
    env.push(("DEVELOPER_DIR".into(), developer_dir.as_os_str().into()));
    assert_eq!(discover_project(&main, &env).unwrap(), primary);
    let missing = temp.path().join("empty-path");
    fs::create_dir(&missing).unwrap();
    non_git(
        discover_project(&main, &env_for(temp.path(), &missing)).unwrap(),
        &main,
    );
}

#[test]
fn discovers_unborn_and_bare_repositories() {
    let temp = Builder::new().tempdir_in("/tmp").unwrap();
    let bin = installed_git();
    let env = env_for(temp.path(), bin.parent().unwrap());
    let work = temp.path().join("work");
    let bare = temp.path().join("bare.git");
    fs::create_dir(&work).unwrap();
    fs::create_dir(&bare).unwrap();
    git(&bin, &env, &work, &["init", "--template=", "-b", "unborn"]);
    git(
        &bin,
        &env,
        &bare,
        &["init", "--bare", "--template=", "-b", "bare-main"],
    );
    let project = discover_project(&work, &env).unwrap();
    assert_eq!(project.key, work.join(".git").canonicalize().unwrap());
    assert_eq!(project.root_path, work.canonicalize().unwrap());
    assert_eq!(project.branch.as_deref(), Some("unborn"));
    let project = discover_project(&bare, &env).unwrap();
    assert_eq!(project.key, bare.canonicalize().unwrap());
    assert_eq!(project.root_path, project.key);
    assert_eq!(project.branch.as_deref(), Some("bare-main"));
}

#[test]
fn canonicalizes_non_git_directories_and_tmp_aliases() {
    let temp = Builder::new().tempdir_in("/tmp").unwrap();
    let dir = temp.path();
    let bin = installed_git();
    let env = env_for(dir, bin.parent().unwrap());
    let via_tmp = discover_project(dir, &env).unwrap();
    let private = Path::new("/private").join(dir.strip_prefix("/").unwrap());
    assert_eq!(via_tmp, discover_project(&private, &env).unwrap());
    assert!(via_tmp.key.starts_with("/private/tmp"));
    non_git(via_tmp, dir);
    let file = dir.join("file");
    fs::write(&file, b"").unwrap();
    assert_eq!(
        discover_project(&file, &env).unwrap_err().kind(),
        std::io::ErrorKind::NotADirectory
    );
}

#[test]
fn timeout_kills_git_and_its_child_and_returns_non_git_identity() {
    let temp = Builder::new().tempdir_in("/tmp").unwrap();
    let dir = temp.path();
    let fake = dir.join("git");
    fs::write(
        &fake,
        b"#!/bin/sh\n\
        [ \"$1\" = --no-optional-locks ] && [ \"$GIT_TERMINAL_PROMPT\" = 0 ] && \
        [ \"$GIT_OPTIONAL_LOCKS\" = 0 ] || exit 1\n\
        if read -r input; then exit 1; fi\n\
        printf '%s\\n' \"$$\" > \"${0%/*}/leader.pid\"\n\
        /bin/sleep 5 &\n\
        printf '%s\\n' \"$!\" > \"${0%/*}/child.pid\"\n\
        wait\n",
    )
    .unwrap();
    fs::set_permissions(fake, fs::Permissions::from_mode(0o700)).unwrap();
    let start = Instant::now();
    let result = discover_project(dir, &env_for(dir, dir)).unwrap();
    let elapsed = start.elapsed();
    assert!(
        (Duration::from_millis(1900)..Duration::from_millis(3500)).contains(&elapsed),
        "{elapsed:?}"
    );
    non_git(result, dir);
    for pid_file in ["leader.pid", "child.pid"] {
        let pid: libc::pid_t = fs::read_to_string(dir.join(pid_file))
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert!(pid > 0);
        let deadline = Instant::now() + Duration::from_millis(500);
        loop {
            // SAFETY: signal 0 only checks process existence and sends no signal.
            if unsafe { libc::kill(pid, 0) } < 0 {
                assert_eq!(
                    std::io::Error::last_os_error().raw_os_error(),
                    Some(libc::ESRCH)
                );
                break;
            }
            assert!(
                Instant::now() < deadline,
                "process still exists: {pid_file} ({pid})"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

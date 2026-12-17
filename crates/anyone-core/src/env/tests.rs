use super::*;
use std::os::unix::fs::symlink;

#[test]
fn rejects_overrides_of_the_daily_home_including_ancestor_aliases() {
    let temp = tempfile::tempdir_in("/tmp").unwrap();
    let user = temp.path().join("user");
    let default = user.join(".anyone");
    let alias = temp.path().join("alias");
    fs::create_dir(&user).unwrap();
    symlink(&user, &alias).unwrap();
    assert_eq!(resolve_home(&user, None), Ok(default.clone()));
    for path in [default.clone(), alias.join(".anyone")] {
        assert_eq!(resolve_home(&user, Some(path)), Err(Error::HomeConflict));
    }
    assert!(!default.exists());
    fs::create_dir(&default).unwrap();
    let leaf = temp.path().join("leaf");
    symlink(&default, &leaf).unwrap();
    for path in [alias.join(".anyone"), default.join("../.anyone"), leaf] {
        assert_eq!(resolve_home(&user, Some(path)), Err(Error::HomeConflict));
    }
    let other = temp.path().join("other/.anyone");
    fs::create_dir_all(&other).unwrap();
    assert_eq!(resolve_home(&user, Some(other.clone())), Ok(other));
    assert_eq!(fs::read_dir(default).unwrap().count(), 0);
}

#[test]
fn recognizes_apfs_firmlinks_before_and_after_creating_the_home() {
    let temp = tempfile::tempdir_in("/tmp").unwrap();
    let user = temp.path().canonicalize().unwrap();
    let data = Path::new("/System/Volumes/Data").join(user.strip_prefix("/").unwrap());
    if !data.exists() {
        return; // Hosts without an APFS Data volume.
    }
    assert_eq!(directory_id(&data), directory_id(&user));
    let alias = data.join(".anyone");
    assert_eq!(
        resolve_home(&user, Some(alias.clone())),
        Err(Error::HomeConflict)
    );
    fs::create_dir(user.join(".anyone")).unwrap();
    assert_eq!(resolve_home(&user, Some(alias)), Err(Error::HomeConflict));
}

#[test]
fn relative_override_uses_the_current_directory_as_parent() {
    let current = env::current_dir().unwrap();
    assert_eq!(
        resolve_home(&current, Some(".anyone".into())),
        Err(Error::HomeConflict)
    );
}

#[test]
fn parses_only_marked_nul_records() {
    assert_eq!(parse(b"banner\0PATH=ignored\0"), Err(Error::NoMarker));
    let output = b"banner\nPATH=ignored\0junk\0anyOne-env-v1\0VALUE=a\nb=c\0EMPTY=\0RAW=\xff\0";
    assert_eq!(
        parse(output).unwrap(),
        vec![
            ("VALUE".into(), "a\nb=c".into()),
            ("EMPTY".into(), "".into()),
            ("RAW".into(), OsString::from_vec(vec![0xff])),
        ]
    );
    assert_eq!(
        parse(b"\0anyOne-env-v1\0KEY=truncated"),
        Err(Error::MalformedOutput)
    );
}

#[test]
fn session_defaults_discard_inherited_tap_guard() {
    let vars = for_session(vec![("ANYONE_TAP_ACTIVE".into(), "1".into())], "fixture");
    assert!(!vars.iter().any(|(key, _)| key == "ANYONE_TAP_ACTIVE"));
    assert!(
        vars.iter()
            .any(|(key, value)| key == "ANYONE_SESSION_ID" && value == "fixture")
    );
}

#[test]
fn strips_only_the_specified_names() {
    for key in [
        "OTTY_TOKEN",
        "WEZTERM_PANE",
        "KITTY_WINDOW_ID",
        "GHOSTTY_RESOURCES_DIR",
        "ITERM_PROFILE",
        "WARP_TOKEN",
        "ALACRITTY_SOCKET",
        "VSCODE_PID",
        "TERM_PROGRAM",
        "TERM_PROGRAM_VERSION",
        "TERM_SESSION_ID",
        "LC_TERMINAL",
        "LC_TERMINAL_VERSION",
        "CLAUDECODE",
        "CLAUDE_CODE_TOKEN",
        "PWD",
        "OLDPWD",
        "SHLVL",
        "_",
    ] {
        assert!(is_foreign(key.as_bytes()), "did not strip {key}");
    }
    for key in [
        "CLAUDE_CONFIG_DIR",
        "CLAUDECODE_EXTRA",
        "TERM_SESSION_ID_EXTRA",
        "PWD_EXTRA",
        "PATH",
        "USER_API_KEY",
    ] {
        assert!(!is_foreign(key.as_bytes()), "incorrectly stripped {key}");
    }
}

struct Fixture {
    _temp: tempfile::TempDir,
    home: PathBuf,
    shell: PathBuf,
    login: PathBuf,
    interactive: PathBuf,
    calls: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir_in("/tmp").unwrap();
        let home = temp.path().join("home");
        let shell = temp.path().join("shell");
        let login = temp.path().join("login");
        let interactive = temp.path().join("interactive");
        let calls = temp.path().join("calls");
        for dir in [&login, &interactive] {
            fs::create_dir(dir).unwrap();
            symlink("/usr/bin/env", dir.join("env")).unwrap();
        }
        let fixture = Self {
            _temp: temp,
            home,
            shell,
            login,
            interactive,
            calls,
        };
        fixture.script(
            r#"
[ "${OTTY_TOKEN+x}${CLAUDECODE+x}" = "" ] || exit 1
[ "$CLAUDE_CONFIG_DIR" = kept ] || exit 1
printf '%s\n' "$1" >> "$CALLS"
case "$1" in
    -lc) export PATH="$LOGIN" ;;
    -ilc) export PATH="$INTERACTIVE" ;;
    *) exit 1 ;;
esac
export OTTY_TOKEN=output-must-be-stripped
printf 'rc banner without newline'
eval "$2"
"#,
        );
        fixture
    }

    fn script(&self, text: &str) {
        fs::write(&self.shell, format!("#!/bin/sh\n{text}")).unwrap();
        fs::set_permissions(&self.shell, Permissions::from_mode(0o700)).unwrap();
    }

    fn vars(&self) -> Variables {
        let mut vars: Variables = [
            ("ANYONE_HOME", &self.home),
            ("LOGIN", &self.login),
            ("INTERACTIVE", &self.interactive),
            ("CALLS", &self.calls),
        ]
        .map(|(key, value)| (key.into(), value.as_os_str().into()))
        .into();
        vars.extend(
            [
                ("OTTY_TOKEN", "parent-token"),
                ("CLAUDECODE", "parent"),
                ("CLAUDE_CONFIG_DIR", "kept"),
            ]
            .map(|(key, value)| (key.into(), value.into())),
        );
        vars
    }

    fn refresh(&self) -> Result<Detection, Error> {
        refresh_from(&self.home, &self.shell, self.vars(), None, &|| false)
            .map(|hydrated| hydrated.detection)
    }
}

fn tool(dir: &Path, kind: &str, executable: bool) {
    let path = dir.join(kind);
    // Detection must never execute these files.
    fs::write(&path, b"not a real executable").unwrap();
    fs::set_permissions(
        path,
        Permissions::from_mode(if executable { 0o700 } else { 0o600 }),
    )
    .unwrap();
}

#[test]
fn interactive_fallback_is_remembered_and_both_environments_are_cleaned() {
    let f = Fixture::new();
    for kind in AGENTS.into_iter().chain(["node"]) {
        if kind != "pi" {
            tool(&f.login, kind, true);
        }
        tool(&f.interactive, kind, true);
    }
    let result = f.refresh().unwrap();
    assert!(result.complete());
    assert_eq!(result.mode, Mode::Interactive);
    let cache = read_cache(&f.home).unwrap();
    assert!(
        !cache
            .variables
            .iter()
            .any(|(key, _)| is_foreign(key.as_bytes()))
    );
    assert!(
        cache
            .variables
            .contains(&("CLAUDE_CONFIG_DIR".into(), "kept".into()))
    );
    assert_eq!(f.refresh().unwrap().mode, Mode::Interactive);
    assert_eq!(fs::read_to_string(&f.calls).unwrap(), "-lc\n-ilc\n-ilc\n");
}

#[test]
fn login_wins_equal_counts_even_when_interactive_was_cached() {
    let f = Fixture::new();
    write_cache(
        &f.home,
        &Cache {
            mode: Mode::Interactive,
            variables: Vec::new(),
        },
    )
    .unwrap();
    tool(&f.interactive, "agy", true);
    tool(&f.login, "claude", true);
    assert_eq!(f.refresh().unwrap().mode, Mode::Login);
    assert_eq!(fs::read_to_string(&f.calls).unwrap(), "-ilc\n-lc\n");
}

#[test]
fn missing_node_triggers_fallback_and_non_executable_files_do_not_count() {
    let f = Fixture::new();
    for kind in AGENTS {
        tool(&f.login, kind, true);
        tool(&f.interactive, kind, kind != "pi");
    }
    // Three Agents plus node tie with four Agents and no node.
    tool(&f.interactive, "node", true);
    let result = f.refresh().unwrap();
    assert_eq!(result.mode, Mode::Login);
    assert!(result.agents[1].path.is_some());
    assert!(!result.agents[1].node_ok);
    assert_eq!(fs::read_to_string(&f.calls).unwrap(), "-lc\n-ilc\n");
    let cache = Cache {
        mode: Mode::Interactive,
        variables: vec![("PATH".into(), f.interactive.as_os_str().into())],
    };
    assert!(cache.detect().agents[3].path.is_none());
}

#[test]
fn node_bonus_selects_and_remembers_interactive_shell() {
    let f = Fixture::new();
    for kind in AGENTS {
        tool(&f.login, kind, true);
        tool(&f.interactive, kind, true);
    }
    tool(&f.interactive, "node", true);
    let result = f.refresh().unwrap();
    assert_eq!(result.mode, Mode::Interactive);
    assert!(result.agents[1].path.is_some() && result.agents[1].node_ok);
    assert_eq!(read_cache(&f.home).unwrap().mode, Mode::Interactive);
    assert_eq!(f.refresh().unwrap().mode, Mode::Interactive);
    assert_eq!(fs::read_to_string(&f.calls).unwrap(), "-lc\n-ilc\n-ilc\n");
}

#[test]
fn timeout_kills_the_whole_group_even_if_the_leader_exited() {
    let f = Fixture::new();
    f.script("/bin/sleep 60 &\nprintf '%s %s\\n' \"$$\" \"$!\" > \"$CALLS\"\nexit 0\n");
    // The timeout includes shell startup; allow time to record the PIDs under load.
    assert_eq!(
        run_shell(
            &f.shell,
            Mode::Login,
            &f.vars(),
            Duration::from_secs(2),
            &|| false
        ),
        Err(Error::Timeout),
    );
    let deadline = Instant::now() + Duration::from_secs(2);
    let pids: Vec<c_int> = fs::read_to_string(&f.calls)
        .expect("timed-out shell did not record its process IDs")
        .split_whitespace()
        .map(|s| s.parse().unwrap())
        .collect();
    assert_eq!(pids.len(), 2);
    for pid in pids {
        loop {
            const ESRCH: i32 = 3;
            // SAFETY: pid is from the test shell; signal zero queries
            // existence without delivering a signal.
            if unsafe { libc::kill(pid, 0) } != 0
                && io::Error::last_os_error().raw_os_error() == Some(ESRCH)
            {
                break;
            }
            if Instant::now() >= deadline {
                // SAFETY: clean up the test descendant if the group kill regresses.
                unsafe { libc::kill(pid, libc::SIGKILL) };
                panic!("process from timed-out group is still present");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

#[test]
fn cache_is_private_and_replaced_atomically_and_invalid_json_recovers() {
    let f = Fixture::new();
    let path = f.home.join(CACHE_NAME);
    let cache = Cache {
        mode: Mode::Interactive,
        variables: Vec::new(),
    };
    write_cache(&f.home, &cache).unwrap();
    assert_eq!(fs::metadata(&f.home).unwrap().mode() & 0o777, 0o700);
    assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
    let old_reader = fs::File::open(&path).unwrap();
    fs::write(&path, b"broken json").unwrap();
    assert!(read_cache(&f.home).is_none());
    f.refresh().unwrap();
    assert_eq!(read_cache(&f.home).unwrap().mode, Mode::Login);
    assert_ne!(
        old_reader.metadata().unwrap().ino(),
        fs::metadata(&path).unwrap().ino()
    );
    let mut old_contents = String::new();
    (&old_reader).read_to_string(&mut old_contents).unwrap();
    assert_eq!(old_contents, "broken json");
    assert_eq!(fs::read_dir(&f.home).unwrap().count(), 1);
}

#[test]
fn repairs_permissions_on_owned_cache_directory() {
    let f = Fixture::new();
    let cache = Cache {
        mode: Mode::Login,
        variables: Vec::new(),
    };
    write_cache(&f.home, &cache).unwrap();
    fs::set_permissions(&f.home, Permissions::from_mode(0o755)).unwrap();
    assert!(read_cache(&f.home).is_none());
    write_cache(&f.home, &cache).unwrap();
    assert_eq!(fs::metadata(&f.home).unwrap().mode() & 0o777, 0o700);
    assert_eq!(
        fs::metadata(f.home.join(CACHE_NAME)).unwrap().mode() & 0o777,
        0o600
    );
    assert!(read_cache(&f.home).is_some());
}

#[test]
fn rejects_symlink_cache_directory_without_changing_target() {
    let f = Fixture::new();
    let target = f._temp.path().join("target");
    fs::create_dir(&target).unwrap();
    fs::set_permissions(&target, Permissions::from_mode(0o755)).unwrap();
    symlink(&target, &f.home).unwrap();
    let cache = Cache {
        mode: Mode::Login,
        variables: Vec::new(),
    };
    for home in [&f.home, &f.home.join(".")] {
        assert_eq!(write_cache(home, &cache), Err(Error::CacheWrite));
    }
    assert_eq!(fs::read_link(&f.home).unwrap(), target);
    assert_eq!(fs::metadata(&target).unwrap().mode() & 0o777, 0o755);
    assert!(!target.join(CACHE_NAME).exists());
}

use super::*;

#[test]
fn app_lock_lookup_distinguishes_homes_and_follows_ancestor_aliases() {
    let tmp = temp();
    let home = tmp.path().join("first");
    let other = tmp.path().join("second");
    let pid = std::process::id() as i32;
    let (lock, resolved) = instance::acquire(&home).unwrap();
    let (unheld, _) = instance::acquire(&other).unwrap();
    drop(unheld);
    assert!(has_open_app_lock(&home, pid));
    assert!(has_open_app_lock(&resolved, pid));
    assert!(!has_open_app_lock(&other, pid));
    assert!(!has_open_app_lock(&home, -1));
    drop(lock);
    assert!(!has_open_app_lock(&home, pid));
}

#[test]
fn app_lock_survives_close_and_is_not_inherited() {
    let temp = temp();
    let f = Fixture::new(temp.path());
    let mut first = f.open();
    let path = f.home.join("run/app.lock");
    let before = fs::metadata(&path).unwrap();
    assert_eq!(before.mode() & 0o7777, 0o600);
    assert!(matches!(
        Workspace::open(f.home.clone(), None, |_| {}),
        Err(Error::AlreadyRunning)
    ));
    let leftover_runtime = first.workspace.runtime();
    first.workspace.close();
    assert!(matches!(
        leftover_runtime.list_sessions(),
        Err(RuntimeError::Stopped)
    ));
    assert!(matches!(
        first.workspace.set_app_active(true),
        Err(Error::Stopped)
    ));
    let (raw_lock, _) = instance::acquire(&f.home).unwrap();
    // SAFETY: the lock file owns this descriptor and F_GETFD needs no third argument.
    let flags = unsafe { libc::fcntl(raw_lock.as_raw_fd(), libc::F_GETFD) };
    assert!(flags >= 0 && flags & libc::FD_CLOEXEC != 0);
    // Model a concurrent fork that inherited the file description but has not
    // reached exec yet. Closing the original FD alone would keep the flock.
    // SAFETY: F_DUPFD_CLOEXEC duplicates the live lock descriptor, starting at fd 0.
    let duplicate = unsafe { libc::fcntl(raw_lock.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 0) };
    assert!(duplicate >= 0);
    use std::os::fd::{FromRawFd, OwnedFd};
    // SAFETY: fcntl returned a fresh owned descriptor.
    let _until_exec = unsafe { OwnedFd::from_raw_fd(duplicate) };
    drop(raw_lock);
    let _second = f.open();
    assert_eq!(fs::metadata(path).unwrap().ino(), before.ino());
}

#[test]
fn user_changes_publish_before_results_and_keep_session_launch_snapshots() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    f.warm();
    let second = f.home.join("other");
    fs::create_dir(&second).unwrap();
    let mut client = f.open();
    let first = client.project(&f.project);
    assert_eq!(client.project(&f.project.join(".")), first);
    let second = client.project(&second);
    let rename_project = client
        .workspace
        .rename_project(first, "renamed project".into())
        .unwrap();
    let reorder = client
        .workspace
        .reorder_projects(vec![second, first])
        .unwrap();
    client.result(rename_project).unwrap();
    client.result(reorder).unwrap();
    // Result processing buffers any earlier snapshots. Both changes must
    // already have published even though they were sent back-to-back.
    assert!(client.queued.iter().any(|event| matches!(event, Seen::Snapshot(s, ..)
        if s.projects.first().is_some_and(|p| p.id == first && p.fields.name == "renamed project"))));
    assert!(
        client
            .queued
            .iter()
            .any(|event| matches!(event, Seen::Snapshot(s, ..)
        if s.projects.first().is_some_and(|p| p.id == second)))
    );
    let invalid = client
        .workspace
        .reorder_projects(vec![first, first])
        .unwrap();
    assert!(matches!(client.result(invalid), Err(Error::Invalid)));

    use crate::profile::Field;
    let add = client.workspace.add_profile("claude".into()).unwrap();
    let Outcome::Profile(id) = client.result(add).unwrap() else {
        panic!("expected profile")
    };
    for (field, value) in [
        (Field::Model, "before"),
        (Field::Effort, "high"),
        (Field::OptionAsAlt, "left"),
        (Field::ExtraEnv, "M2_ENV=snapshot-secret-9ea"),
    ] {
        let edit = client
            .workspace
            .update_profile(id, field, value.into())
            .unwrap();
        client.result(edit).unwrap();
    }
    let default = client.workspace.set_default_profile(id).unwrap();
    client.result(default).unwrap();
    let (snapshot, _, _) =
        client.snapshot(|s| s.profiles.iter().any(|p| p.id == id && p.is_default));
    assert!(
        !snapshot
            .profiles
            .iter()
            .find(|p| p.id == 1)
            .unwrap()
            .is_default
    );
    assert!(!format!("{snapshot:?}").contains("snapshot-secret-9ea"));
    let uuid = client.launch(&f.project, first, id);
    let update = client
        .workspace
        .update_profile(id, Field::Model, "after".into())
        .unwrap();
    client.result(update).unwrap();
    client.queued.clear();
    let remove = client.workspace.remove_profile(id).unwrap();
    client.result(remove).unwrap();
    let snapshot = client
        .queued
        .iter()
        .rev()
        .find_map(|event| match event {
            Seen::Snapshot(snapshot, ..) => Some(snapshot),
            _ => None,
        })
        .expect("deletion must publish its snapshot before its result");
    assert!(snapshot.profiles.iter().all(|p| p.id != id));
    let claude: Vec<_> = snapshot
        .profiles
        .iter()
        .filter(|p| p.agent_kind == "claude")
        .collect();
    assert_eq!(claude.len(), 1);
    assert_eq!(claude[0].id, 1);
    assert!(claude[0].is_default);
    let rename = client
        .workspace
        .rename_session(uuid, "manual".into())
        .unwrap();
    client.result(rename).unwrap();
    let (snapshot, _, _) =
        client.snapshot(|s| session(s, uuid).is_some_and(|row| row.title_is_manual));
    let session = session(&snapshot, uuid).unwrap();
    assert_eq!(session.model.as_deref(), Some("before"));
    assert_eq!(session.option_as_alt, "left");
    assert_eq!(session.profile_id, None);
    let (title, is_manual, model): (String, bool, String) = db(&f.home)
        .query_row(
            "SELECT title, title_is_manual, model FROM sessions WHERE id = ?",
            [model::uuid_text(&uuid)],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(
        (title.as_str(), is_manual, model.as_str()),
        ("manual", true, "before")
    );
    let remove_empty = client.workspace.remove_project(second).unwrap();
    client.result(remove_empty).unwrap();
    let mut loaded_store = store::Store::open_at(&f.home).unwrap().0;
    assert_eq!(
        loaded_store.load().unwrap().projects[0].fields.name,
        "renamed project"
    );
}

#[test]
fn permission_review_precedes_persistence_and_is_single_use_across_profile_edits() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    f.warm();
    let mut client = f.open();
    let project = client.project(&f.project);
    let edit = client
        .workspace
        .update_profile(
            3,
            crate::profile::Field::ExtraArgs,
            "--dangerously-skip-permissions".into(),
        )
        .unwrap();
    client.result(edit).unwrap();
    let (snapshot, ..) =
        client.snapshot(|s| s.profiles.iter().any(|p| p.id == 3 && p.launch_risks != 0));
    let revision = snapshot
        .profiles
        .iter()
        .find(|p| p.id == 3)
        .unwrap()
        .revision;
    let new = |ws: &Workspace| ws.create_session(project, f.project.clone(), 3).unwrap();
    let expected = Outcome::LaunchReview {
        agent: crate::agents::AgentKind::Agy,
        risks: crate::ffi::ANYONE_LAUNCH_BYPASS,
        recovery: None,
    };
    let (request, _) = new(&client.workspace);
    assert_eq!(client.result(request).unwrap(), expected);
    let cancel = client.workspace.resolve_launch(request, false).unwrap();
    assert_eq!(client.result(cancel).unwrap(), Outcome::Done);
    let replay = client.workspace.resolve_launch(request, true).unwrap();
    assert!(matches!(client.result(replay), Err(Error::Invalid)));
    assert!(remote_list(&f.home).is_empty());
    assert!(
        store::Store::open_at(&f.home)
            .unwrap()
            .0
            .load()
            .unwrap()
            .sessions
            .is_empty()
    );

    let pick = client
        .workspace
        .queue_picked_session(
            project,
            f.project.clone(),
            3,
            revision,
            0,
            ("custom".into(), "".into()),
        )
        .unwrap();
    assert_eq!(client.result(pick).unwrap(), expected);
    let edit = client
        .workspace
        .update_profile(3, crate::profile::Field::Model, "different".into())
        .unwrap();
    client.result(edit).unwrap();
    let stale = client.workspace.resolve_launch(pick, true).unwrap();
    assert!(matches!(
        client.result(stale),
        Err(Error::InvalidProfile(_))
    ));
    assert!(remote_list(&f.home).is_empty());
    let (request, uuid) = new(&client.workspace);
    assert_eq!(client.result(request).unwrap(), expected);
    let yes = client.workspace.resolve_launch(request, true).unwrap();
    assert_eq!(client.result(yes).unwrap(), Outcome::Session(uuid));
    assert_eq!(remote_list(&f.home).len(), 1);
    let replay = client.workspace.resolve_launch(request, true).unwrap();
    assert!(matches!(client.result(replay), Err(Error::Invalid)));
    drop(client);
    let mut attached = f.open();
    attached.snapshot(|s| session(s, uuid).is_some_and(|s| s.core_id.is_some()));
    let focus = attached.workspace.focus(uuid).unwrap();
    assert_eq!(attached.result(focus).unwrap(), Outcome::Done);
    assert_eq!(remote_list(&f.home).len(), 1);
}

#[test]
fn picker_persists_only_the_session_and_rejects_a_stale_choice() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    f.warm();
    let mut client = f.open();
    let project = client.project(&f.project);
    let (snapshot, _, _) = client.snapshot(|s| !s.profiles.is_empty());
    let saved = snapshot
        .profiles
        .iter()
        .find(|p| p.agent_kind == "codex")
        .unwrap();
    let picked = |ws: &Workspace, model: &str, effort: &str| {
        ws.queue_picked_session(
            project,
            PathBuf::new(),
            saved.id,
            saved.revision,
            0,
            (model.into(), effort.into()),
        )
        .unwrap()
    };
    let invalid = picked(&client.workspace, "two words", "");
    assert!(matches!(
        client.result(invalid),
        Err(Error::InvalidProfile(_))
    ));
    let request = picked(&client.workspace, "chosen-model", "xhigh");
    let Outcome::Session(uuid) = client.result(request).unwrap() else {
        panic!("expected session")
    };
    let clear = picked(&client.workspace, "", "");
    let Outcome::Session(cleared) = client.result(clear).unwrap() else {
        panic!("expected session")
    };
    let model = store::Store::open_at(&f.home).unwrap().0.load().unwrap();
    let preset = model.profiles.iter().find(|p| p.id == saved.id).unwrap();
    assert_eq!(preset.fields.launch.model, saved.model);
    assert_eq!(preset.fields.launch.effort, saved.effort);
    assert_eq!(model.sessions.len(), 2);
    for (id, model_name, effort) in [
        (uuid, Some("chosen-model"), Some("xhigh")),
        (cleared, None, None),
    ] {
        let row = model
            .sessions
            .iter()
            .find(|s| s.id == model::uuid_text(&id))
            .unwrap();
        assert_eq!(row.profile_id, Some(saved.id));
        let mut expected = preset.fields.launch.clone();
        expected.model = model_name.map(String::from);
        expected.effort = effort.map(String::from);
        assert!(row.launch == expected);
    }

    // The click can be queued before the preset edit's snapshot reaches the UI.
    let edit = client
        .workspace
        .update_profile(
            saved.id,
            crate::profile::Field::ExtraArgs,
            "--no-daemon --sandbox read-only".into(),
        )
        .unwrap();
    let stale = picked(&client.workspace, "stale", "high");
    client.result(edit).unwrap();
    assert!(matches!(
        client.result(stale),
        Err(Error::InvalidProfile(_))
    ));
    assert_eq!(
        store::Store::open_at(&f.home)
            .unwrap()
            .0
            .load()
            .unwrap()
            .sessions
            .len(),
        2
    );
}

#[test]
fn terminal_uses_only_the_current_default_shell_even_after_profile_id_reuse() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    f.warm();
    let mut client = f.open();
    let project = client.project(&f.project);
    let (initial, _, _) = client.snapshot(|s| !s.profiles.is_empty());
    let shell = initial
        .profiles
        .iter()
        .find(|p| p.agent_kind == "shell")
        .unwrap()
        .id;

    let remove = client.workspace.remove_profile(shell).unwrap();
    client.result(remove).unwrap();
    let other = client.workspace.add_profile("claude".into()).unwrap();
    assert_eq!(client.result(other).unwrap(), Outcome::Profile(shell));
    let missing = client
        .workspace
        .queue_terminal(project, PathBuf::new())
        .unwrap();
    assert!(matches!(
        client.result(missing),
        Err(Error::MissingTerminalProfile)
    ));
    let removed_project = client.workspace.queue_terminal(-1, PathBuf::new()).unwrap();
    assert!(matches!(
        client.result(removed_project),
        Err(Error::NotFound)
    ));
    let unchanged: bool = db(&f.home)
        .query_row(
            "SELECT NOT EXISTS (SELECT 1 FROM sessions)
            AND NOT EXISTS (SELECT 1 FROM launch_profiles WHERE agent_kind = 'shell')",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(unchanged);

    let request = client.workspace.resolve_launch(missing, true).unwrap();
    let Outcome::Session(first) = client.result(request).unwrap() else {
        panic!("expected terminal after explicit rebuild");
    };
    let (snapshot, _, _) = client.snapshot(|s| session(s, first).is_some());
    let created = session(&snapshot, first).unwrap();
    assert_eq!(created.agent_kind, "shell");
    assert_eq!(Path::new(&created.cwd), f.project.canonicalize().unwrap());
    assert!(
        snapshot.profiles.iter().any(|p| {
            Some(p.id) == created.profile_id && p.agent_kind == "shell" && p.is_default
        })
    );

    // A confirmation based on a stale missing-preset alert must use the
    // new default rather than copy it or silently resurrect old settings.
    let remove = client
        .workspace
        .remove_profile(created.profile_id.unwrap())
        .unwrap();
    client.result(remove).unwrap();
    let cwd = f.project.join("worktree");
    fs::create_dir(&cwd).unwrap();
    let missing = client
        .workspace
        .queue_terminal(project, cwd.clone())
        .unwrap();
    assert!(matches!(
        client.result(missing),
        Err(Error::MissingTerminalProfile)
    ));
    let add = client.workspace.add_profile("shell".into()).unwrap();
    client.result(add).unwrap();
    let add = client.workspace.add_profile("shell".into()).unwrap();
    let Outcome::Profile(profile) = client.result(add).unwrap() else {
        panic!("expected shell profile");
    };
    let change = client.workspace.set_default_profile(profile).unwrap();
    client.result(change).unwrap();
    for rebuild in [true, false] {
        let request = if rebuild {
            client.workspace.resolve_launch(missing, true).unwrap()
        } else {
            client
                .workspace
                .queue_terminal(project, cwd.clone())
                .unwrap()
        };
        let Outcome::Session(id) = client.result(request).unwrap() else {
            panic!("expected terminal session");
        };
        let (snapshot, _, _) = client.snapshot(|s| session(s, id).is_some());
        let created = session(&snapshot, id).unwrap();
        assert_eq!(created.agent_kind, "shell");
        assert_eq!(created.profile_id, Some(profile));
        assert_eq!(Path::new(&created.cwd), cwd);
        assert_eq!(
            snapshot
                .profiles
                .iter()
                .filter(|p| p.agent_kind == "shell")
                .count(),
            2
        );
    }
}

#[test]
fn rejects_invalid_preset_updates_and_invalid_copies_before_writing() {
    use crate::profile::Field;
    let temp = temp();
    let f = Fixture::new(temp.path());
    let (mut store, _) = store::Store::open_at(&f.home).unwrap();
    let mut claude = store.load().unwrap().profiles.remove(0);
    claude.fields.launch.extra_env_json = r#"{"TERM":"fixture-secret"}"#.into();
    store.update_profile(claude.id, &claude.fields).unwrap();
    let mut client = f.open();
    let add = client.workspace.add_profile("claude".into()).unwrap();
    assert!(
        matches!(client.result(add), Err(Error::InvalidProfile(e)) if e.field == Field::ExtraEnv
        && !e.reason.contains("fixture-secret"))
    );
    let invalid_kind = client.workspace.add_profile("unknown".into()).unwrap();
    assert!(matches!(client.result(invalid_kind), Err(Error::Invalid)));
    let edit = client
        .workspace
        .update_profile(claude.id, Field::Model, "invalid model".into())
        .unwrap();
    assert!(
        matches!(client.result(edit), Err(Error::InvalidProfile(e)) if e.field == Field::Model)
    );
    let saved = store.load().unwrap().profiles;
    assert_eq!(saved.len(), 5);
    assert!(saved[0].fields.agent_kind == "claude" && saved[0].fields.is_default);
    assert!(saved[0].fields.launch == claude.fields.launch);
}

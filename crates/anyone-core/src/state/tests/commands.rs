use super::*;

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

    let mut profile = store::ProfileFields {
        agent_kind: "claude".into(),
        name: "added".into(),
        is_default: false,
        sort_order: 8,
        launch: store::LaunchOptions {
            model: Some("before".into()),
            effort: Some("high".into()),
            option_as_alt: "left".into(),
            extra_args_json: "[]".into(),
            extra_env_json: r#"{"M2_ENV":"snapshot-secret-9ea"}"#.into(),
        },
    };
    let add = client.workspace.add_profile(profile.clone()).unwrap();
    let Outcome::Profile(id) = client.result(add).unwrap() else {
        panic!("expected profile")
    };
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
    profile.launch.model = Some("after".into());
    profile.is_default = true;
    let update = client.workspace.update_profile(id, profile).unwrap();
    let remove = client.workspace.remove_profile(id).unwrap();
    client.result(update).unwrap();
    client.result(remove).unwrap();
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

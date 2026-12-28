use super::*;
use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::time::UNIX_EPOCH;

fn rollout(path: &Path, id: &str, cwd: &str) {
    fixture(
        path,
        format!(
            "{}\n",
            json!({"type":"session_meta", "payload":{"id":id,"cwd":cwd}})
        ),
    );
}

struct HoldingFiles(Child);

impl HoldingFiles {
    fn new(primary: &Path, secondary: &Path) -> Self {
        let mut child = Self(
            Command::new("/bin/sh")
                .env_clear()
                .args([
                    "-c",
                    "exec 3<\"$1\" 4<\"$2\"; printf ready; IFS= read -r line",
                    "sh",
                ])
                .args([primary, secondary])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let mut ready = [0; 5];
        child
            .0
            .stdout
            .as_mut()
            .unwrap()
            .read_exact(&mut ready)
            .unwrap();
        assert_eq!(&ready, b"ready");
        child
    }

    fn pid(&self) -> i32 {
        self.0.id() as i32
    }
}

impl Drop for HoldingFiles {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn data_directories_respect_hydrated_home_and_codex_home() {
    let root = temp();
    let home = root.path().join("user");
    let mut vars = vec![("HOME".into(), home.clone().into_os_string())];
    let data = DataDirectories::from_environment(&vars, root.path()).unwrap();
    assert_eq!(data.claude, home.join(".claude"));
    assert_eq!(data.codex, home.join(".codex"));
    assert_eq!(data.agy, home.join(".gemini/antigravity-cli"));
    assert_eq!(data.pi, home.join(".pi/agent"));
    let custom = root.path().join("custom");
    vars.push(("CODEX_HOME".into(), custom.clone().into_os_string()));
    assert_eq!(
        DataDirectories::from_environment(&vars, root.path())
            .unwrap()
            .codex,
        custom
    );
    vars.push(("CODEX_HOME".into(), "relative".into()));
    assert_eq!(
        DataDirectories::from_environment(&vars, root.path())
            .unwrap()
            .codex,
        root.path().join("relative")
    );
    assert!(!home.exists());
}

#[test]
fn claude_and_pi_resolve_known_uuid_only_at_the_expected_depth() {
    let root = temp();
    let dirs = dirs(root.path());
    for (kind, base, name) in [
        (
            AgentKind::Claude,
            dirs.claude.join("projects"),
            format!("{UUID}.jsonl"),
        ),
        (
            AgentKind::Pi,
            dirs.pi.join("sessions"),
            format!("time_{UUID}.jsonl"),
        ),
    ] {
        let record = session(kind, root.path());
        let find_path = || {
            let found = scan_vendor_session(&record, &dirs).unwrap();
            assert_eq!(found.id, UUID);
            found.transcript_path
        };
        let deep = base.join("a/nested").join(&name);
        fixture(&deep, "ignored");
        assert_eq!(find_path(), None);
        let file = base.join("a").join(&name);
        fixture(&file, "accepted");
        assert_eq!(find_path(), Some(file.canonicalize().unwrap()));
        fixture(&base.join("b").join(&name), "ambiguous");
        assert_eq!(find_path(), None);
    }
}

#[test]
fn pi_single_lookup_reports_the_first_error_in_traversal_order() {
    use super::super::identity::find_uuid_transcript;
    for duplicate_first in [true, false] {
        let fixture_dir = temp();
        let sessions = fixture_dir.path().join("sessions");
        for name in ["one", "two"] {
            fs::create_dir_all(sessions.join(name)).unwrap();
        }
        // Assign each role after observing the filesystem's enumeration order.
        let children: Vec<_> = fs::read_dir(&sessions)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        let duplicate = &children[usize::from(!duplicate_first)];
        let unreadable = &children[usize::from(duplicate_first)];
        for prefix in ["first", "second"] {
            fixture(
                &duplicate.join(format!("{prefix}_{UUID}.jsonl")),
                "transcript",
            );
        }
        fs::set_permissions(unreadable, fs::Permissions::from_mode(0o000)).unwrap();
        let result = find_uuid_transcript(AgentKind::Pi, UUID, fixture_dir.path());
        fs::set_permissions(unreadable, fs::Permissions::from_mode(0o700)).unwrap();
        let expected = if duplicate_first {
            io::ErrorKind::InvalidData
        } else {
            io::ErrorKind::PermissionDenied
        };
        assert_eq!(result.unwrap_err().kind(), expected);
    }
}

#[test]
fn codex_root_pid_lookup_validates_first_line_and_home() {
    let root = temp();
    let dirs = dirs(root.path());
    let record = session(AgentKind::Codex, root.path());
    let sessions = dirs.codex.join("sessions");
    let filename = format!("rollout-2026-12-02T12-20-00-{VENDOR}.jsonl");
    let path = sessions.join("2026/12/02").join(&filename);
    let outside = dirs.codex.join("sessions-other/2026/12/02").join(&filename);
    rollout(&outside, VENDOR, &record.cwd);
    rollout(&path, UUID, &record.cwd);
    let child = HoldingFiles::new(&path, &outside);
    // The path outside sessions and the path with mismatched metadata cannot bind.
    assert_eq!(
        probe_vendor_session(&record, child.pid(), &dirs).unwrap(),
        None
    );
    fixture(
        &path,
        format!(
            "{}\n",
            json!({"type":"session_meta", "payload":{"source":"exec","id":VENDOR,"cwd":record.cwd}})
        ),
    );
    assert_eq!(
        probe_vendor_session(&record, child.pid(), &dirs).unwrap(),
        None
    );
    rollout(&path, VENDOR, &record.cwd);
    let expected = VendorSession {
        id: VENDOR.into(),
        transcript_path: Some(path.canonicalize().unwrap()),
    };
    assert_eq!(
        probe_vendor_session(&record, child.pid(), &dirs).unwrap(),
        Some(expected)
    );
    let duplicates = HoldingFiles::new(&path, &path);
    assert!(
        probe_vendor_session(&record, duplicates.pid(), &dirs)
            .unwrap()
            .is_some()
    );
}

#[test]
fn agy_pid_lookup_ignores_wal_and_computes_canonical_layout() {
    let root = temp();
    let dirs = dirs(root.path());
    let record = session(AgentKind::Agy, root.path());
    let db = dirs.agy.join(format!("conversations/{VENDOR}.db"));
    let wal = dirs.agy.join(format!("conversations/{VENDOR}.db-wal"));
    let shm = dirs.agy.join(format!("conversations/{VENDOR}.db-shm"));
    fixture(&db, "");
    fixture(&wal, "");
    fixture(&shm, "");
    let child = HoldingFiles::new(&wal, &shm);
    assert_eq!(
        probe_vendor_session(&record, child.pid(), &dirs).unwrap(),
        None
    );
    let directory = dirs.agy.join("conversations/not-a-file.db");
    fs::create_dir(&directory).unwrap();
    let child = HoldingFiles::new(&db, &directory);
    let found = probe_vendor_session(&record, child.pid(), &dirs)
        .unwrap()
        .unwrap();
    assert_eq!(found.id, VENDOR);
    assert_eq!(
        found.transcript_path,
        Some(dirs.agy.join(format!(
            "brain/{VENDOR}/.system_generated/logs/transcript.jsonl"
        )))
    );
}

#[test]
fn codex_exit_scan_cannot_identify_even_a_unique_recent_rollout_in_the_same_cwd() {
    let root = temp();
    let dirs = dirs(root.path());
    let mut record = session(AgentKind::Codex, root.path());
    let sessions = dirs.codex.join("sessions/2026/12/02");
    let first = sessions.join(format!("rollout-a-{VENDOR}.jsonl"));
    let second = sessions.join(format!("rollout-b-{UUID}.jsonl"));
    record.dispatched_at = Some(0);
    rollout(&first, VENDOR, &record.cwd);
    rollout(&second, UUID, "/a/different/cwd");
    assert_eq!(scan_vendor_session(&record, &dirs), None);
    let created = |file| {
        fs::metadata(file)
            .unwrap()
            .created()
            .unwrap()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_micros() as i64
    };
    record.dispatched_at = Some(created(&first).max(created(&second)) + 1);
    assert_eq!(scan_vendor_session(&record, &dirs), None);
    record.dispatched_at = None;
    assert_eq!(scan_vendor_session(&record, &dirs), None);
    record.dispatched_at = Some(0);
    rollout(&second, UUID, &record.cwd);
    assert_eq!(scan_vendor_session(&record, &dirs), None);
}

#[test]
fn agy_exit_scan_needs_unique_recent_database_by_creation_time() {
    let root = temp();
    let dirs = dirs(root.path());
    let mut record = session(AgentKind::Agy, root.path());
    let base = dirs.agy.join("conversations");
    let db = base.join("first.db");
    fixture(&db, "");
    fixture(&base.join("second.db-wal"), "");
    let created = fs::metadata(&db).unwrap().created().unwrap();
    let created_us = created.duration_since(UNIX_EPOCH).unwrap().as_micros() as i64;
    let transcript = |id: &str| {
        dirs.agy.join(format!(
            "brain/{id}/.system_generated/logs/transcript.jsonl"
        ))
    };
    fixture(&transcript("first"), "{}\n");
    record.dispatched_at = Some(created_us);
    assert_eq!(scan_vendor_session(&record, &dirs), None);
    fixture(
        &transcript("first"),
        format!("{}\n", json!({"cwd": record.cwd})),
    );
    record.dispatched_at = Some(created_us + 1);
    assert_eq!(scan_vendor_session(&record, &dirs), None);
    record.dispatched_at = Some(created_us);
    assert_eq!(scan_vendor_session(&record, &dirs).unwrap().id, "first");
    fixture(&base.join("second.db"), "");
    fixture(
        &transcript("second"),
        format!("{}\n", json!({"cwd": "/another/project"})),
    );
    assert_eq!(scan_vendor_session(&record, &dirs).unwrap().id, "first");
    fixture(
        &transcript("second"),
        format!("{}\n", json!({"cwd": record.cwd})),
    );
    assert_eq!(scan_vendor_session(&record, &dirs), None);
}

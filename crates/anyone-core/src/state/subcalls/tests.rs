use super::*;
use crate::{
    observe::start_time,
    test_support::{Embedded, append, eventually, temp, uuid},
};
use std::{
    fs::{self, OpenOptions},
    os::unix::{
        fs::{MetadataExt, PermissionsExt},
        process::CommandExt,
    },
    process::{Child, Command, Stdio},
    sync::Mutex,
};

fn fingerprint(pid: i32) -> Fingerprint {
    Fingerprint {
        pid,
        started_at: start_time(pid).unwrap().unwrap(),
    }
}

fn script(dir: &Path, name: &str, contents: &str) {
    let path = dir.join(name);
    fs::write(&path, contents).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
}

fn ready(dir: &Path, name: &str) -> i32 {
    let mut pid = None;
    eventually(|| {
        pid = fs::read_to_string(dir.join(name))
            .ok()
            .and_then(|s| s.trim().parse().ok());
        pid.is_some()
    });
    pid.unwrap()
}

struct Group(Child);

impl Group {
    fn shell(dir: &Path, command: &str) -> Self {
        Self(
            Command::new("/bin/sh")
                .args(["-c", command])
                .current_dir(dir)
                .env_clear()
                .process_group(0)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
        )
    }

    fn root(&self) -> Fingerprint {
        fingerprint(self.0.id() as i32)
    }
}

impl Drop for Group {
    fn drop(&mut self) {
        // SAFETY: the fixture starts in its own group and never puts external
        // processes in it. Kill the group even when the shell exited first.
        unsafe { libc::kill(-(self.0.id() as i32), libc::SIGKILL) };
        let _ = self.0.wait();
    }
}

const FAKE: &str = r#"#!/bin/sh
printf '%s\n' "$$" > "$READY"
/bin/cat < /dev/null
while [ -e "$KEEP" ]; do /bin/sleep .03; done
"#;

#[test]
fn real_process_pipes_growth_log_exit_and_expiry() {
    let temp = temp();
    let dir = temp.path().canonicalize().unwrap();
    script(&dir, "codex", FAKE);
    for name in ["open.keep", "closed.keep", "closed.result"] {
        fs::write(dir.join(name), b"").unwrap();
    }
    let root = Group::shell(
        &dir,
        r#"
        /bin/sleep 100 | KEEP=open.keep READY=open.pid ./codex exec -m gpt-open -C sub -o open.result - > open.stdout 2> open.stderr &
        printf x | KEEP=closed.keep READY=closed.pid ./codex e --model=gpt-closed -o closed.result - > closed.stdout 2> closed.stderr &
        wait
    "#,
    );
    let open = ready(&dir, "open.pid");
    let closed = ready(&dir, "closed.pid");
    let session = uuid();
    let roots = HashMap::from([(session, Some(root.root()))]);
    let mut observer = Observer {
        retention: Retention {
            idle: Duration::from_millis(100),
            ended: Duration::from_millis(300),
        },
        ..Observer::default()
    };
    let start = Instant::now();
    let wall = model::now().unwrap();
    eventually(|| {
        observer.scan(&roots, start, wall);
        observer.calls.len() == 2
            && observer
                .calls
                .iter()
                .any(|c| c.process.pid == closed && c.stdin == StdinKind::PipeClosed)
    });
    assert!(observer.scan(&roots, start + Duration::from_millis(110), wall + 110));
    let calls = observer.snapshots(start + Duration::from_millis(110), &[]);
    let waiting = calls.iter().find(|c| c.pid == open).unwrap();
    assert_eq!(waiting.session, session);
    assert_eq!(waiting.model.as_deref(), Some("gpt-open"));
    assert_eq!(waiting.cwd.as_deref(), dir.join("sub").to_str());
    assert_eq!(
        waiting.result_path.as_deref(),
        dir.join("open.result").to_str()
    );
    assert_eq!(waiting.stdin, StdinKind::PipeOpen);
    assert_eq!(waiting.warning, SubcallWarning::WaitingStdin);
    let quiet = calls.iter().find(|c| c.pid == closed).unwrap();
    assert_eq!(quiet.stdin, StdinKind::PipeClosed);
    assert_eq!(quiet.warning, SubcallWarning::None);

    append(&dir.join("open.stdout"), b"activity\n");
    observer.scan(&roots, start + Duration::from_millis(120), wall + 120);
    assert_eq!(
        observer
            .calls
            .iter()
            .find(|c| c.id == waiting.id)
            .unwrap()
            .warning,
        SubcallWarning::None
    );
    append(
        &dir.join("open.stderr"),
        b"\x1b[31mERROR: You've hit your usage li",
    );
    observer.scan(&roots, start + Duration::from_millis(230), wall + 230);
    assert_eq!(
        observer
            .calls
            .iter()
            .find(|c| c.id == waiting.id)
            .unwrap()
            .warning,
        SubcallWarning::None
    );
    append(&dir.join("open.stderr"), b"mit.\x1b[0m\r\n");
    observer.scan(&roots, start + Duration::from_millis(240), wall + 240);
    let warned = observer.calls.iter().find(|c| c.id == waiting.id).unwrap();
    assert_eq!(warned.warning, SubcallWarning::Log);
    assert_eq!(
        warned.log_warning,
        Some(("usage limit", "ERROR: You've hit your usage limit.".into()))
    );

    fs::remove_file(dir.join("closed.keep")).unwrap();
    eventually(|| start_time(closed).unwrap().is_none());
    let ended = start + Duration::from_millis(250);
    assert!(observer.scan(&roots, ended, wall + 250));
    let calls = observer.snapshots(ended, &[]);
    let exited = calls.iter().find(|c| c.id == quiet.id).unwrap();
    assert_eq!(exited.ended_at_ms, wall + 250);
    assert_eq!(exited.warning, SubcallWarning::NoFinalOutput);
    assert!(!observer.prune(ended + Duration::from_millis(299)));
    assert!(observer.prune(ended + Duration::from_millis(300)));
    assert_eq!(observer.calls.len(), 1);
}

#[test]
fn forked_shell_keeps_the_parent_argv_but_only_execs_are_calls() {
    let temp = temp();
    let dir = temp.path();
    fs::write(dir.join("keep"), b"").unwrap();
    script(
        dir,
        "codex",
        r#"#!/bin/sh
printf '%s\n' "$$" > outer.pid
(
    KEEP=keep READY=leaf.pid ./claude -p fixture
    :
) &
printf '%s\n' "$!" > fork.pid
wait
"#,
    );
    script(dir, "claude", FAKE);
    let root = Group::shell(dir, "./codex exec fixture & wait");
    let outer = ready(dir, "outer.pid");
    let fork = ready(dir, "fork.pid");
    let leaf = ready(dir, "leaf.pid");
    let processes = ProcessTable::read().unwrap().processes;
    assert!(processes[&outer].executed && processes[&leaf].executed);
    assert!(!processes[&fork].executed);
    assert_eq!(processes[&leaf].parent, fork);
    let mut observer = Observer::default();
    let roots = HashMap::from([(uuid(), Some(root.root()))]);
    assert!(observer.scan(&roots, Instant::now(), model::now().unwrap()));
    let calls = observer.snapshots(Instant::now(), &[]);
    assert_eq!(
        calls.len(),
        2,
        "extra fork: {}",
        calls.iter().any(|c| c.pid == fork)
    );
    assert_eq!(calls[0].pid, outer);
    assert_eq!(calls[1].pid, leaf);
    assert_eq!(calls[1].parent_id, Some(calls[0].id));
}

#[test]
fn repeated_scans_find_new_children_and_parallel_calls_at_the_closest_level() {
    let temp = temp();
    let dir = temp.path();
    script(
        dir,
        "claude",
        r#"#!/bin/sh
printf '%s\n' "$$" > parent.pid
until [ -e start ]; do /bin/sleep .025; done
./codex exec nested &
./codex exec sibling &
wait
"#,
    );
    script(
        dir,
        "codex",
        r#"#!/bin/sh
printf '%s\n' "$$" > "$2.pid"
if [ "$2" = nested ]; then
  READY=leaf.pid KEEP=leaf.keep ./agy -p fixture &
  wait
else
  while [ -e leaf.keep ]; do /bin/sleep .025; done
fi
"#,
    );
    script(dir, "agy", FAKE);
    fs::write(dir.join("leaf.keep"), b"").unwrap();
    let root = Group::shell(dir, "./claude -p fixture & wait");
    let parent = ready(dir, "parent.pid");
    let session = uuid();
    let roots = HashMap::from([(session, Some(root.root()))]);
    let mut observer = Observer::default();
    assert!(observer.scan(&roots, Instant::now(), model::now().unwrap()));
    assert_eq!(observer.calls.len(), 1);
    let first_id = observer.calls[0].id;
    fs::write(dir.join("start"), b"").unwrap();
    let nested = ready(dir, "nested.pid");
    let sibling = ready(dir, "sibling.pid");
    let leaf = ready(dir, "leaf.pid");
    for _ in 0..3 {
        observer.scan(&roots, Instant::now(), model::now().unwrap());
        let rows = observer.snapshots(Instant::now(), &[]);
        assert_eq!(rows.len(), 4);
        let find = |pid| rows.iter().find(|r| r.pid == pid).unwrap();
        assert_eq!(find(parent).id, first_id);
        assert!(find(parent).parent_id.is_none());
        assert_eq!(find(nested).parent_id, Some(first_id));
        assert_eq!(find(sibling).parent_id, Some(first_id));
        assert_eq!(find(leaf).parent_id, Some(find(nested).id));
        assert_ne!(find(nested).id, find(sibling).id);
        assert!(observer.overflow().is_empty());
    }
}

#[test]
fn pid_reuse_or_a_different_owner_cannot_supply_the_missing_parent() {
    let at = Instant::now();
    let a = uuid();
    let b = uuid();
    let child = Fingerprint {
        pid: -10,
        started_at: 3000,
    };
    let parent = Fingerprint {
        pid: -20,
        started_at: 2000,
    };
    let grandparent = Fingerprint {
        pid: -30,
        started_at: 1000,
    };
    let mut observer = Observer::default();
    let mut add = |session, process, ancestors| {
        let candidate = Candidate {
            agy: None,
            rollout: None,
            stdout: None,
            details: Details {
                agent: AgentKind::Codex,
                model: None,
                effort: None,
                cwd: None,
                output: None,
            },
        };
        assert!(observer.insert(session, process, candidate, ancestors, at, 5));
    };
    add(a, child, vec![parent, grandparent]);
    add(b, parent, vec![]);
    add(
        a,
        Fingerprint {
            started_at: 4000,
            ..parent
        },
        vec![],
    );
    assert!(
        observer
            .snapshots(at, &[])
            .iter()
            .all(|c| c.parent_id.is_none())
    );
}

#[test]
fn a_verified_launcher_exec_can_still_gain_new_children() {
    let tmp = temp();
    let dir = tmp.path();
    fs::create_dir(dir.join("bin")).unwrap();
    script(
        dir,
        "pi",
        r#"#!/bin/sh
printf '%s\n' "$$" > initial.pid
until [ -e ready ]; do /bin/sleep .02; done
exec ./bin/pi -p fixture
"#,
    );
    script(
        dir,
        "bin/pi",
        r#"#!/bin/sh
printf '%s\n' "$$" > replaced.pid
KEEP=child.keep READY=child.pid ./codex exec nested &
wait
"#,
    );
    script(dir, "codex", FAKE);
    fs::write(dir.join("child.keep"), b"").unwrap();
    let root = Group::shell(dir, "./pi -p fixture & wait");
    let roots = HashMap::from([(uuid(), Some(root.root()))]);
    let pid = ready(dir, "initial.pid");
    let mut observer = Observer::default();
    assert!(observer.scan(&roots, Instant::now(), model::now().unwrap()));
    let original = observer.calls[0].id;
    let image = observer.calls[0].tracking.image.unwrap();
    fs::write(dir.join("ready"), b"").unwrap();
    assert_eq!(ready(dir, "replaced.pid"), pid);
    let child = ready(dir, "child.pid");
    assert!(!image.is_current());
    observer.scan(&roots, Instant::now(), model::now().unwrap());
    let rows = observer.snapshots(Instant::now(), &[]);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].id, original);
    assert_eq!(rows[1].pid, child);
    assert_eq!(rows[1].parent_id, Some(original));
}

#[test]
fn exec_after_a_child_exits_cannot_claim_that_child() {
    let tmp = temp();
    let dir = tmp.path();
    script(dir, "codex", FAKE);
    script(dir, "claude", FAKE);
    script(
        dir,
        "wrapper",
        r#"#!/bin/sh
printf '%s\n' "$$" > wrapper.pid
KEEP=child.keep READY=child.pid ./codex exec completed
until [ -e replace ]; do /bin/sleep .02; done
export KEEP=parent.keep READY=parent.pid
exec ./claude -p new
"#,
    );
    for name in ["child.keep", "parent.keep"] {
        fs::write(dir.join(name), b"").unwrap();
    }
    let root = Group::shell(dir, "./wrapper & wait");
    let roots = HashMap::from([(uuid(), Some(root.root()))]);
    let wrapper = fingerprint(ready(dir, "wrapper.pid"));
    let child = ready(dir, "child.pid");
    let mut observer = Observer::default();
    assert!(observer.scan(&roots, Instant::now(), model::now().unwrap()));
    assert_eq!(observer.calls.len(), 1);
    fs::remove_file(dir.join("child.keep")).unwrap();
    eventually(|| start_time(child).unwrap().is_none());
    assert!(observer.scan(&roots, Instant::now(), model::now().unwrap()));
    assert!(observer.calls[0].ended.is_some());
    fs::write(dir.join("replace"), b"").unwrap();
    assert_eq!(fingerprint(ready(dir, "parent.pid")), wrapper);
    assert!(observer.scan(&roots, Instant::now(), model::now().unwrap()));
    assert_eq!(observer.calls.len(), 2);
    assert!(observer.calls.iter().all(|call| call.parent_id.is_none()));
}

#[test]
fn timed_out_call_recovers_its_id_before_a_child_is_discovered() {
    let tmp = temp();
    let dir = tmp.path();
    script(dir, "codex", FAKE);
    script(
        dir,
        "claude",
        r#"#!/bin/sh
printf '%s\n' "$$" > middle.pid
until [ -e child ]; do /bin/sleep .02; done
KEEP=keep READY=leaf.pid ./codex exec child &
wait
"#,
    );
    fs::write(dir.join("keep"), b"").unwrap();
    let root = Group::shell(dir, "./claude -p fixture & wait");
    let roots = HashMap::from([(uuid(), Some(root.root()))]);
    let middle = ready(dir, "middle.pid");
    let mut observer = Observer::default();
    let now = Instant::now();
    let wall = model::now().unwrap();
    assert!(observer.scan(&roots, now, wall));
    let id = observer.calls[0].id;
    observer.refresh(now, wall, false, |_| Liveness::Unconfirmed);
    let later = now + Duration::from_secs(31);
    assert!(observer.refresh(later, wall + 31000, true, |_| Liveness::Unconfirmed));
    assert!(observer.calls[0].ended.is_some());
    fs::write(dir.join("child"), b"").unwrap();
    let leaf = ready(dir, "leaf.pid");
    observer.scan(&roots, later, wall + 31000);
    let rows = observer.snapshots(later, &[]);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].id, id);
    assert_eq!(rows[0].pid, middle);
    assert_eq!(rows[0].ended_at_ms, 0);
    assert_eq!(rows[1].pid, leaf);
    assert_eq!(rows[1].parent_id, Some(id));
}

#[test]
fn blocks_unreadable_ancestors_and_links_late_parents_without_losing_the_follow() {
    let temp = temp();
    let dir = temp.path();
    script(
        dir,
        "codex",
        r#"#!/bin/sh
        if [ "$2" = outer ]; then
            ./codex exec inner &
            printf '%s\n' "$$" > outer.pid
            wait
        else
            printf '%s\n' "$$" > inner.pid
            while [ -e inner.keep ]; do /bin/sleep .03; done
        fi
    "#,
    );
    fs::write(dir.join("inner.keep"), b"").unwrap();
    let mut root = Group::shell(
        dir,
        r#"
        ./codex exec outer &
        until [ -e release-root ]; do /bin/sleep .01; done
    "#,
    );
    let outer = ready(dir, "outer.pid");
    let inner = ready(dir, "inner.pid");
    let session = uuid();
    let root_process = root.root();
    let now = Instant::now();
    let wall = model::now().unwrap();
    let mut observer = Observer::default();
    let stale = Fingerprint {
        started_at: root_process.started_at - 1,
        ..root_process
    };
    assert!(!observer.scan(&HashMap::from([(session, Some(stale))]), now, wall));

    let roots = HashMap::from([(session, Some(root_process))]);
    let mut table = ProcessTable::read().unwrap();
    let mut args = InvocationArgs::new().unwrap();
    table.processes.get_mut(&outer).unwrap().traced = true;
    assert!(!observer.discover(
        &table,
        &roots,
        |pid, source| args.read(pid, source),
        now,
        wall
    ));
    table.processes.get_mut(&outer).unwrap().traced = false;
    assert!(!observer.discover(
        &table,
        &roots,
        |pid, source| {
            if pid == outer {
                Err(std::io::ErrorKind::PermissionDenied.into())
            } else {
                args.read(pid, source)
            }
        },
        now,
        wall
    ));
    assert!(observer.calls.is_empty());

    // The outer PID may previously have had nonmatching argv (e.g. before
    // exec). Discovering its role later must preserve the original child ID.
    assert!(observer.discover(
        &table,
        &roots,
        |pid, source| {
            if pid == outer {
                Ok(None)
            } else {
                args.read(pid, source)
            }
        },
        now,
        wall
    ));
    assert_eq!(observer.calls.len(), 1);
    assert_eq!(observer.calls[0].process.pid, inner);
    observer
        .follow(Some((observer.calls[0].id, SubcallStream::Stdout)), now)
        .unwrap();
    let id = observer.calls[0].id;
    assert!(observer.scan(&roots, now, wall));
    assert_eq!(observer.calls.len(), 2);
    assert_eq!(observer.calls[1].process.pid, outer);
    let parent = observer.calls[1].id;
    assert_eq!(observer.calls[0].parent_id, Some(parent));
    assert_eq!(observer.following.as_ref().unwrap().id, id);

    fs::write(dir.join("release-root"), b"").unwrap();
    assert!(root.0.wait().unwrap().success());
    eventually(|| {
        ProcessTable::read()
            .unwrap()
            .processes
            .get(&outer)
            .is_some_and(|p| p.parent == 1)
    });
    observer.scan(
        &HashMap::from([(session, None)]),
        Instant::now(),
        model::now().unwrap(),
    );
    assert_eq!(observer.calls.len(), 2);
    assert_eq!(observer.calls[0].session, session);
    assert_eq!(observer.calls[0].id, id);
    assert_eq!(observer.calls[0].parent_id, Some(parent));
    assert!(observer.calls[0].ended.is_none());
}

fn native_codex(dir: &Path) {
    // A native fixture has the eligible kernel name "codex" after adoption.
    let source = dir.join("fixture.c");
    fs::write(
        &source,
        r#"
#include <stdio.h>
#include <unistd.h>
int main(void) {
    FILE *ready = fopen("orphan.pid", "w");
    if (!ready) return 1;
    fprintf(ready, "%d\n", getpid());
    fclose(ready);
    if (access("child-mode", F_OK) == 0) {
        while (access("start-child", F_OK) != 0 && access("orphan.keep", F_OK) == 0) usleep(10000);
        if (access("orphan.keep", F_OK) != 0) return 0;
        if (fork() == 0) {
            execl("./leaf/codex", "codex", "exec", "fixture", (char*)0);
            _exit(1);
        }
    }
    while (access("orphan.keep", F_OK) == 0) usleep(20000);
    return 0;
}
"#,
    )
    .unwrap();
    let built = Command::new("/usr/bin/cc")
        .arg(source)
        .arg("-o")
        .arg(dir.join("codex"))
        .output()
        .unwrap();
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
}

#[test]
fn adopted_parent_can_gain_children_before_and_after_reconnect_without_rollout_claims() {
    let tmp = temp();
    let dir = tmp.path();
    native_codex(dir);
    fs::create_dir(dir.join("leaf")).unwrap();
    script(
        dir,
        "leaf/codex",
        r#"#!/bin/sh
printf '%s\n' "$$" > leaf.pid
while [ -e orphan.keep ]; do /bin/sleep .02; done
"#,
    );
    for name in ["orphan.keep", "child-mode"] {
        fs::write(dir.join(name), b"").unwrap();
    }
    let session = uuid();
    let root = Group::shell(
        dir,
        &format!(
            "export ANYONE_SESSION_ID={} CODEX_HOME=$PWD; (./codex exec middle & :) ; while [ -e orphan.keep ]; do /bin/sleep .03; done",
            model::uuid_text(&session)
        ),
    );
    let parent = ready(dir, "orphan.pid");
    eventually(|| Process::read(parent).is_some_and(|p| p.parent == 1));
    let roots = HashMap::from([(session, Some(root.root()))]);
    let mut before = Observer::default();
    assert!(before.scan(&roots, Instant::now(), model::now().unwrap()));
    assert_eq!(before.calls.len(), 1);
    fs::write(dir.join("start-child"), b"").unwrap();
    let child = ready(dir, "leaf.pid");
    let mut after = Observer::default();
    for observer in [&mut before, &mut after] {
        observer.scan(&roots, Instant::now(), model::now().unwrap());
        observer.scan(&roots, Instant::now(), model::now().unwrap());
        assert_eq!(observer.calls.len(), 2);
        assert_eq!(observer.calls[0].process.pid, parent);
        assert_eq!(observer.calls[1].process.pid, child);
        assert_eq!(observer.calls[1].details.agent, AgentKind::Codex);
        assert_eq!(observer.calls[1].parent_id, Some(observer.calls[0].id));
        assert!(
            observer
                .calls
                .iter()
                .all(|c| c.session == session && matches!(c.rollout, rollout::Link::Unavailable))
        );
    }
    fs::remove_file(dir.join("orphan.keep")).unwrap();
}

#[test]
fn a_launcher_that_execs_before_adoption_can_gain_children_only_for_its_verified_owner() {
    let tmp = temp();
    let dir = tmp.path();
    native_codex(dir);
    for path in ["bin", "leaf"] {
        fs::create_dir(dir.join(path)).unwrap();
    }
    script(
        dir,
        "bin/codex",
        r#"#!/bin/sh
printf '%s\n' "$$" > initial.pid
until [ -e replace ]; do /bin/sleep .02; done
exec ./codex exec middle
"#,
    );
    script(dir, "leaf/codex", FAKE);
    for path in ["orphan.keep", "child-mode"] {
        fs::write(dir.join(path), b"").unwrap();
    }
    let owner = uuid();
    let other = uuid();
    let root = Group::shell(
        dir,
        &format!(
            r#"
export ANYONE_SESSION_ID={} CODEX_HOME=$PWD READY=leaf.pid KEEP=orphan.keep
(./bin/codex exec middle & while [ ! -e orphan.pid ]; do /bin/sleep .02; done)
while [ -e orphan.keep ]; do /bin/sleep .03; done
"#,
            model::uuid_text(&owner)
        ),
    );
    let pid = ready(dir, "initial.pid");
    let roots = HashMap::from([(owner, Some(root.root())), (other, None)]);
    let mut observer = Observer::default();
    let scan =
        |observer: &mut Observer| observer.scan(&roots, Instant::now(), model::now().unwrap());
    assert!(scan(&mut observer));
    assert_eq!(observer.calls.len(), 1);
    let id = observer.calls[0].id;
    let old = observer.calls[0].tracking.image.unwrap();

    fs::write(dir.join("replace"), b"").unwrap();
    assert_eq!(ready(dir, "orphan.pid"), pid);
    eventually(|| Process::read(pid).is_some_and(|p| p.parent == 1 && p.orphan_candidate));
    assert!(!old.is_current());
    fs::write(dir.join("start-child"), b"").unwrap();
    let child = ready(dir, "leaf.pid");
    let table = ProcessTable::read().unwrap();
    let mut args = InvocationArgs::new().unwrap();
    // Neither another live session's marker nor an unknown working directory
    // can renew the old launcher's identity.
    for claimed in [other, owner] {
        observer.discover(
            &table,
            &roots,
            |observed, source| {
                let Some((uuid, mut candidate)) = args.read(observed, source)? else {
                    return Ok(None);
                };
                if observed != pid {
                    return Ok(Some((uuid, candidate)));
                }
                if claimed == owner {
                    candidate.details.cwd = None;
                }
                Ok(Some((claimed, candidate)))
            },
            Instant::now(),
            model::now().unwrap(),
        );
        assert_eq!(observer.calls.len(), 1);
        assert!(observer.calls[0].tracking.image == Some(old));
    }
    for _ in 0..2 {
        scan(&mut observer);
        assert_eq!(observer.calls.len(), 2);
        assert_eq!(observer.calls[0].id, id);
        let leaf = &observer.calls[1];
        assert_eq!(leaf.process.pid, child);
        assert_eq!(leaf.session, owner);
        assert_eq!(leaf.parent_id, Some(id));
        assert!(matches!(leaf.rollout, rollout::Link::Unavailable));
    }
    fs::remove_file(dir.join("orphan.keep")).unwrap();
}

#[test]
fn attributes_an_orphan_even_after_the_descendant_budget_is_exhausted() {
    let temp = temp();
    let dir = temp.path();
    native_codex(dir);
    fs::write(dir.join("orphan.keep"), b"").unwrap();
    let session = uuid();
    let marker = model::uuid_text(&session);
    let mut root = Group::shell(
        dir,
        &format!(
            r#"
        ANYONE_SESSION_ID={marker} READY=orphan.pid KEEP=orphan.keep ./codex exec -m gpt-orphan > orphan.log &
        until [ -s orphan.pid ]; do /bin/sleep .01; done
    "#
        ),
    );
    let pid = ready(dir, "orphan.pid");
    assert!(root.0.wait().unwrap().success());
    eventually(|| {
        ProcessTable::read()
            .unwrap()
            .processes
            .get(&pid)
            .is_some_and(|p| p.parent == 1)
    });
    let mut table = ProcessTable::read().unwrap();
    assert!(table.processes[&pid].orphan_candidate);
    let mut observer = Observer::default();
    let now = Instant::now();
    let wall = model::now().unwrap();
    assert!(!observer.scan(&HashMap::from([(uuid(), None)]), now, wall));
    let fake = |pid, parent| Process {
        fingerprint: Fingerprint { pid, started_at: 1 },
        parent,
        _group: 0,
        same_user: true,
        executed: true,
        traced: false,
        orphan_candidate: false,
    };
    let fake_root = fake(2_000_000, 0);
    table.processes.insert(fake_root.fingerprint.pid, fake_root);
    let children = (2_000_001..).take(MAX_VISITED).collect::<Vec<_>>();
    for &child in &children {
        table
            .processes
            .insert(child, fake(child, fake_root.fingerprint.pid));
    }
    table.children.insert(fake_root.fingerprint.pid, children);
    let mut args = InvocationArgs::new().unwrap();
    let mut examined = 0;
    assert!(observer.discover(
        &table,
        &HashMap::from([(session, Some(fake_root.fingerprint))]),
        |pid, source| {
            if pid > 2_000_000 {
                examined += 1;
                Ok(None)
            } else {
                args.read(pid, source)
            }
        },
        now,
        wall
    ));
    assert_eq!(examined, MAX_VISITED - MAX_ORPHANS);
    assert_eq!(observer.calls.len(), 1);
    let call = &observer.calls[0];
    assert_eq!(call.stdin, StdinKind::DevNull);
    assert_eq!(call.details.model.as_deref(), Some("gpt-orphan"));
    assert_eq!(call.session, session);
    assert_eq!(call.process.pid, pid);
}

#[test]
fn cpu_window_and_publication_are_independent() {
    let now = Instant::now();
    let idle = Duration::from_secs(45);
    let mut c = Call::new(
        1,
        uuid(),
        fingerprint(std::process::id() as i32),
        Details {
            agent: AgentKind::Codex,
            model: None,
            effort: None,
            cwd: None,
            output: None,
        },
        Tracking::new(1, None, Vec::new()),
        now,
    );
    assert!(!c.sample_cpu(now, idle, Some(10)));
    assert_eq!(c.snapshot(now + Duration::from_secs(4)).cpu_ns, 0);
    assert_eq!(c.snapshot(now + Duration::from_secs(5)).cpu_ns, 10);
    assert!(!c.sample_cpu(now + idle, idle, Some(200_000_010)));
    assert!(c.sample_cpu(now + idle * 2, idle, Some(400_000_009)));
    assert!(!c.sample_cpu(now + idle * 2, idle, None));
}

#[test]
fn capacity_prefers_live_calls_and_evicts_the_earliest_end() {
    let mut observer = Observer::default();
    let session = uuid();
    let start = Instant::now();
    let add = |observer: &mut Observer, pid| {
        assert!(observer.insert(
            session,
            Fingerprint {
                pid,
                started_at: 1_000_000
            },
            Candidate {
                agy: None,
                rollout: None,
                details: Details {
                    agent: AgentKind::Codex,
                    model: None,
                    effort: None,
                    cwd: None,
                    output: None,
                },
                stdout: None,
            },
            Vec::new(),
            start,
            1000,
        ));
    };
    for i in 1..=MAX_PER_SESSION {
        add(&mut observer, -(i as i32));
    }
    add(&mut observer, -100);
    assert_eq!(observer.calls.len(), MAX_PER_SESSION);
    assert_eq!(observer.overflow()[&session], 1);
    assert!(observer.live());
    observer.calls[0].ended = Some((start + Duration::from_secs(2), 3000));
    observer.calls[1].ended = Some((start + Duration::from_secs(1), 2000));
    observer
        .follow(Some((2, SubcallStream::Stdout)), start)
        .unwrap();
    add(&mut observer, -101);
    observer.check_follow();
    assert_eq!(observer.calls.len(), MAX_PER_SESSION);
    assert!(observer.calls.iter().any(|c| c.id == 1));
    assert!(observer.calls.iter().all(|c| c.id != 2));
    assert_eq!(observer.calls.last().unwrap().id, 9);
    assert!(observer.following.is_none());
    observer.remove_session(session);
    assert!(!observer.live());
    assert!(observer.calls.is_empty() && observer.overflow().is_empty());
}

#[test]
fn finished_calls_with_piped_stdout_have_no_warning() {
    for (agent, args) in [
        (AgentKind::Codex, "exec"),
        (AgentKind::Claude, "-p"),
        (AgentKind::Agy, "-p"),
        (AgentKind::Pi, "-p"),
    ] {
        let temp = temp();
        let dir = temp.path();
        let name = agent.as_str();
        script(
            dir,
            name,
            r#"#!/bin/sh
printf '%s\n' "$$" > ready
until [ -e finish ]; do /bin/sleep .01; done
printf 'final answer\n'
"#,
        );
        let root = Group::shell(
            dir,
            &format!("./{name} {args} fixture | /bin/cat > captured\nexec /bin/sleep 60"),
        );
        let pid = ready(dir, "ready");
        let roots = HashMap::from([(uuid(), Some(root.root()))]);
        let mut observer = Observer::default();
        let now = Instant::now();
        let wall = model::now().unwrap();
        assert!(observer.scan(&roots, now, wall));
        assert_eq!(observer.calls.len(), 1, "{name}");
        let call = &observer.calls[0];
        assert_eq!(call.process.pid, pid);
        assert_eq!(call.details.agent, agent);
        assert!(call.ended.is_none());
        assert!(call.path(SubcallStream::Result).is_none());

        fs::write(dir.join("finish"), b"").unwrap();
        eventually(|| {
            start_time(pid).unwrap().is_none()
                && fs::read(dir.join("captured")).is_ok_and(|bytes| bytes == b"final answer\n")
        });
        assert!(observer.scan(&roots, now + SCAN_INTERVAL, wall + 1000));
        let call = &observer.calls[0];
        assert!(call.ended.is_some(), "{name}");
        assert_eq!(call.warning, SubcallWarning::None, "{name}");
    }
}

#[test]
fn codex_result_uses_stdout_unless_an_explicit_file_is_set() {
    use SubcallWarning::NoFinalOutput;

    let cases = [
        (
            "stdout has output",
            "stdout answer\n",
            None,
            SubcallWarning::None,
        ),
        ("stdout is empty", "", None, NoFinalOutput),
        (
            "explicit file has output",
            "",
            Some(Some("file answer\n")),
            SubcallWarning::None,
        ),
        (
            "explicit file is empty",
            "stdout answer\n",
            Some(Some("")),
            NoFinalOutput,
        ),
        (
            "explicit file is missing",
            "stdout answer\n",
            Some(None),
            NoFinalOutput,
        ),
    ];
    let now = Instant::now();
    let session = uuid();
    let process = fingerprint(std::process::id() as i32);
    for (case, stdout_text, explicit_text, warning) in cases {
        let temp = temp();
        let stdout = temp.path().join("stdout");
        let output = temp.path().join("result");
        fs::write(&stdout, stdout_text).unwrap();
        if let Some(Some(text)) = explicit_text {
            fs::write(&output, text).unwrap();
        }
        let meta = fs::metadata(&stdout).unwrap();
        let mut call = Call::new(
            1,
            session,
            process,
            Details {
                agent: AgentKind::Codex,
                model: None,
                effort: None,
                cwd: None,
                output: explicit_text.map(|_| output.clone()),
            },
            Tracking::new(1, None, Vec::new()),
            now,
        );
        call.stdout = Some(OutputFile {
            path: stdout.clone(),
            device: meta.dev(),
            inode: meta.ino(),
            len: meta.len(),
        });
        call.finish(now, 1);
        assert_eq!(call.warning, warning, "{case}");

        let result = call.log_source(SubcallStream::Result).unwrap();
        let expected_path = if explicit_text.is_some() {
            &output
        } else {
            &stdout
        };
        assert_eq!(result.path(), expected_path, "{case}");
        let expected_text = explicit_text
            .unwrap_or(Some(stdout_text))
            .unwrap_or_default();
        assert!(
            matches!(
                Tail::default().update(Some(result), true),
                Some(TailUpdate::Text { reset: true, text }) if text == expected_text
            ),
            "{case}"
        );
    }
}

#[test]
fn tail_resets_appends_rotates_and_stops() {
    let temp = temp();
    let log = temp.path().join("log");
    let mut data = vec![b'x'; logs::TAIL_LIMIT];
    data.extend_from_slice(b"\nlast\x1b[2K\r\x07\tline\n");
    fs::write(&log, data).unwrap();
    let session = uuid();
    let now = Instant::now();
    let mut observer = Observer::default();
    let call = Call::new(
        1,
        session,
        fingerprint(std::process::id() as i32),
        Details {
            agent: AgentKind::Codex,
            model: None,
            effort: None,
            cwd: None,
            output: Some(log.clone()),
        },
        Tracking::new(1, None, Vec::new()),
        now,
    );
    observer.calls.push(call);
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = events.clone();
    let capture = move |event: Event<'_>| {
        if let Event::SubcallLog(SubcallLog {
            id,
            stream,
            reset,
            text,
            stop_reason,
        }) = event
        {
            assert_eq!(stop_reason, SubcallLogStopReason::Following);
            sink.lock()
                .unwrap()
                .push((id, stream, reset, text.to_owned()));
        }
    };

    observer
        .follow(Some((1, SubcallStream::Result)), now)
        .unwrap();
    observer.tick_follow(now, &capture);
    append(&log, b"\xf0\x9f");
    observer.tick_follow(now + SCAN_INTERVAL, &capture);
    append(&log, b"\xa6\x80\xff\n\x1b]clipboard");
    observer.tick_follow(now + SCAN_INTERVAL * 2, &capture);
    append(&log, b"hidden\x1b\\visible\n");
    observer.tick_follow(now + SCAN_INTERVAL * 3, &capture);
    fs::write(&log, b"truncated\n").unwrap();
    observer.tick_follow(now + SCAN_INTERVAL * 4, &capture);
    fs::write(
        temp.path().join("new"),
        b"replacement with a different inode\n",
    )
    .unwrap();
    fs::rename(temp.path().join("new"), &log).unwrap();
    observer.tick_follow(now + SCAN_INTERVAL * 5, &capture);
    observer.follow(None, now).unwrap();
    append(&log, b"ignored");
    observer.tick_follow(now + SCAN_INTERVAL * 6, &capture);
    assert_eq!(
        events.lock().unwrap().as_slice(),
        [
            (1, SubcallStream::Result, true, "last\tline\n".into()),
            (1, SubcallStream::Result, false, "🦀\u{fffd}\n".into()),
            (1, SubcallStream::Result, false, "visible\n".into()),
            (1, SubcallStream::Result, true, "truncated\n".into()),
            (
                1,
                SubcallStream::Result,
                true,
                "replacement with a different inode\n".into()
            ),
        ]
    );
    observer
        .follow(Some((1, SubcallStream::Result)), now)
        .unwrap();
    observer.calls[0].ended = Some((now, 1));
    assert!(observer.prune(now + observer.retention.ended));
    assert!(observer.following.is_none());
    observer.tick_follow(now + observer.retention.ended, &capture);
    assert_eq!(events.lock().unwrap().len(), 5);
}

#[test]
fn redirected_pi_output_can_be_followed_but_never_authorizes_a_turn() {
    let daemon = Embedded::new();
    let home = daemon.home.path();
    let (mut db, _) = store::Store::open_at(home).unwrap();
    let rows = db.load().unwrap();
    let mut state = State::new(
        db,
        rows,
        Arc::new(daemon.runtime(Box::new(|_, _| {}))),
        Arc::default(),
        home.into(),
        Arc::new(|_| {}),
    );
    script(
        home,
        "pi",
        r#"#!/bin/sh
printf '%s\n' '{"reply":"one"}'
printf '%s\n' 'usage limit' >&2
printf '%s\n' "$$" > ready
while [ -e keep ]; do /bin/sleep .02; done
"#,
    );
    fs::write(home.join("keep"), b"").unwrap();
    let root = Group::shell(
        home,
        "./pi --mode json -p fixture > events 2> warning & wait",
    );
    let pid = ready(home, "ready");
    let roots = HashMap::from([(uuid(), Some(root.root()))]);
    let scan = |state: &mut State| {
        state
            .subcalls
            .scan(&roots, Instant::now(), model::now().unwrap());
    };
    scan(&mut state);
    assert_eq!(state.subcalls.calls.len(), 1);
    let call = &state.subcalls.calls[0];
    assert_eq!(call.process.pid, pid);
    assert_eq!(call.details.agent, AgentKind::Pi);
    let id = call.id;
    let path = home.join("events");
    let inode = fs::metadata(&path).unwrap().ino();

    // A separate file description can overwrite the same bytes without
    // changing the observed process's descriptor position or the file size.
    use std::os::unix::fs::FileExt;
    OpenOptions::new()
        .write(true)
        .open(&path)
        .unwrap()
        .write_all_at(b"two", b"{\"reply\":\"".len() as u64)
        .unwrap();
    assert_eq!(fs::metadata(&path).unwrap().ino(), inode);
    assert_eq!(fs::read_to_string(&path).unwrap(), "{\"reply\":\"two\"}\n");
    fs::remove_file(home.join("keep")).unwrap();
    eventually(|| start_time(pid).unwrap().is_none());
    scan(&mut state);
    let rows = state.subcalls.snapshots(Instant::now(), &state.sessions);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].warning, SubcallWarning::Log);
    assert_eq!(
        rows[0].log_warning,
        Some(("usage limit", "usage limit".into()))
    );
    state
        .follow_subcall(Some((id, SubcallStream::Stdout)))
        .unwrap();
    assert!(matches!(state.follow_timeline(id, 1), Err(Error::NotFound)));
    assert!(state.subcalls.timeline.is_none());
    assert_eq!(state.subcalls.following.as_ref().unwrap().id, id);
}

fn ready_workspace(daemon: &Embedded, count: usize, events: Arc<Events>) -> State {
    let home = daemon.home.path();
    let (mut db, _) = store::Store::open_at(home).unwrap();
    let rows = db.load().unwrap();
    let runtime = Arc::new(daemon.runtime(Box::new(|_, _| {})));
    let mut state = State::new(db, rows, runtime, Arc::default(), home.into(), events);
    let path = home.to_str().unwrap();
    let project = state
        .store
        .insert_project(&store::ProjectFields {
            key: path.into(),
            name: "fixture".into(),
            root_path: path.into(),
            git_common_dir: None,
            sort_order: 0,
            created_at: 0,
        })
        .unwrap();
    let profile = state
        .profiles
        .iter()
        .find(|p| p.fields.agent_kind == "codex")
        .unwrap()
        .id;
    let now = model::now().unwrap();
    for _ in 0..count {
        let id = uuid();
        let row = state
            .store
            .insert_session(&store::NewSession {
                id: model::uuid_text(&id),
                project_id: project,
                cwd: path,
                launch: store::SessionLaunch::Profile(profile),
                status: store::SessionStatus {
                    state: "Ready",
                    unread: false,
                    last_active_at: now,
                },
                created_at: now,
            })
            .unwrap();
        state.sessions.push(model::Session::new(id, row));
    }
    state
}

#[test]
fn a_late_reopen_check_cannot_release_a_screen_after_disconnect() {
    let daemon = Embedded::new();
    let replies = Arc::new(Mutex::new(Vec::new()));
    let output = replies.clone();
    let mut state = ready_workspace(
        &daemon,
        1,
        Arc::new(move |event| {
            if let Event::Command { request, result } = event {
                output.lock().unwrap().push((request, result));
            }
        }),
    );
    state.inventory.known = true;
    state.exited(0, anyoned::protocol::Exit::Code(0)).unwrap();
    let owner = state.sessions[0].uuid;
    let run = state.sessions[0].finished_run().unwrap();
    state.command(8, Action::FinishExited(vec![(owner, run)], true));
    state.tick_finish();
    state.listed(Ok(vec![]));
    assert!(state.closing.finishing(owner) && state.inventory.listing);
    let Some(Message::Inspected(request, report)) = state
        .mailbox
        .receive(Some(Instant::now() + Duration::from_secs(3)))
        .unwrap()
    else {
        panic!("expected final transcript review")
    };
    state.remote_event(io::RemoteEvent::Disconnected);
    state.inspected(request, report);
    assert_eq!(state.sessions[0].finished_run(), Some(run));
    assert!(!state.closing.finishing(owner) && !state.inventory.listing);
    assert_eq!(state.store.load().unwrap().sessions[0].state, "Exited");
    assert!(matches!(
        replies.lock().unwrap().as_slice(),
        [(8, Err(Error::OldProcessUnavailable))]
    ));
}

#[test]
fn finished_actions_recheck_live_calls_and_keep_pending_reopen_in_its_project() {
    let daemon = Embedded::new();
    let errors = Arc::new(Mutex::new(Vec::new()));
    let captured = errors.clone();
    let mut state = ready_workspace(
        &daemon,
        1,
        Arc::new(move |event| {
            if let Event::Command { request, result } = event {
                captured.lock().unwrap().push((request, result));
            }
        }),
    );
    state.inventory.known = true;
    let session = &mut state.sessions[0];
    let owner = session.uuid;
    let project = session.row.project_id;
    state.exited(0, anyoned::protocol::Exit::Code(0)).unwrap();
    let session = &state.sessions[0];
    let runs = vec![(owner, session.finished_run().unwrap())];
    let process = Fingerprint {
        pid: -1,
        started_at: 1,
    };
    state.subcalls.calls.push(Call::new(
        1,
        owner,
        process,
        Details {
            agent: AgentKind::Pi,
            model: None,
            effort: None,
            cwd: None,
            output: None,
        },
        Tracking::new(0, None, Vec::new()),
        Instant::now(),
    ));
    state.command(1, Action::FinishExited(runs.clone(), true));
    state.subcalls.calls.clear();
    state.subcalls.extra.insert(
        process,
        Extra {
            session: owner,
            tracking: Tracking::new(0, None, Vec::new()),
        },
    );
    state.command(2, Action::FinishExited(runs.clone(), false));
    assert!(!state.sessions[0].row.closing);
    state.subcalls.extra.clear();
    state.command(3, Action::FinishExited(runs, true));
    assert!(state.closing.finishing(owner));
    state.command(4, Action::RemoveProject(project));
    assert!(matches!(
        errors.lock().unwrap().as_slice(),
        [
            (1, Err(Error::Invalid)),
            (2, Err(Error::Invalid)),
            (4, Err(Error::ProjectInUse))
        ]
    ));
    state.tick_finish();
    assert!(state.inventory.listing);
    state.listed(Ok(vec![]));
    assert!(state.closing.finishing(owner) && state.inventory.listing);
    let Some(Message::Inspected(request, report)) = state
        .mailbox
        .receive(Some(Instant::now() + Duration::from_secs(3)))
        .unwrap()
    else {
        panic!("expected final transcript review")
    };
    state.inspected(request, report);
    assert!(
        matches!(errors.lock().unwrap().last(), Some((3, Ok(Outcome::Session(id)))) if *id == owner)
    );
}

#[test]
fn reading_a_warning_is_scoped_to_the_presented_run_call_and_evidence() {
    let daemon = Embedded::new();
    let mut state = ready_workspace(&daemon, 2, Arc::new(|_| {}));
    let active = state.sessions[0].uuid;
    let owner = state.sessions[1].uuid;
    let run = state.sessions[1].run_us();
    state.focused = Some(active);
    state.sessions[1].row.unread = true;
    for id in [17, 18] {
        let mut call = Call::new(
            id,
            owner,
            Fingerprint {
                pid: -(id as i32),
                started_at: 1,
            },
            Details {
                agent: AgentKind::Codex,
                model: None,
                effort: None,
                cwd: None,
                output: None,
            },
            Tracking::new(0, None, Vec::new()),
            Instant::now(),
        );
        assert!(call.update_warning(true, false));
        state.subcalls.calls.push(call);
    }
    state.notify_subcall_alerts();
    let first = state.subcalls.calls[0].pending_warning();
    assert_ne!(first, 0);
    assert!(!state.subcalls.calls[0].update_warning(true, false));
    assert!(state.read_subcall_warning(owner, run, 17, first).is_err());
    state.app_active = true;
    assert!(state.read_subcall_warning(owner, run, 17, first).is_err());
    state.set_reading_window(true, Instant::now());
    assert!(state.read_subcall_warning(active, run, 17, first).is_err());
    assert!(
        state
            .read_subcall_warning(owner, run + 1, 17, first)
            .is_err()
    );
    assert!(state.read_subcall_warning(owner, run, 17, 0).is_err());
    state.sessions[1].displaced = true;
    assert!(state.read_subcall_warning(owner, run, 17, first).is_err());
    state.sessions[1].displaced = false;
    assert_eq!(state.subcalls.calls[0].pending_warning(), first);
    state.command(123, Action::ReadSubcallWarning(owner, run, 17, first));
    let view = state.subcalls.snapshots(Instant::now(), &state.sessions);
    assert_eq!(view[0].pending_warning, 0);
    assert_eq!(view[0].warning, SubcallWarning::WaitingStdin);
    assert_ne!(view[1].pending_warning, 0);
    assert!(state.sessions[1].row.unread);
    assert_eq!(state.focused, Some(active));
    let call = &mut state.subcalls.calls[0];
    assert!(!call.update_warning(true, false));
    assert_eq!(call.pending_warning(), 0);
    assert!(call.update_warning(false, false));
    assert!(call.update_warning(true, false));
    let again = call.pending_warning();
    assert_ne!(again, first);
    assert!(state.read_subcall_warning(owner, run, 17, first).is_err());
    assert_eq!(state.subcalls.calls[0].pending_warning(), again);
    state.subcalls.calls[0].log_warning = Some(("usage limit", "usage limit".into()));
    assert!(state.subcalls.calls[0].set_warning(SubcallWarning::None, true));
    assert!(state.read_subcall_warning(owner, run, 17, again).is_err());
    let latest = state.subcalls.calls[0].pending_warning();
    state.read_subcall_warning(owner, run, 17, latest).unwrap();
    let call = &mut state.subcalls.calls[0];
    assert_eq!(call.warning, SubcallWarning::Log);
    assert!(call.update_warning(true, false));
    assert_ne!(call.pending_warning(), 0);
    assert!(call.update_warning(false, false));
    assert_eq!(
        call.pending_warning(),
        0,
        "clearing a wait must not replay a seen log"
    );
    state.subcalls.remove_session(owner);
    assert!(state.read_subcall_warning(owner, run, 17, latest).is_err());
}

#[test]
fn companion_stall_uses_the_existing_alert_edge_and_never_replays_it() {
    let daemon = Embedded::new();
    let hints = Arc::new(Mutex::new(Vec::new()));
    let read = hints.clone();
    let mut state = ready_workspace(
        &daemon,
        1,
        Arc::new(move |event| match event {
            Event::Snapshot(s) => read.lock().unwrap().extend(s.companion.event),
            Event::Notification { .. } => panic!("unexpected system notification"),
            _ => (),
        }),
    );
    let owner = state.sessions[0].uuid;
    state.sessions[0].core_id = Some(7);
    state.inventory.known = true;
    state.app_active = true;
    state.system.set_visible(true, Instant::now());
    state.command(1, Action::SetCompanion(Some(CompanionSettings::default())));
    state.subcalls.calls.push(Call::new(
        42,
        owner,
        Fingerprint {
            pid: -1,
            started_at: 1,
        },
        Details {
            agent: AgentKind::Codex,
            model: None,
            effort: None,
            cwd: None,
            output: None,
        },
        Tracking::new(0, None, Vec::new()),
        Instant::now(),
    ));
    for wait in [true, true, false, true] {
        state.subcalls.calls[0].update_warning(wait, false);
        state.notify_subcall_alerts();
        state.push_snapshot();
    }
    assert_eq!(*hints.lock().unwrap(), [CompanionEvent::Stalled(owner, 42)]);
}

#[test]
fn background_subcall_alerts_are_private_and_once_per_call_and_category() {
    let daemon = Embedded::new();
    let notices = Arc::new(Mutex::new(Vec::new()));
    let captured = notices.clone();
    let mut state = ready_workspace(
        &daemon,
        1,
        Arc::new(move |event| {
            if let Event::Notification {
                uuid,
                run_us,
                note,
                subcall: Some(id),
            } = event
            {
                captured.lock().unwrap().push((
                    uuid,
                    run_us,
                    id,
                    note.title.clone(),
                    note.body.clone(),
                ));
            }
        }),
    );
    let owner = state.sessions[0].uuid;
    let run = state.sessions[0].run_us();
    state.sessions[0].core_id = Some(7);
    state.sessions[0].row.title = Some("private title".into());
    state.inventory.known = true;
    let add = |state: &mut State, id: u64| {
        state.subcalls.calls.push(Call::new(
            id,
            owner,
            Fingerprint {
                pid: -(id as i32),
                started_at: 1,
            },
            Details {
                agent: AgentKind::Codex,
                model: Some("private model".into()),
                effort: None,
                cwd: Some("/private/path".into()),
                output: None,
            },
            Tracking::new(0, None, Vec::new()),
            Instant::now(),
        ))
    };
    let dir = temp();
    let warn = |state: &mut State, warning: SubcallWarning| {
        let c = state.subcalls.calls.last_mut().unwrap();
        if warning == SubcallWarning::Log {
            let path = dir.path().join(format!("{}.log", c.id));
            fs::write(&path, format!("usage limit secret prompt {}\n", c.id)).unwrap();
            let meta = path.metadata().unwrap();
            c.stderr = Some(OutputFile {
                path,
                device: meta.dev(),
                inode: meta.ino(),
                len: meta.len(),
            });
        }
        if matches!(warning, SubcallWarning::NoFinalOutput) {
            c.details.output = Some(dir.path().join("missing"));
        }
        c.update_warning(
            matches!(warning, SubcallWarning::WaitingStdin),
            matches!(warning, SubcallWarning::NoFinalOutput),
        );
        state.notify_subcall_alerts();
    };
    add(&mut state, 1);
    warn(&mut state, SubcallWarning::Log);
    state.command(1, Action::SetSubcallAlerts(true));
    state.notify_subcall_alerts();
    state.app_active = true;
    warn(&mut state, SubcallWarning::WaitingStdin);
    state.app_active = false;
    state.notify_subcall_alerts();
    assert!(notices.lock().unwrap().is_empty());

    add(&mut state, 2);
    warn(&mut state, SubcallWarning::WaitingStdin);
    warn(&mut state, SubcallWarning::None);
    warn(&mut state, SubcallWarning::WaitingStdin);
    warn(&mut state, SubcallWarning::Log);
    warn(&mut state, SubcallWarning::Log);
    add(&mut state, 3);
    warn(&mut state, SubcallWarning::Log);
    assert_eq!(
        &*notices.lock().unwrap(),
        &[
            (
                owner,
                run,
                2,
                "子调用提醒".into(),
                "codex · 可能在等待标准输入".into()
            ),
            (
                owner,
                run,
                2,
                "子调用提醒".into(),
                "codex · 日志中有告警".into()
            ),
            (
                owner,
                run,
                3,
                "子调用提醒".into(),
                "codex · 日志中有告警".into()
            ),
        ]
    );
    assert!(!state.sessions[0].row.unread);
    state.sessions[0].replaying = true;
    add(&mut state, 4);
    warn(&mut state, SubcallWarning::Log);
    state.sessions[0].replaying = false;
    state.notify_subcall_alerts();
    state.inventory.known = false;
    warn(&mut state, SubcallWarning::WaitingStdin);
    state.inventory.known = true;
    state.notify_subcall_alerts();
    state.command(2, Action::SetSubcallAlerts(false));
    warn(&mut state, SubcallWarning::NoFinalOutput);
    assert_eq!(notices.lock().unwrap().len(), 3);

    // The observer keeps calls across scans. A late warning from the old
    // invocation must not be attributed to a new dispatch of the same UUID.
    add(&mut state, 5);
    state.notify_subcall_alerts();
    state.sessions[0].row.dispatched_at = Some(run + 1);
    state.command(3, Action::SetSubcallAlerts(true));
    warn(&mut state, SubcallWarning::WaitingStdin);
    assert_eq!(notices.lock().unwrap().len(), 3);
    add(&mut state, 6);
    warn(&mut state, SubcallWarning::WaitingStdin);
    let notices = notices.lock().unwrap();
    assert_eq!(notices.len(), 4);
    assert_eq!((notices[3].1, notices[3].2), (run + 1, 6));
    drop(notices);
    // The card and drawer follow the same dispatch as system notifications.
    let current = state.subcalls.snapshots(Instant::now(), &state.sessions);
    assert_eq!(current.iter().map(|call| call.id).collect::<Vec<_>>(), [6]);
    state.app_active = true;
    state.set_reading_window(true, Instant::now());
    let stale = state
        .subcalls
        .calls
        .iter()
        .find(|c| c.id == 5)
        .unwrap()
        .pending_warning();
    assert!(
        state
            .read_subcall_warning(owner, run + 1, 5, stale)
            .is_err()
    );
    state
        .read_subcall_warning(owner, run + 1, 6, current[0].pending_warning)
        .unwrap();
}

#[test]
fn automatic_details_require_a_sampled_file_not_a_declared_path() {
    let tmp = temp();
    let dir = tmp.path();
    script(dir, "codex", FAKE);
    fs::write(dir.join("keep"), b"").unwrap();
    let group = Group::shell(
        dir,
        r#"
        KEEP=keep READY=null.pid ./codex exec --ephemeral -o /dev/null task &
        KEEP=keep READY=file.pid ./codex exec --ephemeral -o output task &
        wait
    "#,
    );
    let null = ready(dir, "null.pid");
    let file = ready(dir, "file.pid");
    let mut observer = Observer::default();
    let roots = HashMap::from([(uuid(), Some(group.root()))]);
    let now = Instant::now();
    let wall = model::now().unwrap();
    assert!(observer.scan(&roots, now, wall));
    let rows = observer.snapshots(now, &[]);
    assert_eq!(rows.len(), 2);
    for row in &rows {
        // Keep paths for manual following, including not-yet-created targets.
        assert!(row.result_path.is_some());
        assert!(!row.timeline_candidate);
        assert_eq!(row.automatic_log, None);
    }

    fs::write(dir.join("output"), b"").unwrap();
    let later = now + SCAN_INTERVAL;
    observer.scan(&roots, later, wall + 1000);
    let rows = observer.snapshots(later, &[]);
    let stream = |pid| rows.iter().find(|c| c.pid == pid).unwrap().automatic_log;
    assert_eq!(stream(null), None);
    assert_eq!(stream(file), Some(SubcallStream::Result));
}

#[test]
fn alerts_evaluate_the_real_log_and_final_output_even_after_a_retry() {
    let daemon = Embedded::new();
    let observed = Arc::new(Mutex::new(Vec::new()));
    let sink = observed.clone();
    let mut state = ready_workspace(
        &daemon,
        1,
        Arc::new(move |event| {
            if let Event::Notification {
                note,
                subcall: Some(id),
                ..
            } = event
            {
                sink.lock().unwrap().push((id, note.body.clone()));
            }
        }),
    );
    let owner = state.sessions[0].uuid;
    state.sessions[0].core_id = Some(1);
    state.inventory.known = true;
    state.command(1, Action::SetSubcallAlerts(true));
    let tmp = temp();
    let dir = tmp.path();
    for (id, log, confirmed) in [(1, true, true), (2, false, true), (3, false, false)] {
        let marker = dir.join("ready");
        let group = Group::shell(
            dir,
            if log {
                "exec 2>log; echo 'usage limit: secret' >&2; echo ok > ready; exec /bin/sleep 15"
            } else {
                "echo ok >ready; exec /bin/sleep 15"
            },
        );
        eventually(|| marker.exists());
        let now = Instant::now();
        let mut call = Call::new(
            id,
            owner,
            group.root(),
            Details {
                agent: AgentKind::Codex,
                model: None,
                effort: None,
                cwd: None,
                output: Some(dir.join("empty")),
            },
            Tracking::new(1000, None, Vec::new()),
            now,
        );
        call.sample(now, 1000, Duration::from_secs(45), None);
        assert_eq!(call.warning == SubcallWarning::Log, log);
        state.subcalls.calls.push(call);
        state.app_active = true;
        state.notify_subcall_alerts();
        let original = state.subcalls.calls.last().unwrap().pending_warning();
        if log {
            state.set_reading_window(true, now);
            state
                .read_subcall_warning(owner, state.sessions[0].run_us(), id, original)
                .unwrap();
            assert_eq!(state.subcalls.calls.last().unwrap().pending_warning(), 0);
        }
        state.app_active = false;
        fs::remove_file(marker).unwrap();
        drop(group);
        if !log {
            state
                .subcalls
                .refresh(now, 1001, false, |_| Liveness::Unconfirmed);
        }
        state
            .subcalls
            .refresh(now + Duration::from_secs(31), 32_000, false, |_| {
                if confirmed {
                    Liveness::Ended
                } else {
                    Liveness::Unconfirmed
                }
            });
        state.notify_subcall_alerts();
        state.notify_subcall_alerts();
        if log && confirmed {
            let pending = state.subcalls.calls.last().unwrap().pending_warning();
            assert!(
                pending != 0 && pending != original,
                "missing output needs its own review"
            );
        }
        let final_call = state.subcalls.calls.last().unwrap();
        assert_eq!(final_call.log_warning.is_some(), log);
        assert_eq!(
            final_call.warning == SubcallWarning::NoFinalOutput,
            confirmed
        );
    }
    assert_eq!(
        &*observed.lock().unwrap(),
        &[
            (1, "codex · 已结束，没有最终输出".to_string()),
            (2, "codex · 已结束，没有最终输出".to_string()),
        ]
    );
}

#[test]
fn recovered_call_reports_missing_output_only_on_confirmed_exit() {
    let daemon = Embedded::new();
    let observed = Arc::new(Mutex::new(Vec::new()));
    let sink = observed.clone();
    let mut state = ready_workspace(
        &daemon,
        1,
        Arc::new(move |event| {
            if let Event::Notification {
                note,
                subcall: Some(id),
                ..
            } = event
            {
                sink.lock().unwrap().push((id, note.body.clone()));
            }
        }),
    );
    state.app_active = false;
    state.sessions[0].core_id = Some(1);
    state.inventory.known = true;
    state.command(1, Action::SetSubcallAlerts(true));

    let tmp = temp();
    let dir = tmp.path();
    script(dir, "codex", FAKE);
    fs::write(dir.join("keep"), b"").unwrap();
    let root = Group::shell(
        dir,
        "KEEP=keep READY=started ./codex exec -o result task & wait",
    );
    let roots = HashMap::from([(state.sessions[0].uuid, Some(root.root()))]);
    let pid = ready(dir, "started");
    let now = Instant::now();
    let wall = model::now().unwrap();
    assert!(state.subcalls.scan(&roots, now, wall));
    let id = state.subcalls.calls[0].id;
    assert_eq!(state.subcalls.calls[0].process.pid, pid);
    state
        .subcalls
        .refresh(now, wall, false, |_| Liveness::Unconfirmed);
    let later = now + Duration::from_secs(31);
    assert!(
        state
            .subcalls
            .refresh(later, wall + 31000, true, |_| Liveness::Unconfirmed)
    );
    assert!(state.subcalls.calls[0].ended.is_some());
    assert_ne!(
        state.subcalls.calls[0].warning,
        SubcallWarning::NoFinalOutput
    );
    state.notify_subcall_alerts();
    assert!(observed.lock().unwrap().is_empty());

    state.subcalls.scan(&roots, later, wall + 31000);
    assert_eq!(state.subcalls.calls.len(), 1);
    assert_eq!(state.subcalls.calls[0].id, id);
    assert!(state.subcalls.calls[0].ended.is_none());
    state.notify_subcall_alerts();
    assert!(observed.lock().unwrap().is_empty());

    fs::remove_file(dir.join("keep")).unwrap();
    eventually(|| start_time(pid).unwrap().is_none());
    state
        .subcalls
        .refresh(later + SCAN_INTERVAL, wall + 32000, false, |process| {
            process.liveness(start_time(process.pid))
        });
    state.notify_subcall_alerts();
    state.notify_subcall_alerts();
    assert_eq!(
        &*observed.lock().unwrap(),
        &[(id, "codex · 已结束，没有最终输出".to_string())]
    );
}

#[test]
fn ready_workspace_has_zero_periodic_scans_with_fifteen_sessions() {
    let daemon = Embedded::new();
    let mut state = ready_workspace(&daemon, 15, Arc::new(|_| {}));
    let start = Instant::now();
    state.subcalls.reconciled();
    state.tick_subcalls(start, None);
    assert_eq!(state.subcalls.scans, 1, "mandatory startup scan");
    state.subcalls.scans = 0;
    for i in 0..60 {
        let now = start + SCAN_INTERVAL * i;
        assert_eq!(state.subcall_deadline(now), None);
        state.tick_subcalls(now, None);
    }
    assert_eq!(state.subcalls.scans, 0);
    let report = |state, kind| io::StatusChange {
        status: ProgramStatus {
            state,
            kind,
            progress: -1,
            app: "codex".into(),
            message: String::new(),
        },
        at: start + SCAN_INTERVAL,
        has_user_input: false,
    };
    state
        .apply_statuses(
            0,
            &Summary {
                status_changes: vec![report(1, 0)],
                ..Summary::default()
            },
        )
        .unwrap();
    state.tick_subcalls(start + SCAN_INTERVAL, None);
    assert_eq!(state.subcalls.scans, 1);
    assert_eq!(
        state.subcall_deadline(start + SCAN_INTERVAL),
        Some(start + SCAN_INTERVAL * 2)
    );
    state
        .apply_statuses(
            0,
            &Summary {
                status_changes: vec![report(2, 0)],
                ..Summary::default()
            },
        )
        .unwrap();
    state.tick_subcalls(start + SCAN_INTERVAL, None);
    assert_eq!(state.subcalls.scans, 2);
    assert_eq!(state.subcall_deadline(start + SCAN_INTERVAL), None);
    // A short round's Running and Ready may be delivered in the same summary.
    state
        .apply_statuses(
            0,
            &Summary {
                status_changes: vec![report(1, 0), report(2, 0)],
                ..Summary::default()
            },
        )
        .unwrap();
    state.tick_subcalls(start + SCAN_INTERVAL, None);
    assert_eq!(state.subcalls.scans, 3);
    assert_eq!(state.subcall_deadline(start + SCAN_INTERVAL), None);
}

#[test]
#[ignore = "samples the local Darwin process table with optional idle process fixtures"]
fn scan_latency() {
    let temp = temp();
    let dir = temp.path();
    let keep = dir.join("keep");
    fs::write(&keep, b"").unwrap();
    script(dir, "codex", FAKE);

    let mut children = Vec::new();
    let mut roots = HashMap::new();
    for n in 0..6 {
        let root = if n < 3 {
            Group::shell(
                dir,
                &format!(
                    "KEEP=keep READY={n}.pid ./codex exec -m gpt-sol -o {n}.result > {n}.log 2>&1 & wait"
                ),
            )
        } else {
            Group::shell(dir, "exec /bin/sleep 60")
        };
        roots.insert(uuid(), Some(root.root()));
        children.push(root);
    }
    for n in 0..3 {
        ready(dir, &format!("{n}.pid"));
    }
    let ambient = ProcessTable::read().unwrap().listed;
    if std::env::var_os("ANYONE_SCAN_BENCH_1000").is_some() {
        for _ in ambient..1000 {
            children.push(Group(
                Command::new("/bin/sleep")
                    .arg("60")
                    .env_clear()
                    .process_group(0)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                    .unwrap(),
            ));
        }
    }
    let processes_before = ProcessTable::read().unwrap().listed;
    let mut observer = Observer::default();
    let measure = |observer: &mut Observer| {
        let wall = model::now().unwrap();
        let started = Instant::now();
        observer.scan(&roots, started, wall);
        started.elapsed().as_micros()
    };
    for _ in 0..8 {
        measure(&mut observer);
    }
    assert_eq!(observer.calls.len(), 3);
    let mut times = Vec::new();
    for i in 0..101 {
        // Clear only tracking state periodically to sample discovery too.
        if i % 10 == 0 {
            observer = Observer::default();
        }
        times.push(measure(&mut observer));
        assert_eq!(observer.calls.len(), 3);
        std::thread::sleep(Duration::from_millis(5));
    }
    times.sort_unstable();
    let processes_after = ProcessTable::read().unwrap().listed;
    eprintln!(
        "scan latency: {processes_before}–{processes_after} PIDs ({ambient} ambient), 6 roots, 3 calls, n={}, P50={} us, P95={} us, max={} us",
        times.len(),
        times[50],
        times[95],
        times[100]
    );
}

#[test]
fn uncertain_pids_retry_without_full_scans_and_end_at_last_confirmation() {
    let now = Instant::now();
    let process = Fingerprint {
        pid: -1,
        started_at: 1_000_000,
    };
    let candidate = || Candidate {
        agy: None,
        rollout: None,
        details: Details {
            agent: AgentKind::Codex,
            model: None,
            effort: None,
            cwd: None,
            output: None,
        },
        stdout: None,
    };
    let session = uuid();
    let mut observer = Observer::default();
    assert!(observer.insert(session, process, candidate(), Vec::new(), now, 1000));
    assert!(observer.insert(
        session,
        Fingerprint { pid: -2, ..process },
        candidate(),
        Vec::new(),
        now,
        1000
    ));

    let failed = || Err(std::io::ErrorKind::PermissionDenied.into());
    assert!(observer.refresh(now, 2000, false, |current| {
        if current == process {
            current.liveness(failed())
        } else {
            current.liveness(Ok(Some(process.started_at + 1)))
        }
    }));
    assert_eq!(observer.calls[1].ended, Some((now, 2000)));
    assert_eq!(observer.calls[0].ended, None);
    assert!(observer.scan_deadline(false, now).is_none());

    for (at, next) in [(1, 3), (3, 7), (7, 15), (15, 23), (23, 30)] {
        let due = now + Duration::from_secs(at);
        assert_eq!(observer.retry_deadline(), Some(due));
        assert!(
            !observer.refresh(due - Duration::from_millis(1), 2000, true, |_| {
                panic!("must wait for retry deadline")
            })
        );
        assert!(!observer.refresh(due, 2000, true, |current| current.liveness(failed())));
        assert_eq!(
            observer.retry_deadline(),
            Some(now + Duration::from_secs(next))
        );
        assert!(observer.scan_deadline(false, due).is_none());
    }
    let cutoff = now + Duration::from_secs(30);
    assert!(observer.refresh(cutoff, 32_000, true, |current| current.liveness(failed())));
    assert_eq!(observer.calls[0].ended, Some((cutoff, 1000)));
    assert_eq!(observer.retry_deadline(), None);
    assert_eq!(observer.scans, 0);
}

#[test]
fn exiting_process_checks_the_end_of_an_oversize_log() {
    let temp = temp();
    let dir = temp.path();
    script(
        dir,
        "codex",
        r#"#!/bin/sh
printf '%s\n' "$$" > ready
until [ -e finish ]; do /bin/sleep .01; done
/usr/bin/head -c 307200 /dev/zero | /usr/bin/tr '\000' x >&2
printf '\n%s\n' "ERROR: You've hit your usage limit." >&2
"#,
    );
    let root = Group::shell(
        dir,
        r#"
        ./codex exec -o result >stdout 2>stderr &
        wait
        while [ ! -e release ]; do /bin/sleep .05; done
    "#,
    );
    let pid = ready(dir, "ready");
    let roots = HashMap::from([(uuid(), Some(root.root()))]);
    let mut observer = Observer::default();
    assert!(observer.scan(&roots, Instant::now(), model::now().unwrap()));
    assert_eq!(observer.calls[0].warning, SubcallWarning::None);
    fs::write(dir.join("finish"), b"").unwrap();
    eventually(|| start_time(pid).unwrap().is_none());
    assert!(fs::metadata(dir.join("stderr")).unwrap().len() > 300 * 1024);

    assert!(observer.scan(&roots, Instant::now(), model::now().unwrap()));
    assert!(observer.calls[0].ended.is_some());
    assert_eq!(observer.calls[0].warning, SubcallWarning::NoFinalOutput);
    assert_eq!(
        observer.calls[0].log_warning,
        Some(("usage limit", "ERROR: You've hit your usage limit.".into()))
    );
}

#[test]
fn closed_stdout_remains_the_result_and_keeps_its_tail() {
    let temp = temp();
    let dir = temp.path().canonicalize().unwrap();
    script(
        &dir,
        "pi",
        r#"#!/bin/sh
printf 'final answer\n'
printf '%s\n' "$$" > ready
until [ -e close ]; do /bin/sleep .01; done
exec 1>&-
# Create the marker in a child so the shell never reopens its stdout.
/usr/bin/touch closed
until [ -e finish ]; do /bin/sleep .01; done
"#,
    );
    let root = Group::shell(
        &dir,
        r#"
        ./pi -p >result &
        wait
        while [ ! -e release ]; do /bin/sleep .05; done
    "#,
    );
    let pid = ready(&dir, "ready");
    let roots = HashMap::from([(uuid(), Some(root.root()))]);
    let mut observer = Observer::default();
    let now = Instant::now();
    let wall = model::now().unwrap();
    assert!(observer.scan(&roots, now, wall));
    assert_eq!(
        observer.calls[0].path(SubcallStream::Result),
        Some(dir.join("result").as_path())
    );
    let original = observer.calls[0].stdout.as_ref().unwrap().clone();

    observer
        .follow(Some((observer.calls[0].id, SubcallStream::Result)), now)
        .unwrap();
    let updates = Arc::new(Mutex::new(Vec::new()));
    let sink = updates.clone();
    let capture = move |event: Event<'_>| {
        if let Event::SubcallLog(log) = event {
            sink.lock().unwrap().push((log.reset, log.text.to_owned()));
        }
    };
    observer.tick_follow(now, &capture);
    fs::write(dir.join("close"), b"").unwrap();
    eventually(|| dir.join("closed").exists());
    assert!(Descriptors::read(pid, None).stdout.is_none());
    observer.scan(&roots, now + SCAN_INTERVAL, wall + 1000);
    observer.tick_follow(now + SCAN_INTERVAL, &capture);
    assert_eq!(
        observer.calls[0].stdout.as_ref().unwrap().inode,
        original.inode
    );
    assert_eq!(
        updates.lock().unwrap().as_slice(),
        [(true, "final answer\n".into())]
    );

    fs::write(dir.join("finish"), b"").unwrap();
    eventually(|| start_time(pid).unwrap().is_none());
    observer.scan(&roots, now + SCAN_INTERVAL * 2, wall + 2000);
    assert!(observer.calls[0].ended.is_some());
    assert_eq!(observer.calls[0].warning, SubcallWarning::None);
}

#[test]
fn replaced_descriptor_logs_are_never_read_after_the_fds_close() {
    let temp = temp();
    let dir = temp.path().canonicalize().unwrap();
    script(
        &dir,
        "pi",
        r#"#!/bin/sh
printf 'original result\n'
printf 'original stderr\n' >&2
printf '%s\n' "$$" > ready
until [ -e close ]; do /bin/sleep .01; done
exec 1>&- 2>&-
/usr/bin/touch closed
until [ -e finish ]; do /bin/sleep .01; done
"#,
    );
    let root = Group::shell(
        &dir,
        r#"
        ./pi -p >result 2>stderr &
        wait
        while [ ! -e release ]; do /bin/sleep .05; done
    "#,
    );
    let pid = ready(&dir, "ready");
    let roots = HashMap::from([(uuid(), Some(root.root()))]);
    let started = Instant::now();
    let wall = model::now().unwrap();
    let mut observer = Observer::default();
    assert!(observer.scan(&roots, started, wall));
    let id = observer.calls[0].id;

    let updates = Arc::new(Mutex::new(Vec::new()));
    let sink = updates.clone();
    let capture = move |event: Event<'_>| {
        if let Event::SubcallLog(log) = event {
            sink.lock().unwrap().push((
                log.id,
                log.stream,
                log.reset,
                log.text.to_owned(),
                log.stop_reason,
            ));
        }
    };
    observer
        .follow(Some((id, SubcallStream::Result)), started)
        .unwrap();
    observer.tick_follow(started, &capture);
    append(&dir.join("result"), b"appended\n");
    observer.tick_follow(started + SCAN_INTERVAL, &capture);
    fs::write(dir.join("result"), b"truncated\n").unwrap();
    observer.tick_follow(started + SCAN_INTERVAL * 2, &capture);
    assert_eq!(
        updates.lock().unwrap().as_slice(),
        [
            (
                id,
                SubcallStream::Result,
                true,
                "original result\n".into(),
                SubcallLogStopReason::Following
            ),
            (
                id,
                SubcallStream::Result,
                false,
                "appended\n".into(),
                SubcallLogStopReason::Following
            ),
            (
                id,
                SubcallStream::Result,
                true,
                "truncated\n".into(),
                SubcallLogStopReason::Following
            ),
        ]
    );
    updates.lock().unwrap().clear();

    fs::write(dir.join("close"), b"").unwrap();
    eventually(|| dir.join("closed").exists());
    let current = Descriptors::read(pid, None);
    assert!(current.stdout.is_none() && current.stderr.is_none());
    for path in ["result", "stderr"] {
        let replacement = dir.join("incoming");
        fs::write(&replacement, b"ERROR: usage limit from another call\n").unwrap();
        fs::rename(&replacement, dir.join(path)).unwrap();
    }

    let now = started + SCAN_INTERVAL * 3;
    observer.scan(&roots, now, wall + 3000);
    observer.tick_follow(now, &capture);
    assert!(observer.following.is_none());
    let stopped = |stream| {
        (
            id,
            stream,
            false,
            String::new(),
            SubcallLogStopReason::FileReplaced,
        )
    };
    let later = now + SCAN_INTERVAL;
    observer.tick_follow(later, &capture);
    assert_eq!(
        updates.lock().unwrap().as_slice(),
        [stopped(SubcallStream::Result)]
    );

    for stream in [
        SubcallStream::Stdout,
        SubcallStream::Stderr,
        SubcallStream::Result,
    ] {
        updates.lock().unwrap().clear();
        observer.follow(Some((id, stream)), later).unwrap();
        observer.tick_follow(later, &capture);
        assert!(
            observer.following.is_none(),
            "{stream:?} must stop on a different vnode"
        );
        observer.tick_follow(later + SCAN_INTERVAL, &capture);
        assert_eq!(updates.lock().unwrap().as_slice(), [stopped(stream)]);
    }

    updates.lock().unwrap().clear();
    observer
        .follow(Some((id, SubcallStream::Stderr)), later)
        .unwrap();
    observer.follow(None, later).unwrap();
    observer.tick_follow(later, &capture);
    assert!(updates.lock().unwrap().is_empty());
    assert_eq!(observer.calls[0].warning, SubcallWarning::None);
    assert!(!observer.calls[0].no_final_output());

    fs::write(dir.join("finish"), b"").unwrap();
    eventually(|| start_time(pid).unwrap().is_none());
    observer.scan(&roots, later, wall + 4000);
    assert!(observer.calls[0].ended.is_some());
    assert_eq!(observer.calls[0].warning, SubcallWarning::None);
}

#[test]
fn linked_inner_call_survives_launchd_adoption_without_a_duplicate() {
    let temp = temp();
    let dir = temp.path();
    native_codex(dir);
    script(
        dir,
        "claude",
        r#"#!/bin/sh
./launcher &
printf '%s\n' "$$" > outer.pid
wait
while [ ! -e finish-outer ]; do /bin/sleep .025; done
"#,
    );
    script(
        dir,
        "launcher",
        r#"#!/bin/sh
./codex exec -m gpt-inner &
until [ -e release-inner ]; do /bin/sleep .025; done
"#,
    );
    fs::write(dir.join("orphan.keep"), b"").unwrap();
    let session = uuid();
    let root = Group::shell(
        dir,
        &format!(
            "export ANYONE_SESSION_ID={}; ./claude --bare -p 'fixture prompt' & wait",
            model::uuid_text(&session)
        ),
    );
    let roots = HashMap::from([(session, Some(root.root()))]);
    let outer = ready(dir, "outer.pid");
    let inner = ready(dir, "orphan.pid");
    let inner_process = fingerprint(inner);
    let mut observer = Observer::default();
    let mut args = InvocationArgs::new().unwrap();

    // Earlier argv of the same outer PID was nonmatching. The inner call
    // was therefore visible before the outer one-shot mode was observed.
    assert!(observer.discover(
        &ProcessTable::read().unwrap(),
        &roots,
        |pid, source| if pid == outer {
            Ok(None)
        } else {
            args.read(pid, source)
        },
        Instant::now(),
        model::now().unwrap(),
    ));
    assert_eq!(observer.calls.len(), 1);
    assert_eq!(observer.calls[0].process, inner_process);

    assert!(observer.scan(&roots, Instant::now(), model::now().unwrap()));
    assert_eq!(observer.calls.len(), 2);
    let parent = observer.calls[1].id;
    let child = observer.calls[0].id;
    assert_eq!(observer.calls[1].process.pid, outer);
    assert_eq!(observer.calls[1].details.agent, AgentKind::Claude);
    assert_eq!(observer.calls[0].parent_id, Some(parent));

    fs::write(dir.join("release-inner"), b"").unwrap();
    eventually(|| Process::read(inner).is_some_and(|p| p.parent == 1 && p.orphan_candidate));
    // A second discovery through the inherited marker must not duplicate it.
    assert!(matches!(
        args.read(inner, Source::Orphan(&HashSet::from([session]))),
        Ok(Some((owner, _))) if owner == session
    ));
    observer.scan(&roots, Instant::now(), model::now().unwrap());
    assert_eq!(observer.calls.len(), 2);
    assert_eq!(observer.calls[0].id, child);
    assert_eq!(observer.calls[0].parent_id, Some(parent));
    assert!(observer.calls[0].ended.is_none());
    assert!(observer.overflow().is_empty());

    // A fresh observer cannot reconstruct the missing edge from the marker.
    let mut reconnected = Observer::default();
    reconnected.scan(&roots, Instant::now(), model::now().unwrap());
    assert_eq!(reconnected.calls.len(), 2);
    assert!(reconnected.calls.iter().all(|c| c.parent_id.is_none()));
    assert!(reconnected.calls.iter().any(|c| c.process == inner_process));

    fs::write(dir.join("finish-outer"), b"").unwrap();
    eventually(|| start_time(outer).unwrap().is_none());
    let ended = Instant::now();
    observer.scan(&roots, ended, model::now().unwrap());
    let retained = observer.snapshots(ended, &[]);
    assert_eq!(retained.len(), 2);
    assert_eq!(retained[0].parent_id, Some(parent));
    assert_ne!(retained[1].ended_at_ms, 0);
    assert!(observer.prune(ended + observer.retention.ended));
    let remaining = observer.snapshots(ended, &[]);
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].id, child);
    assert!(remaining[0].parent_id.is_none());

    fs::remove_file(dir.join("orphan.keep")).unwrap();
    eventually(|| start_time(inner).unwrap().is_none());
    observer.scan(&roots, Instant::now(), model::now().unwrap());
    assert!(observer.calls[0].ended.is_some());
}

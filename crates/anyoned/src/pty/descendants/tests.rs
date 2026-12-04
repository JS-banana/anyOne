use super::*;

fn process(pid: pid_t, ppid: pid_t, pgid: pid_t, start: u64) -> Process {
    Process {
        identity: Identity {
            pid,
            started_at: (start, 0),
        },
        pgid,
        ppid,
        flags: 0,
    }
}

#[test]
fn reaped_root_does_not_signal_a_reused_leaderless_group() {
    let mut root = Group::default();
    root.members.insert(process(31, 1, 30, 1).identity);
    root.members.insert(process(32, 1, 30, 1).identity);
    // The old leader has been reaped. A new group with the same number is
    // alive, but its leader has also exited. Neither old member matches.
    let status = root.with_group(
        30,
        libc::SIGHUP,
        false,
        |pid| Ok((pid == 31).then(|| process(31, 1, 30, 2))),
        |pgid, signal| {
            assert_eq!((pgid, signal), (30, 0));
            GroupStatus::Present
        },
    );
    assert_eq!(status, GroupStatus::Unverified);
}

#[test]
fn query_and_delivery_failures_allow_retry_without_duplicate_delivery() {
    let mut group = Group::default();
    let member = process(31, 1, 30, 1);
    group.members.insert(member.identity);
    let signal = libc::SIGTERM;
    assert_eq!(
        group.with_group(
            30,
            signal,
            false,
            |_| Err(io::ErrorKind::PermissionDenied.into()),
            |_, sig| {
                assert_eq!(sig, 0);
                GroupStatus::Present
            }
        ),
        GroupStatus::QueryFailed
    );
    assert_eq!(
        group.with_group(
            30,
            signal,
            false,
            |_| Ok(Some(member)),
            |_, sig| {
                assert_eq!(sig, signal);
                GroupStatus::DeliveryFailed
            }
        ),
        GroupStatus::DeliveryFailed
    );
    assert_eq!(
        group.with_group(
            30,
            signal,
            false,
            |_| Ok(Some(member)),
            |_, sig| {
                assert_eq!(sig, signal);
                GroupStatus::Present
            }
        ),
        GroupStatus::Present
    );
    assert_eq!(
        group.with_group(
            30,
            signal,
            false,
            |_| panic!("already delivered"),
            |_, _| { panic!("already delivered") }
        ),
        GroupStatus::Present
    );
    assert_eq!(
        group.with_group(30, 0, false, |_| Ok(None), |_, _| GroupStatus::Gone),
        GroupStatus::Gone
    );
}

#[test]
fn failed_existence_probe_does_not_clear_a_group_with_missing_members() {
    let mut group = Group::default();
    group.members.insert(process(31, 1, 30, 1).identity);
    let status = group.with_group(
        30,
        libc::SIGKILL,
        false,
        |_| Ok(None),
        |_, signal| {
            assert_eq!(signal, 0);
            GroupStatus::QueryFailed
        },
    );
    assert_eq!(status, GroupStatus::QueryFailed);
    assert!(!status.done());
}

#[test]
fn traced_process_and_its_subtree_are_not_admitted() {
    let root = process(30, 1, 30, 1);
    let mut tracee = process(31, 30, 31, 2);
    tracee.flags = PROC_FLAG_TRACED;
    let unrelated = process(32, 31, 31, 3);
    let sibling = process(33, 30, 33, 4);
    let snapshot = [root, tracee, unrelated, sibling]
        .into_iter()
        .map(|p| (p.identity.pid, p))
        .collect();
    let mut descendants = Descendants::default();
    let live = descendants.walk(Some(30), &snapshot, |_| true);
    descendants.update_groups(30, &live);
    assert_eq!(live.keys().copied().collect::<Vec<_>>(), vec![33]);
    assert_eq!(
        descendants.groups.keys().copied().collect::<Vec<_>>(),
        vec![33]
    );
}

#[test]
fn reused_pid_is_only_admitted_under_a_verified_parent() {
    let root = process(30, 1, 30, 1);
    let old = process(31, 30, 31, 2);
    let foreign = process(31, 99, 31, 3);
    let replacement = process(31, 30, 31, 3);
    let mut descendants = Descendants::default();
    for (child, expected) in [(old, true), (foreign, false), (replacement, true)] {
        let snapshot = [(30, root), (31, child)].into_iter().collect();
        let live = descendants.walk(Some(30), &snapshot, |parent| parent == root.identity);
        descendants.update_groups(30, &live);
        assert_eq!(live.contains_key(&31), expected);
    }
    assert_eq!(
        descendants.groups[&31].members,
        [replacement.identity].into_iter().collect()
    );
}

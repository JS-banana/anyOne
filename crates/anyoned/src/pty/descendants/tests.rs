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
    let live = descendants.walk(Some(30), &snapshot, |pid| snapshot.get(&pid).copied());
    assert_eq!(live.keys().copied().collect::<Vec<_>>(), vec![33]);
    descendants.update_groups(30, live.into_values());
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
        let live = descendants.walk(Some(30), &snapshot, |pid| snapshot.get(&pid).copied());
        assert_eq!(live.contains_key(&31), expected);
        descendants.update_groups(30, live.into_values());
    }
    assert_eq!(
        descendants.groups[&31].members,
        [replacement.identity].into_iter().collect()
    );
}

#[test]
fn mixed_generation_snapshot_never_targets_the_external_group() {
    let root = process(30, 1, 30, 1);
    // The table read the external child before PID 31 was recycled, then
    // read the replacement (a new child of our root) with the same PID.
    let external = process(32, 31, 32, 3);
    let replacement = process(31, 30, 30, 4);
    let snapshot = [root, external, replacement]
        .into_iter()
        .map(|p| (p.identity.pid, p))
        .collect();
    let mut descendants = Descendants::default();
    let live = descendants.walk(Some(30), &snapshot, |pid| snapshot.get(&pid).copied());
    assert!(live.contains_key(&31));
    assert!(!descendants.records.contains_key(&external.identity));
    descendants.update_groups(30, live.into_values());
    assert!(descendants.groups.is_empty());
}

#[test]
fn snapshot_edge_must_survive_fresh_child_and_parent_reads() {
    let root = process(30, 1, 30, 1);
    let child = process(31, 30, 31, 2);
    let snapshot = [(30, root), (31, child)].into_iter().collect();
    let mut traced = child;
    traced.flags = PROC_FLAG_TRACED;
    for fresh_child in [traced, process(31, 99, 31, 2), process(31, 30, 31, 3)] {
        let mut descendants = Descendants::default();
        let live = descendants.walk(Some(30), &snapshot, |pid| {
            Some(if pid == 30 { root } else { fresh_child })
        });
        assert!(live.is_empty());
    }
    let mut parent_reads = 0;
    let mut descendants = Descendants::default();
    let live = descendants.walk(Some(30), &snapshot, |pid| {
        if pid == 31 {
            Some(child)
        } else {
            parent_reads += 1;
            (parent_reads == 1).then_some(root)
        }
    });
    assert_eq!(parent_reads, 2);
    assert!(live.is_empty());
}

#[test]
fn group_keeps_surviving_member_regardless_of_initial_order() {
    let leader = process(31, 30, 31, 2);
    let member = process(32, 31, 31, 3);
    for initial in [[leader, member], [member, leader]] {
        let mut descendants = Descendants::default();
        descendants.update_groups(30, initial);
        descendants.groups.get_mut(&31).unwrap().sent = libc::SIGHUP;
        descendants.update_groups(30, [member]);
        let group = descendants.groups.get_mut(&31).unwrap();
        assert_eq!(group.sent, libc::SIGHUP);
        let status = group.with_group(
            31,
            libc::SIGTERM,
            false,
            |pid| Ok((pid == 32).then_some(member)),
            |pgid, signal| {
                assert_eq!((pgid, signal), (31, libc::SIGTERM));
                GroupStatus::Present
            },
        );
        assert_eq!(status, GroupStatus::Present);
    }
}

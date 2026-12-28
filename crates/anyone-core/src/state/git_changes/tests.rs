use super::*;

#[test]
fn coalesces_requests_during_work_and_cooldown_and_replies_once() {
    let start = Instant::now();
    let mut jobs = Changes::default();
    let mut collected = 0;
    jobs.request(1, Some(10), start);
    assert_eq!(jobs.begin(start, false), Some(1));
    collected += 1;
    jobs.request(1, Some(11), start);
    jobs.request(1, Some(12), start + Duration::from_secs(1));
    assert_eq!(jobs.begin(start + COOLDOWN, false), None);
    assert_eq!(jobs.finish(1, Ok(None)).1, vec![10]);
    jobs.request(1, None, start + Duration::from_secs(2));
    assert_eq!(jobs.deadline(false), Some(start + COOLDOWN));
    assert_eq!(jobs.begin(start + Duration::from_secs(2), false), None);
    assert_eq!(jobs.begin(start + COOLDOWN, false), Some(1));
    collected += 1;
    assert_eq!(jobs.finish(1, Ok(None)).1, vec![11, 12]);
    assert_eq!(jobs.deadline(false), None);
    assert_eq!(jobs.begin(start + 2 * COOLDOWN, false), None);
    assert_eq!(collected, 2);
}

#[test]
fn shares_two_slots_with_discovery_and_does_not_arm_a_busy_timer() {
    let now = Instant::now();
    let mut jobs = Changes::default();
    for id in 1..=3 {
        jobs.request(id, None, now);
    }
    assert_eq!(jobs.begin(now, true), Some(1));
    assert_eq!(jobs.begin(now, true), None);
    assert_eq!(jobs.deadline(true), None);
    assert_eq!(jobs.begin(now, false), Some(2));
    assert_eq!(jobs.begin(now, false), None);
    assert!(!jobs.has_slot(false));
    jobs.finish(1, Ok(None));
    assert_eq!(jobs.begin(now, false), Some(3));
    assert_eq!(jobs.workers.len(), 2);
}

#[test]
fn only_running_projects_get_periodic_work_and_idle_has_zero_polls() {
    let start = Instant::now();
    let mut jobs = Changes::default();
    let mut collected = 0;
    for second in 0..=120 {
        let now = start + Duration::from_secs(second);
        let running = if second < 65 { &[1, 1][..] } else { &[] };
        jobs.sync_running(running.iter().copied(), now);
        jobs.tick_running(now);
        if let Some(id) = jobs.begin(now, false) {
            assert_eq!(id, 1);
            assert!(matches!(second, 30 | 60));
            collected += 1;
            jobs.finish(id, Ok(None));
        }
        if second >= 65 {
            assert!(jobs.deadline(false).is_none());
        }
    }
    assert_eq!(collected, 2);
}

#[test]
fn only_live_running_boundaries_request_summary_work() {
    for next in [
        Lifecycle::Ready,
        Lifecycle::WaitingInput(WaitingKind::Auth),
        Lifecycle::Error,
    ] {
        assert!(round_ended(Lifecycle::Running, next));
        assert!(!round_ended(Lifecycle::Starting, next));
        assert!(!round_ended(next, next));
    }
    assert!(!round_ended(Lifecycle::Running, Lifecycle::Running));
    assert!(!round_ended(Lifecycle::Running, Lifecycle::Dormant));
}

#[test]
fn changing_checkouts_retires_both_queues_without_resetting_the_cooldown() {
    let mut jobs = Changes::default();
    let now = Instant::now();
    assert!(jobs.select(5, "/repo").is_empty());
    jobs.request(5, Some(101), now);
    assert_eq!(jobs.begin(now, false), Some(5));
    jobs.request(5, Some(102), now);
    assert_eq!(jobs.select(5, "/topic/src"), [102, 101]);
    assert!(matches!(jobs.snapshot(5), ProjectGitSnapshot::Unknown));
    jobs.request(5, Some(103), now);
    assert_eq!(jobs.select(5, "/repo"), [103]);
    jobs.request(5, Some(104), now);
    assert_eq!(jobs.finish(5, Ok(None)), (false, vec![]));
    assert!(matches!(jobs.snapshot(5), ProjectGitSnapshot::Unknown));
    assert_eq!(jobs.begin(now, false), None);
    assert_eq!(jobs.begin(now + COOLDOWN, false), Some(5));
    assert_eq!(jobs.finish(5, Ok(None)), (true, vec![104]));
}

#[test]
fn explicit_lists_and_the_visible_checkout_run_before_background_work() {
    let mut jobs = Changes::default();
    let now = Instant::now();
    jobs.select(3, "/other");
    jobs.request(1, None, now);
    jobs.request(2, Some(42), now);
    jobs.request(3, None, now);
    assert_eq!(jobs.begin(now, false), Some(2));
    assert_eq!(jobs.begin(now, false), Some(3));
    assert_eq!(jobs.begin(now, false), None);
    assert_eq!(jobs.deadline(false), None);
}

#[test]
fn removed_worker_cannot_publish_to_reused_project_id() {
    let now = Instant::now();
    let mut jobs = Changes::default();
    jobs.request(1, Some(10), now);
    assert_eq!(jobs.begin(now, false), Some(1));
    jobs.request(1, Some(11), now);
    assert_eq!(jobs.remove(1).collect::<Vec<_>>(), vec![11, 10]);
    jobs.request(1, Some(12), now);
    assert_eq!(jobs.begin(now, false), None);
    assert_eq!(jobs.finish(1, Ok(None)), (false, vec![]));
    assert!(matches!(jobs.snapshot(1), ProjectGitSnapshot::Unknown));
    assert_eq!(jobs.begin(now, false), Some(1));
    assert_eq!(jobs.finish(1, Ok(None)), (true, vec![12]));
}

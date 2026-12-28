use super::*;

fn report(state: u32, at: Instant) -> io::StatusChange {
    io::StatusChange {
        status: ProgramStatus {
            state,
            kind: 1,
            app: "claude".into(),
            message: "sensitive input".into(),
            progress: -1,
        },
        at,
        has_user_input: true,
    }
}

#[test]
fn live_turns_are_counted_before_coalescing_and_new_requests_preempt_completion() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
    let one = super::reconciliation::insert_missing(&f.home, &f.project, "Ready");
    let two = super::reconciliation::insert_missing(&f.home, &f.project, "Ready");
    let (mut store, _) = store::Store::open_at(&f.home).unwrap();
    let model = store.load().unwrap();
    let last = Arc::new(Mutex::new(CompanionSnapshot::default()));
    let read = Arc::clone(&last);
    let mut state = State::new(
        store,
        model,
        Arc::new(daemon.runtime(Box::new(|_, _| {}))),
        Arc::default(),
        f.home.clone(),
        Arc::new(move |event| match event {
            Event::Snapshot(s) => *read.lock().unwrap() = s.companion,
            Event::Notification { note, .. } => {
                assert_eq!(note.title, "会话提醒");
                assert!(!note.body.contains("sensitive"));
            }
            _ => (),
        }),
    );
    let a = state.index(one).unwrap();
    let b = state.index(two).unwrap();
    state.sessions[a].core_id = Some(1);
    state.sessions[b].core_id = Some(2);
    state.sessions[a].row.title = Some("sensitive title /private/path".into());
    let t = Instant::now();
    state.command(1, Action::SetWindowVisible(true, t));
    state.command(2, Action::SetAppActive(true, t));
    state.command(3, Action::SetCompanion(Some(CompanionSettings::default())));
    let publish = |state: &mut State| {
        state.push_snapshot();
        *last.lock().unwrap()
    };
    let changes = |state: &mut State, index, pairs: &[(u32, u64)]| {
        state
            .apply_statuses(
                index,
                &Summary {
                    status_changes: pairs
                        .iter()
                        .map(|&(code, sec)| report(code, t + Duration::from_secs(sec)))
                        .collect(),
                    ..Default::default()
                },
            )
            .unwrap();
    };
    // Launch noise and replay do not create activity or increment the day.
    let mut startup = vec![report(1, t), report(2, t)];
    for value in &mut startup {
        value.has_user_input = false;
    }
    for (replay_baseline, status_changes) in
        [(false, startup), (true, vec![report(1, t), report(2, t)])]
    {
        state
            .apply_statuses(
                a,
                &Summary {
                    replay_baseline,
                    status_changes,
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(publish(&mut state), CompanionSnapshot::default());
    }
    changes(&mut state, a, &[(1, 1), (2, 2), (2, 3), (1, 4), (0, 124)]);
    let quick = publish(&mut state);
    assert_eq!((quick.today, quick.event), (2, None));
    changes(&mut state, a, &[(1, 125)]);
    assert_eq!(publish(&mut state).event, None);
    changes(&mut state, a, &[(2, 315)]);
    let completed = publish(&mut state);
    assert_eq!(
        (completed.today, completed.event),
        (3, Some(CompanionEvent::Finished(one, 190)))
    );
    assert!(publish(&mut state).event.is_none());
    changes(&mut state, a, &[(1, 316), (2, 500)]);
    changes(&mut state, b, &[(3, 501)]);
    let waiting = publish(&mut state);
    assert_eq!(
        (waiting.today, waiting.event),
        (4, Some(CompanionEvent::Waiting(two)))
    );
    changes(&mut state, b, &[(3, 502)]);
    assert!(publish(&mut state).event.is_none());

    state.command(4, Action::SetAppActive(false, t));
    changes(&mut state, b, &[(1, 503), (3, 504)]);
    assert!(publish(&mut state).event.is_none());
    state.command(5, Action::SetAppActive(true, t));
    assert!(last.lock().unwrap().event.is_none());
    changes(&mut state, b, &[(1, 505), (3, 506)]);
    state.sessions[b].core_id = Some(3);
    assert!(publish(&mut state).event.is_none());
    changes(&mut state, b, &[(1, 507), (3, 508)]);
    state.sessions[b].displaced = true;
    assert!(publish(&mut state).event.is_none());

    state.command(6, Action::SetCompanion(None));
    assert!(state.companion.is_none());
    changes(&mut state, a, &[(1, 509), (2, 709)]);
    assert_eq!(publish(&mut state), CompanionSnapshot::default());
    state.command(7, Action::SetCompanion(Some(CompanionSettings::default())));
    assert_eq!(
        *last.lock().unwrap(),
        CompanionSnapshot {
            today: 4,
            ..Default::default()
        }
    );
}

#[test]
fn local_day_totals_and_recaps_survive_reopening_without_saving_session_data() {
    let home = temp();
    fs::set_permissions(home.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let today = 1_800_000_000_000;
    let yesterday = today - 86_400_000;
    let (mut store, _) = store::Store::open_at(home.path()).unwrap();
    assert_eq!(
        store
            .companion_totals(yesterday, &[yesterday; 2])
            .unwrap()
            .today,
        2
    );
    let day = store
        .companion_totals(today, &[yesterday, today, today])
        .unwrap();
    assert_eq!((day.today, day.yesterday, day.reviewed), (2, 3, false));
    store.mark_companion_recap(day.day).unwrap();
    drop(store);
    let (mut store, _) = store::Store::open_at(home.path()).unwrap();
    let restored = store.companion_totals(today, &[today]).unwrap();
    assert_eq!(
        (restored.today, restored.yesterday, restored.reviewed),
        (3, 3, true)
    );
    let next = store
        .companion_totals(today + 86_400_000, &[today + 86_400_000])
        .unwrap();
    assert_eq!((next.today, next.yesterday, next.reviewed), (1, 3, false));
    let count: i64 = db(home.path())
        .query_row(
            "SELECT COUNT(*) FROM meta WHERE key GLOB 'companion.day.*'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(count, 2);
}

#[test]
fn recap_is_offered_until_the_displayed_day_is_confirmed() {
    let daemon = Embedded::new();
    let home = daemon.home.path();
    let (mut store, _) = store::Store::open_at(home).unwrap();
    let model = store.load().unwrap();
    let wall = model::now().unwrap();
    let previous: i64 = db(home)
        .query_row(
            "SELECT unixepoch('now','localtime','start of day','-12 hours','utc')*1000",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let day = store.companion_totals(wall, &[previous]).unwrap().day;
    let event = Arc::new(Mutex::new(None));
    let latest = Arc::clone(&event);
    let mut state = State::new(
        store,
        model,
        Arc::new(daemon.runtime(Box::new(|_, _| {}))),
        Arc::default(),
        home.to_owned(),
        Arc::new(move |e| {
            if let Event::Snapshot(snapshot) = e {
                *latest.lock().unwrap() = snapshot.companion.event;
            }
        }),
    );
    state.app_active = true;
    let on = CompanionSettings {
        recap: true,
        ..Default::default()
    };
    state.command(1, Action::SetCompanion(Some(on)));
    assert!(event.lock().unwrap().is_none());
    state.command(2, Action::SetWindowVisible(true, Instant::now()));
    state.push_snapshot();
    assert_eq!(*event.lock().unwrap(), Some(CompanionEvent::Recap(day)));
    assert!(!state.store.companion_totals(wall, &[]).unwrap().reviewed);
    state.command(3, Action::RecapShown(day - 1));
    assert_eq!(*event.lock().unwrap(), Some(CompanionEvent::Recap(day)));
    state.command(4, Action::SetCompanion(None));
    state.command(5, Action::SetCompanion(Some(on)));
    assert_eq!(*event.lock().unwrap(), Some(CompanionEvent::Recap(day)));
    state.command(6, Action::RecapShown(day));
    assert!(event.lock().unwrap().is_none());
    state.command(7, Action::SetCompanion(None));
    state.command(8, Action::SetCompanion(Some(on)));
    assert!(state.store.companion_totals(wall, &[]).unwrap().reviewed);
    assert!(event.lock().unwrap().is_none());
}

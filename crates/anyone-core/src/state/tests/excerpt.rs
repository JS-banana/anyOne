use super::*;

// macOS aliases /tmp to /private/tmp. Use the actual directory for
// positive cases. The configured path may not pass through a symlink.
fn real_home(daemon: &Embedded) -> Fixture {
    Fixture::new(&daemon.home.path().canonicalize().unwrap())
}

struct Run {
    uuid: Uuid,
    time: i64,
    core: u64,
    path: PathBuf,
}

impl Run {
    fn launch(client: &mut Client, f: &Fixture, project: i64, answer: &str) -> Self {
        let uuid = client.launch(&f.project, project, 4);
        let id = model::uuid_text(&uuid);
        let directory = f.home.join(".pi/agent/sessions/demo");
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join(format!("date_{id}.jsonl"));
        let records = [
            serde_json::json!({"type":"session","version":3,"id":id,"cwd":f.project}),
            serde_json::json!({"type":"message","id":"q","parentId": null,
                "message":{"role":"user","content":[{"type":"text","text":"Same title"}]}}),
            serde_json::json!({"type":"message","id":"a","parentId":"q",
                "message":{"role":"assistant","stopReason":"stop","content":[{"type":"text","text":answer,
                    "textSignature":"{\"v\":1,\"id\":\"msg_fixture\",\"phase\":\"final_answer\"}"}]}}),
        ];
        let data: String = records.iter().map(|v| format!("{v}\n")).collect();
        fs::write(&path, data).unwrap();
        let (snapshot, ..) =
            client.snapshot(|s| session(s, uuid).is_some_and(|s| s.core_id.is_some()));
        let row = session(&snapshot, uuid).unwrap();
        Self {
            uuid,
            time: row.run_us,
            core: row.core_id.unwrap(),
            path,
        }
    }

    fn select(&self, client: &mut Client) {
        let focus = client.workspace.focus(self.uuid).unwrap();
        client.result(focus).unwrap();
        let show = client.workspace.set_visible(self.uuid, true).unwrap();
        client.result(show).unwrap();
        client.snapshot(|s| {
            s.focused == Some(self.uuid) && session(s, self.uuid).is_some_and(|s| s.can_excerpt)
        });
    }

    fn read(&self, client: &Client) -> u64 {
        client
            .workspace
            .read_excerpt(self.uuid, self.time, self.core)
            .unwrap()
    }
}

type Delivery = (u64, Result<Vec<String>, ExcerptProblem>);

fn open(f: &Fixture) -> (Client, mpsc::Receiver<Delivery>) {
    f.warm();
    let (send, results) = mpsc::channel();
    let mut client = Client::observing(&f.home, Some(f.hydrate(None)), None, move |event| {
        if let Event::Excerpt { request, result } = event {
            assert_eq!(thread::current().name(), Some("anyone-state"));
            let replies =
                result.map(|turns| turns.iter().filter_map(|t| t.reply.clone()).collect());
            let _ = send.send((*request, replies));
        }
    });
    let active = client.workspace.set_app_active(true).unwrap();
    client.result(active).unwrap();
    let window = client.workspace.set_window_visible(true).unwrap();
    client.result(window).unwrap();
    (client, results)
}

fn receive(results: &mpsc::Receiver<Delivery>) -> Delivery {
    results
        .recv_timeout(Duration::from_secs(5))
        .expect("missing excerpt callback")
}

#[test]
fn explicit_request_tracks_its_run_and_revokes_on_permission_loss() {
    let daemon = Embedded::new();
    let f = real_home(&daemon);
    let (mut client, events) = open(&f);
    let project = client.project(&f.project);
    let run = Run::launch(&mut client, &f, project, "private reply");
    run.select(&mut client);
    assert!(events.try_recv().is_err());
    for (time, core) in [(run.time + 1, run.core), (run.time, run.core + 1)] {
        let request = client.workspace.read_excerpt(run.uuid, time, core).unwrap();
        assert_eq!(receive(&events), (request, Err(ExcerptProblem::Changed)));
    }
    let request = run.read(&client);
    assert_eq!(
        receive(&events),
        (request, Ok(vec!["private reply".into()]))
    );
    fs::set_permissions(&run.path, fs::Permissions::from_mode(0o000)).unwrap();
    assert_eq!(receive(&events), (request, Err(ExcerptProblem::Changed)));
    let again = run.read(&client);
    assert_eq!(receive(&events), (again, Err(ExcerptProblem::Denied)));
    fs::set_permissions(&run.path, fs::Permissions::from_mode(0o600)).unwrap();
    let current = run.read(&client);
    assert_eq!(
        receive(&events),
        (current, Ok(vec!["private reply".into()]))
    );
    fs::rename(&run.path, run.path.with_extension("gone")).unwrap();
    assert_eq!(receive(&events), (current, Err(ExcerptProblem::Changed)));
}

#[test]
fn returning_to_the_same_run_cannot_reuse_an_old_request() {
    let daemon = Embedded::new();
    let f = real_home(&daemon);
    let (mut client, events) = open(&f);
    let project = client.project(&f.project);
    let a = Run::launch(&mut client, &f, project, "first");
    a.select(&mut client);
    let first = a.read(&client);
    assert_eq!(receive(&events), (first, Ok(vec!["first".into()])));
    let b = Run::launch(&mut client, &f, project, "second");
    b.select(&mut client);
    assert_eq!(receive(&events), (first, Err(ExcerptProblem::Changed)));
    let invalid = a.read(&client);
    assert_eq!(receive(&events), (invalid, Err(ExcerptProblem::Changed)));
    let second = b.read(&client);
    assert_eq!(receive(&events), (second, Ok(vec!["second".into()])));
    client.workspace.withdraw_excerpt(second);
    a.select(&mut client);
    let last = a.read(&client);
    client.workspace.withdraw_excerpt(first);
    client.workspace.withdraw_excerpt(second);
    assert_eq!(receive(&events), (last, Ok(vec!["first".into()])));
    // Inject a genuine out-of-order result at the state-thread boundary.
    // It has the same run identity but no current request lease.
    client
        .workspace
        .mailbox
        .send(Message::ExcerptReady(
            first,
            vec![ExcerptTurn {
                time_ms: None,
                prompt: "old".into(),
                reply: Some("stale".into()),
            }],
        ))
        .unwrap();
    client
        .workspace
        .mailbox
        .send(Message::ExcerptEnded(first, Some(ExcerptProblem::Changed)))
        .unwrap();
    let inactive = client.workspace.set_app_active(false).unwrap();
    client.result(inactive).unwrap();
    assert_eq!(receive(&events), (last, Err(ExcerptProblem::Changed)));
}

#[test]
fn both_an_append_and_a_longer_rewrite_withdraw_instead_of_publishing() {
    let daemon = Embedded::new();
    let f = real_home(&daemon);
    let (mut client, events) = open(&f);
    let project = client.project(&f.project);
    let run = Run::launch(&mut client, &f, project, "read once");
    run.select(&mut client);
    let token = run.read(&client);
    assert_eq!(receive(&events), (token, Ok(vec!["read once".into()])));
    let mut file = fs::OpenOptions::new().append(true).open(&run.path).unwrap();
    writeln!(
        file,
        r#"{{"type":"model_change","id":"model","parentId":"a"}}"#
    )
    .unwrap();
    assert_eq!(receive(&events), (token, Err(ExcerptProblem::Changed)));
    let token = run.read(&client);
    assert_eq!(receive(&events), (token, Ok(vec!["read once".into()])));
    file.set_len(0).unwrap();
    file.write_all(&vec![b'a'; 16384]).unwrap();
    assert_eq!(receive(&events), (token, Err(ExcerptProblem::Changed)));
}

#[test]
fn foreground_events_withdraw_before_the_ordered_inventory_barrier() {
    let mailbox = Mailbox::default();
    let owner = crate::test_support::uuid();
    let other = crate::test_support::uuid();
    let now = Instant::now();
    for action in [
        Action::Focus(other, now),
        Action::FocusExisting(other, now),
        Action::SetWindowVisible(false, now),
        Action::SetAppActive(false, now),
        Action::SetVisible(owner, false, now),
        Action::CloseSession(owner),
    ] {
        mailbox
            .send(Message::Command(1, Action::ReadExcerpt(owner, 2, 3)))
            .unwrap();
        mailbox
            .send(Message::Command(2, Action::SetVisible(other, false, now)))
            .unwrap();
        assert_eq!(mailbox.excerpt.load(Ordering::Acquire), 1);
        mailbox.send(Message::Command(3, action)).unwrap();
        mailbox.send(Message::ExcerptReady(1, Vec::new())).unwrap();
        // The state thread has not processed any command yet.
        assert_eq!(mailbox.excerpt.load(Ordering::Acquire), 0);
        let mut inbox = mailbox.inbox.lock().unwrap();
        assert!(matches!(inbox.queue[2], Message::WithdrawExcerpt(1, true)));
        inbox.queue.clear();
    }
}

#[test]
fn a_revocation_overtakes_a_body_still_waiting_in_the_inbox() {
    let daemon = Embedded::new();
    let f = real_home(&daemon);
    let (mut client, events) = open(&f);
    let project = client.project(&f.project);
    let run = Run::launch(&mut client, &f, project, "old");
    run.select(&mut client);
    let request = run.read(&client);
    assert_eq!(receive(&events), (request, Ok(vec!["old".into()])));
    let mailbox = &client.workspace.mailbox;
    let mut guard = mailbox.inbox.lock().unwrap();
    guard.queue.push_back(Message::ExcerptReady(
        request,
        vec![ExcerptTurn {
            time_ms: None,
            prompt: "user".into(),
            reply: Some("late".into()),
        }],
    ));
    fs::set_permissions(&run.path, fs::Permissions::from_mode(0o000)).unwrap();
    // While State cannot drain either message the reader must already
    // have expired the visible token, including for an immediate copy.
    eventually(|| !client.workspace.excerpt_is_current(request));
    drop(guard);
    assert_eq!(receive(&events), (request, Err(ExcerptProblem::Changed)));
}

fn agy(f: &Fixture, preexisting: bool) -> PathBuf {
    let root = f.home.join(".gemini/antigravity-cli");
    let id = "d282ce69-1caf-47ef-b96f-a98b849ebc42";
    let database = root.join(format!("conversations/{id}.db"));
    let log = root.join(format!(
        "brain/{id}/.system_generated/logs/transcript.jsonl"
    ));
    fs::create_dir_all(database.parent().unwrap()).unwrap();
    fs::create_dir_all(log.parent().unwrap()).unwrap();
    fs::write(
        f.home.join("source"),
        include_bytes!("../../../tests/fixtures/transcripts/agy.transcript.jsonl"),
    )
    .unwrap();
    if preexisting {
        fs::write(&database, b"old").unwrap();
        fs::copy(f.home.join("source"), &log).unwrap();
    }
    script(
        &f.bin.join("agy"),
        &format!(
            r#"
        db="$HOME/.gemini/antigravity-cli/conversations/{id}.db"
        log="$HOME/.gemini/antigravity-cli/brain/{id}/.system_generated/logs/transcript.jsonl"
        if [ ! -f "$db" ]; then printf 'new' > "$db"; /bin/cat "$HOME/source" > "$log"; fi
        exec 3<> "$db"
        IFS= read -r input
    "#
        ),
    );
    database
}

fn launch_agy(f: &Fixture, client: &mut Client, project: i64, eligible: bool) -> Run {
    let uuid = client.launch(&f.project, project, 3);
    let focus = client.workspace.focus(uuid).unwrap();
    client.result(focus).unwrap();
    let show = client.workspace.set_visible(uuid, true).unwrap();
    client.result(show).unwrap();
    let (snapshot, ..) = client.snapshot(|s| {
        session(s, uuid)
            .is_some_and(|s| s.visible && s.title.as_deref() == Some("Reply with exactly: ok"))
    });
    let row = session(&snapshot, uuid).unwrap();
    let run = Run {
        uuid,
        time: row.run_us,
        core: row.core_id.unwrap(),
        path: PathBuf::new(),
    };
    if eligible && !row.can_excerpt {
        client.snapshot(|s| session(s, uuid).is_some_and(|row| row.can_excerpt));
    } else {
        assert_eq!(row.can_excerpt, eligible);
    }
    run
}

#[test]
fn agy_checks_the_process_vnode_and_the_database_directory() {
    let daemon = Embedded::new();
    let f = real_home(&daemon);
    let database = agy(&f, false);
    let (mut client, events) = open(&f);
    let project = client.project(&f.project);
    let run = launch_agy(&f, &mut client, project, true);
    let token = run.read(&client);
    assert_eq!(receive(&events), (token, Ok(vec!["ok".into()])));
    let parent = database.parent().unwrap();
    fs::set_permissions(parent, fs::Permissions::from_mode(0o000)).unwrap();
    let removed = receive(&events);
    fs::set_permissions(parent, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(removed, (token, Err(ExcerptProblem::Changed)));
    fs::rename(&database, database.with_extension("saved")).unwrap();
    fs::write(&database, b"new").unwrap();
    let token = run.read(&client);
    assert_eq!(receive(&events), (token, Err(ExcerptProblem::Changed)));
}

#[test]
fn two_agy_runs_never_authorize_a_shared_or_old_database() {
    for preexisting in [true, false] {
        let daemon = Embedded::new();
        let f = real_home(&daemon);
        agy(&f, preexisting);
        let (mut client, events) = open(&f);
        let project = client.project(&f.project);
        let first = launch_agy(&f, &mut client, project, !preexisting);
        let other = launch_agy(&f, &mut client, project, false);
        let token = other.read(&client);
        assert_eq!(receive(&events), (token, Err(ExcerptProblem::Unavailable)));
        let focus = client.workspace.focus(first.uuid).unwrap();
        client.result(focus).unwrap();
        let token = first.read(&client);
        assert_eq!(receive(&events), (token, Err(ExcerptProblem::Unavailable)));
    }
}

#[test]
fn withdrawing_permission_above_the_vendor_directory_also_retires_the_body() {
    let daemon = Embedded::new();
    let f = real_home(&daemon);
    let (mut client, events) = open(&f);
    let project = client.project(&f.project);
    let run = Run::launch(&mut client, &f, project, "old");
    run.select(&mut client);
    let request = run.read(&client);
    assert_eq!(receive(&events), (request, Ok(vec!["old".into()])));
    let parent = f.home.join(".pi");
    fs::set_permissions(&parent, fs::Permissions::from_mode(0o000)).unwrap();
    let result = receive(&events);
    fs::set_permissions(&parent, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(result, (request, Err(ExcerptProblem::Changed)));
}

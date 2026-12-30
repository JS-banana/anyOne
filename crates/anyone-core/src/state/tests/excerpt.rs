use super::*;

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
                "message":{"role":"assistant","stopReason":"stop","content":[{"type":"text","text":answer}]}}),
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
    let f = Fixture::new(daemon.home.path());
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
    let f = Fixture::new(daemon.home.path());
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
        .send(Message::ExcerptEnded(first, ExcerptProblem::Changed))
        .unwrap();
    let inactive = client.workspace.set_app_active(false).unwrap();
    client.result(inactive).unwrap();
    assert_eq!(receive(&events), (last, Err(ExcerptProblem::Changed)));
}

#[test]
fn an_append_never_publishes_new_text_and_a_truncation_withdraws() {
    let daemon = Embedded::new();
    let f = Fixture::new(daemon.home.path());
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
    assert!(matches!(
        events.recv_timeout(Duration::from_millis(140)),
        Err(mpsc::RecvTimeoutError::Timeout)
    ));
    file.set_len(0).unwrap();
    assert_eq!(receive(&events), (token, Err(ExcerptProblem::Changed)));
}

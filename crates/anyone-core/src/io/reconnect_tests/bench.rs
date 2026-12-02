use super::*;
use anyoned::ring::CAPACITY;

#[test]
#[ignore = "release hot-attach benchmark through an embedded anyoned"]
fn bench_attach() {
    let daemon = Embedded::new();
    let home = daemon.home.path();
    let fixture = [
        include_bytes!("../../../tests/fixtures/claude4.pty.bin").as_slice(),
        include_bytes!("../../../tests/fixtures/codex2.pty.bin"),
        include_bytes!("../../../tests/fixtures/pi1.pty.bin"),
        include_bytes!("../../../tests/fixtures/agy2.pty.bin"),
    ]
    .concat();
    let copies = CAPACITY / fixture.len() + 1;
    fs::write(home.join("history"), fixture.repeat(copies)).unwrap();
    let size = Size {
        cols: 200,
        rows: 50,
        ..SIZE
    };
    let rt = daemon.runtime(Box::new(|_, _| {}));
    let spawned = rt
        .spawn(Spawn {
            cwd: home.into(),
            size,
            argv: [
                "/bin/sh",
                "-c",
                r#"
            /bin/stty raw -echo
            while [ ! -f go ]; do /bin/sleep .01; done
            exec /bin/cat history
        "#,
            ]
            .into_iter()
            .map(Into::into)
            .collect(),
        })
        .unwrap();
    let uuid = Uuid::new(spawned.uuid).unwrap();
    drop(rt);
    fs::write(home.join("go"), b"").unwrap();
    let mut peer = observer(home);
    eventually(|| {
        snapshot(&mut peer, uuid).is_some_and(|s| {
            s.exit == Some(Exit::Code(0)) && s.tail - s.head == CAPACITY as u64 && s.head > 0
        })
    });
    let mut samples: [Duration; 10] = std::array::from_fn(|_| {
        let (completion, replayed) = mpsc::channel();
        let rt = daemon.runtime(Box::new(move |id, event| {
            if matches!(event, Event::Summary(s) if s.exit.is_none()) {
                let _ = completion.send((id, Instant::now()));
            }
        }));
        let start = Instant::now();
        let id = rt.attach(uuid, size).unwrap();
        let (published_id, end) = replayed.recv_timeout(WAIT).unwrap();
        assert_eq!(id, published_id);
        end - start
    });
    samples.sort_unstable();
    let ms = |p: usize| samples[(p * samples.len()).div_ceil(100) - 1].as_secs_f64() * 1000.0;
    println!(
        "attach to attached.end: {} samples, full {} KiB ring of mixed VT output at {}×{}; P50={:.2} ms, P95={:.2} ms",
        samples.len(),
        CAPACITY / 1024,
        size.cols,
        size.rows,
        ms(50),
        ms(95)
    );
}

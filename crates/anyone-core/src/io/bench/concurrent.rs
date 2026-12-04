use super::{PI, RealDaemon, cpu, footprint, footprint_of, process_cpu, spawn, worker_cpu};
use crate::{
    io::{Command, Event, Runtime},
    vt::{AnyoneFrame, AnyoneRenderResult},
};
use anyoned::protocol::Exit;
use std::io::Write;
use std::mem::MaybeUninit;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

const REPLAY: &str = include_str!("replay.pl");
const TIMEOUT: Duration = Duration::from_secs(15);

fn fixture(bytes: &[u8]) -> tempfile::NamedTempFile {
    let mut file = tempfile::NamedTempFile::new_in("/tmp").unwrap();
    file.write_all(bytes).unwrap();
    file
}

fn replay(
    rt: &Runtime,
    file: &tempfile::NamedTempFile,
    fill: usize,
    chunk: usize,
    ms: u64,
    duration: u64,
    hold_after: bool,
) -> u64 {
    spawn(
        rt,
        &[
            "/usr/bin/env",
            "-i",
            "/usr/bin/perl",
            "-e",
            REPLAY,
            file.path().to_str().unwrap(),
            &fill.to_string(),
            &chunk.to_string(),
            &ms.to_string(),
            &duration.to_string(),
            if hold_after { "hold" } else { "" },
        ],
    )
}

#[derive(Debug)]
enum Notice {
    Ready(libc::mach_port_t),
    Done(u64),
    Failed,
}

fn runtime(daemon: &RealDaemon) -> (Runtime, mpsc::Receiver<(u64, Notice)>) {
    runtime_observed(daemon, |_, _| {})
}

fn runtime_observed(
    daemon: &RealDaemon,
    observe: impl Fn(u64, &Event<'_>) + Send + 'static,
) -> (Runtime, mpsc::Receiver<(u64, Notice)>) {
    let (tx, rx) = mpsc::channel();
    let rt = daemon.runtime(Box::new(move |id, event| {
        observe(id, &event);
        let notice = match event {
            Event::RuntimeFailed => Notice::Failed,
            Event::Summary(s) if s.io_error || s.callback_panicked || s.dropped_replies != 0 => {
                eprintln!(
                    "PTY {id}: io_error={}, callback_panicked={}, dropped_replies={}",
                    s.io_error, s.callback_panicked, s.dropped_replies
                );
                Notice::Failed
            }
            Event::Summary(s) if let Some(exit) = s.exit => {
                match (
                    exit,
                    s.title
                        .strip_prefix("bench-bytes:")
                        .and_then(|n| n.parse().ok()),
                ) {
                    (Exit::Code(0), Some(bytes)) => Notice::Done(bytes),
                    _ => {
                        eprintln!(
                            "PTY {id}: unexpected exit {exit:?} with marker {}",
                            s.title.starts_with("bench-bytes:")
                        );
                        Notice::Failed
                    }
                }
            }
            Event::Summary(s) if s.title == "bench-ready" => {
                // SAFETY: this is the runtime's IO pthread, live through both CPU samples.
                Notice::Ready(unsafe { libc::pthread_mach_thread_np(libc::pthread_self()) })
            }
            Event::Summary(s) if let Some(sent) = s.title.strip_prefix("bench-idle-bytes:") => {
                Notice::Done(sent.parse().unwrap())
            }
            _ => return,
        };
        let _ = tx.send((id, notice));
    }));
    (rt, rx)
}

fn ready(rx: &mpsc::Receiver<(u64, Notice)>, id: u64) -> libc::mach_port_t {
    match rx.recv_timeout(TIMEOUT).unwrap() {
        (got, Notice::Ready(thread)) if got == id => thread,
        got => panic!("expected a ready PTY for session {id}, got {got:?}"),
    }
}

fn delivered<const N: usize>(rx: &mpsc::Receiver<(u64, Notice)>, ids: &[u64; N]) -> [u64; N] {
    let mut bytes = [0; N];
    let deadline = std::time::Instant::now() + TIMEOUT;
    let mut remaining = ids.len();
    while remaining > 0 {
        let (id, notice) = rx
            .recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
            .unwrap();
        let count = match notice {
            Notice::Done(count) => count,
            // Other effects can republish a summary with the same ready title.
            Notice::Ready(_) => continue,
            Notice::Failed => panic!("replay did not finish successfully for session {id}"),
        };
        let i = ids.iter().position(|&expected| expected == id).unwrap();
        assert!(count > 0 && bytes[i] == 0);
        bytes[i] = count;
        remaining -= 1;
    }
    bytes
}

fn monotonic() -> Duration {
    // SAFETY: successful clock_gettime initializes the local timespec.
    unsafe {
        let mut time = MaybeUninit::<libc::timespec>::uninit();
        assert_eq!(
            libc::clock_gettime(libc::CLOCK_MONOTONIC, time.as_mut_ptr()),
            0
        );
        let time = time.assume_init();
        Duration::new(time.tv_sec as u64, time.tv_nsec as u32)
    }
}

fn sleep_until(deadline: Duration) {
    let remaining = deadline.saturating_sub(monotonic());
    if !remaining.is_zero() {
        thread::sleep(remaining);
    }
}

fn schedule(rt: &Runtime, ids: &[u64]) -> Duration {
    // Same Darwin clock as the child. Send all gates before the timed window.
    let start = monotonic() + Duration::from_millis(250);
    let command = format!("\x1fbench-start:{:.9}\n", start.as_secs_f64());
    for &id in ids {
        rt.write(id, command.as_bytes()).unwrap();
    }
    assert!(monotonic() < start);
    start
}

fn filled_history(rt: &Runtime, id: u64) -> (u64, u64) {
    let screen = rt.screen(id).unwrap();
    let term = screen.lock().unwrap();
    let rows = term.history_rows();
    let resident = term.memory_usage().primary.resident_bytes;
    // The byte cap binds first at 200×50. Allow a page of drift as history
    // churns; the exact row count depends on styles and graphemes.
    assert!(
        (1..10_000).contains(&rows) && (9_600_000..=10_400_000).contains(&resident),
        "session {id}: expected history near the byte cap, got {rows} lines and {resident} bytes"
    );
    (rows, resident)
}

#[test]
#[ignore = "release multi-PTY footprint benchmark through anyoned"]
fn bench_memory() {
    use crate::io::test_support::{recv, send};
    use anyoned::{
        protocol::{Message, Request},
        ring::CAPACITY,
    };

    let daemon = RealDaemon::new();
    const SESSIONS: usize = 15;
    const FILL_REPEATS: usize = 2048;
    const STEADY: u64 = 30;
    let file = fixture(PI);
    let (rt, rx) = runtime(&daemon);
    // Runtime::new waits for QoS setup, not for Driver initialization.
    let (tx, initialized) = mpsc::sync_channel(1);
    rt.submit(|inbox| {
        inbox.commands.push_back(Command::SelectionBarrier(tx));
        Ok(())
    })
    .unwrap();
    initialized.recv_timeout(TIMEOUT).unwrap();
    let baseline = footprint();
    println!("baseline={baseline:.3} MB (RUSAGE_INFO_V4)");

    let mut previous = baseline;
    let ids: [u64; SESSIONS] = std::array::from_fn(|i| {
        let id = replay(&rt, &file, FILL_REPEATS, PI.len(), 32, STEADY, true);
        // Keep early sessions uncompressed until the all-filled sample.
        rt.visible(id, true).unwrap();
        ready(&rx, id); // The ordered OSC title fences all previous VT writes.
        let (rows, resident) = filled_history(&rt, id);
        let current = footprint();
        println!(
            "session {:02}: history={rows}; primary_resident={resident} B; footprint={current:.3} MB; delta={:+.3} MB",
            i + 1,
            current - previous
        );
        previous = current;
        id
    });
    let (mut peer, daemon_pid) = daemon.peer().unwrap();
    send(&mut peer, Request::List { request_id: 2 }).unwrap();
    let Message::Sessions { sessions, .. } = recv(&mut peer).unwrap() else {
        panic!("expected list of benchmark sessions");
    };
    assert_eq!(sessions.len(), SESSIONS);
    assert!(sessions.iter().all(|s| s.tail - s.head == CAPACITY as u64));
    drop(peer);
    let host = footprint_of(daemon_pid);
    println!(
        "{SESSIONS} filled ({} KiB/ring): core={previous:.3} MB, daemon={host:.3} MB, combined={:.3} MB vs <160 MB (M2-a2: 151 + 65 = 216 MB)",
        CAPACITY / 1024,
        previous + host
    );

    for &id in &ids[1..] {
        rt.visible(id, false).unwrap();
    }
    let start = schedule(&rt, &ids);
    let before = footprint() + footprint_of(daemon_pid);
    sleep_until(start + Duration::from_secs(STEADY));
    let after = footprint() + footprint_of(daemon_pid);
    let bytes = delivered(&rx, &ids).iter().sum::<u64>();
    let rows = ids.map(|id| filled_history(&rt, id).0);
    println!(
        "{STEADY}s post-fill: {:.3} MB/s aggregate; history={rows:?}; footprint={before:.3} -> {after:.3} MB; growth={:+.3}% vs <5% (short run)",
        bytes as f64 / STEADY as f64 / 1e6,
        100.0 * (after - before) / before
    );
    let idle_since = std::time::Instant::now();
    let deadline = idle_since + TIMEOUT;
    loop {
        let compact = ids[1..].iter().all(|&id| {
            let screen = rt.screen(id).unwrap();
            let term = screen.lock().unwrap();
            term.memory_usage().primary.resident_bytes < 2_000_000
        });
        if compact {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "background compression did not settle"
        );
        thread::sleep(Duration::from_millis(20));
    }
    for (id, rows) in ids.into_iter().zip(rows) {
        let screen = rt.screen(id).unwrap();
        assert_eq!(screen.lock().unwrap().history_rows(), rows);
    }
    let (_, foreground) = filled_history(&rt, ids[0]);
    let core = footprint();
    let host = footprint_of(daemon_pid);
    println!(
        "{SESSIONS} filled then idle, 1 visible ({foreground} B resident) + 14 hidden: core={core:.3} MB, daemon={host:.3} MB, combined={:.3} MB vs <160 MB; settled in {:.3}s",
        core + host,
        idle_since.elapsed().as_secs_f64()
    );
    rt.shutdown().unwrap();
}

#[test]
#[ignore = "release foreground key latency when 14 background PTYs resume together"]
fn bench_compression_resume_key_latency() {
    for compressed in [false, true, true, false] {
        measure_resume_key_latency(compressed);
    }
}

fn measure_resume_key_latency(compressed: bool) {
    use crate::ffi::{
        ANYONE_KEY_PRESS, AnyoneKeyEvent, AnyoneRuntime, AnyoneStatus, AnyoneText,
        anyone_session_key,
    };
    use crate::io::Spawn;
    use anyoned::protocol::Size;
    use std::time::Instant;

    const PRODUCERS: usize = 14;
    const SAMPLE_COUNT: u32 = 200;
    const PERIOD: Duration = Duration::from_millis(8);
    const WINDOW: u64 = 2;
    let daemon = RealDaemon::new();
    let file = fixture(PI);
    let (dirty, echo) = mpsc::channel();
    let (rt, rx) = runtime_observed(&daemon, move |id, event| {
        if matches!(event, Event::Dirty) {
            let _ = dirty.send((id, Instant::now()));
        }
    });
    let probe = rt
        .spawn(Spawn {
            argv: [
                "/bin/sh",
                "-c",
                r#"/bin/stty raw -echo || exit 2; printf '\033]2;bench-ready\007'; exec /bin/cat"#,
            ]
            .map(Into::into)
            .into(),
            cwd: daemon.home().into(),
            size: Size {
                cols: 220,
                rows: 2,
                cell_w: 8,
                cell_h: 16,
            },
        })
        .unwrap()
        .id;
    let worker = ready(&rx, probe);
    rt.visible(probe, true).unwrap();
    assert_eq!(echo.recv_timeout(TIMEOUT).unwrap().0, probe);
    let probe_screen = rt.screen(probe).unwrap();
    let ids: [u64; PRODUCERS] = std::array::from_fn(|_| {
        let id = replay(&rt, &file, 2048, PI.len(), 8, WINDOW, false);
        rt.visible(id, true).unwrap();
        assert_eq!(ready(&rx, id), worker);
        filled_history(&rt, id);
        id
    });

    // Keep the same idle dwell for both arms. The control stays visible
    // during the dwell so it keeps its history resident.
    let idle = Instant::now();
    if compressed {
        for &id in &ids {
            rt.visible(id, false).unwrap();
        }
    }
    thread::sleep(Duration::from_secs(7));
    if compressed {
        loop {
            if ids.iter().all(|&id| {
                rt.screen(id)
                    .unwrap()
                    .lock()
                    .unwrap()
                    .memory_usage()
                    .primary
                    .resident_bytes
                    < 2_000_000
            }) {
                break;
            }
            assert!(
                idle.elapsed() < TIMEOUT,
                "background compression did not settle"
            );
            thread::sleep(Duration::from_millis(20));
        }
    } else {
        for &id in &ids {
            assert_eq!(
                rt.screen(id)
                    .unwrap()
                    .lock()
                    .unwrap()
                    .memory_usage()
                    .primary
                    .compressed_pages,
                0
            );
            rt.visible(id, false).unwrap();
        }
    }
    // Both arms now have the same visibility and simultaneous release time.
    // Discard any Dirty notifications generated while the producers filled.
    let start = schedule(&rt, &ids);
    while echo.try_recv().is_ok() {}
    let rt = AnyoneRuntime::from_test_runtime(rt);
    let text = AnyoneText {
        ptr: b"a".as_ptr(),
        len: 1,
    };
    let key = AnyoneKeyEvent {
        action: ANYONE_KEY_PRESS,
        key_code: 0,
        modifiers: 0,
        text,
        unmodified: text,
        composing: false,
    };
    let mut samples = Vec::with_capacity(SAMPLE_COUNT as usize);
    for index in 0..SAMPLE_COUNT {
        sleep_until(start + PERIOD * index);
        let pressed = Instant::now();
        // SAFETY: the runtime and key are live and the key borrows static text.
        assert_eq!(
            unsafe { anyone_session_key(&rt, probe, &key) },
            AnyoneStatus::AnyoneOk
        );
        let (id, dirtied) = echo.recv_timeout(TIMEOUT).unwrap();
        assert_eq!(id, probe);
        assert!(dirtied >= pressed);
        samples.push(dirtied - pressed);
        let screen = probe_screen.lock().unwrap().screen_text().unwrap();
        assert_eq!(
            screen.lines().next().unwrap(),
            "a".repeat(index as usize + 1)
        );
    }
    assert!(monotonic() < start + Duration::from_secs(WINDOW));
    let bytes = delivered(&rx, &ids);
    assert!(
        bytes
            .iter()
            .all(|&n| n == (WINDOW * 1000 / 8) * PI.len() as u64),
        "{bytes:?}"
    );
    // The first 64 slots cover the first ~0.5 s, when each producer writes
    // its first MB and may reclaim pages from the compressed scrollback.
    let mut onset = samples[..64].to_vec();
    let percentiles = |values: &mut [Duration]| {
        values.sort_unstable();
        [95, 99].map(|p| values[(values.len() * p).div_ceil(100) - 1].as_secs_f64() * 1000.0)
    };
    let [p95, p99] = percentiles(&mut samples);
    let [onset_p95, onset_p99] = percentiles(&mut onset);
    println!(
        "resume compressed={compressed}: {PRODUCERS} background PTYs, {:.3} MB/s aggregate; {SAMPLE_COUNT} foreground keys, P95={p95:.3} ms, P99={p99:.3} ms; first 64 P95={onset_p95:.3} ms, P99={onset_p99:.3} ms",
        bytes.iter().sum::<u64>() as f64 / WINDOW as f64 / 1e6,
    );
}

#[test]
#[ignore = "release concurrent PTY CPU benchmark through anyoned"]
fn bench_streaming_cpu() {
    use AnyoneRenderResult::{AnyoneDrawn, AnyoneUnchanged};
    use anyoned::bench_stats;
    let daemon = RealDaemon::new();
    const WINDOW: u64 = 10;
    const FRAME_HZ: u32 = 60;
    const LOG_CHUNK: usize = 40_000;
    let fixtures: [&[u8]; 6] = [
        PI,
        include_bytes!("../../../tests/fixtures/claude2.pty.bin"),
        include_bytes!("../../../tests/fixtures/claude4.pty.bin"),
        include_bytes!("../../../tests/fixtures/codex2.pty.bin"),
        include_bytes!("../../../tests/fixtures/agy2.pty.bin"),
        PI,
    ];
    let streams = fixtures.map(fixture);
    let log_line: &[u8; 100] = b"2026-12-01T12:00:00Z INFO worker completed request method=GET path=/health status=200 duration=1ms\r\n";
    let log = fixture(&log_line.repeat(LOG_CHUNK / log_line.len()));
    let (rt, rx) = runtime(&daemon);
    let mut worker = None;
    let ids: [u64; 7] = std::array::from_fn(|i| {
        let id = match streams.get(i) {
            Some(file) => replay(&rt, file, 0, 1024, 16, WINDOW, false),
            None => replay(&rt, &log, 0, LOG_CHUNK, 2, WINDOW, false),
        };
        let thread = ready(&rx, id);
        assert_eq!(*worker.get_or_insert(thread), thread);
        id
    });
    let worker = worker.unwrap();
    let visible = ids[0];
    rt.visible(visible, true).unwrap();
    rt.reset_glyphs(128, 32);
    let mut cells = vec![MaybeUninit::uninit(); 200 * 50];
    let daemon_pid = daemon.pid();
    if bench_stats::ENABLED {
        std::fs::write(daemon.home().join(bench_stats::WINDOW), WINDOW.to_string()).unwrap();
    }
    let start = schedule(&rt, &ids);
    let end = start + Duration::from_secs(WINDOW);
    sleep_until(start);
    let wall_start = monotonic();
    let before = cpu();
    let daemon_before = process_cpu(daemon_pid);
    let worker_before = worker_cpu(worker);
    let (mut drawn, mut unchanged) = (0, 0);
    for frame in 0..WINDOW as u32 * FRAME_HZ {
        sleep_until(start + Duration::from_secs(u64::from(frame)) / FRAME_HZ);
        // Skip a missed display interval instead of rendering a backlog.
        if monotonic() >= start + Duration::from_secs(u64::from(frame + 1)) / FRAME_HZ {
            continue;
        }
        let mut out = AnyoneFrame::default();
        match rt.render_frame(visible, &mut cells, &mut out) {
            AnyoneDrawn => drawn += 1,
            AnyoneUnchanged => unchanged += 1,
            result => panic!("render failed: {result:?}"),
        }
    }
    sleep_until(end);
    let worker_used = worker_cpu(worker) - worker_before;
    let used = cpu() - before;
    let daemon_used = process_cpu(daemon_pid) - daemon_before;
    let wall = (monotonic() - wall_start).as_secs_f64();
    assert!(drawn > 0);
    let bytes = delivered(&rx, &ids);
    let stream_rates = bytes[..6]
        .iter()
        .map(|&n| n as f64 / WINDOW as f64 / 1e6)
        .collect::<Vec<_>>();
    let log_rate = bytes[6] as f64 / WINDOW as f64 / 1e6;
    println!(
        "{WINDOW}s replay: streams={stream_rates:.4?} MB/s (≤1024 B/16ms each); log={log_rate:.3} MB/s (target 20); frames={drawn} drawn/{unchanged} unchanged"
    );
    println!(
        "wall={wall:.4}s; core={used:.4}s ({:.3}%); daemon={daemon_used:.4}s ({:.3}%); combined={:.3}% of one core; App IO thread={worker_used:.4}s ({:.3}%)",
        100.0 * used / wall,
        100.0 * daemon_used / wall,
        100.0 * (used + daemon_used) / wall,
        100.0 * worker_used / wall
    );
    rt.shutdown().unwrap();
    if bench_stats::ENABLED {
        println!(
            "core counters (includes setup and teardown):\n{}",
            bench_stats::report(wall)
        );
        let report = daemon.home().join(bench_stats::FILE);
        // SAFETY: this is the daemon started in our exclusive temporary home.
        assert_eq!(unsafe { libc::kill(daemon_pid, libc::SIGTERM) }, 0);
        crate::io::test_support::eventually(|| report.is_file());
        println!(
            "daemon counters (includes setup and teardown):\n{}",
            std::fs::read_to_string(report).unwrap()
        );
    }
}

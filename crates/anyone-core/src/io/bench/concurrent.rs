use super::{cpu, isolated_home, spawn, worker_cpu};
use crate::io::{AnyoneFrame, AnyoneRenderResult, Command, Event, Exit, Runtime, Scroll};
use std::io::Write;
use std::mem::MaybeUninit;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

const REPLAY: &str = include_str!("replay.pl");
const PI: &[u8] = include_bytes!("../../../tests/fixtures/pi1.pty.bin");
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
        ],
    )
}

#[derive(Debug)]
enum Notice {
    Ready(libc::mach_port_t),
    Done(u64),
    Failed,
}

fn runtime() -> (Runtime, mpsc::Receiver<(u64, Notice)>) {
    let (tx, rx) = mpsc::channel();
    let rt = Runtime::new(Box::new(move |id, event| {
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
            _ => return,
        };
        let _ = tx.send((id, notice));
    }))
    .unwrap();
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

fn footprint() -> f64 {
    // SAFETY: RUSAGE_INFO_V4 selects the matching writable struct, initialized
    // on success. Despite the signature's typedef, buffer points to the struct.
    unsafe {
        let mut usage = MaybeUninit::<libc::rusage_info_v4>::uninit();
        let status = libc::proc_pid_rusage(
            libc::getpid(),
            libc::RUSAGE_INFO_V4,
            usage.as_mut_ptr().cast(),
        );
        assert_eq!(
            status,
            0,
            "proc_pid_rusage: {}",
            std::io::Error::last_os_error()
        );
        usage.assume_init().ri_phys_footprint as f64 / 1_000_000.0
    }
}

fn history_rows(rt: &Runtime, id: u64) -> usize {
    // The wheel path clamps at the top using Ghostty's scrollbar. From the
    // bottom, find the smallest integer offset for which another up-step is
    // a no-op. Restore the viewport; this needs neither a frame nor text copy.
    let screen = rt.screen(id).unwrap();
    let mut term = screen.lock().unwrap();
    let scroll = |lines| Scroll {
        lines,
        x_px: 0.0,
        y_px: 0.0,
        modifiers: 0,
    };
    let mut at_top = |rows: usize| {
        term.reset_input_view();
        term.scroll(scroll(rows as f64), false);
        !term.scroll(scroll(1.0), false).1
    };
    let (mut low, mut high) = (0, 20_000);
    assert!(at_top(high), "history exceeds the probe range");
    while low < high {
        let mid = (low + high) / 2;
        if at_top(mid) {
            high = mid;
        } else {
            low = mid + 1;
        }
    }
    term.reset_input_view();
    low
}

#[test]
#[ignore = "release multi-PTY footprint benchmark; set ANYONE_HOME to an empty /tmp directory"]
fn bench_memory() {
    isolated_home();
    const SESSIONS: usize = 15;
    const FILL_REPEATS: usize = 2048;
    const STEADY: u64 = 30;
    // Allow a partial Ghostty page at 200×50; the 10,000-line cap is not
    // an exact ring. Use both the finished fill and post-churn row counts.
    const FULL_HISTORY: std::ops::RangeInclusive<usize> = 9_500..=10_000;
    let file = fixture(PI);
    let (rt, rx) = runtime();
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
        let id = replay(&rt, &file, FILL_REPEATS, PI.len(), 32, STEADY);
        ready(&rx, id); // The ordered OSC title fences all previous VT writes.
        let rows = history_rows(&rt, id);
        assert!(
            FULL_HISTORY.contains(&rows),
            "session {id}: expected history near the default cap, got {rows} lines"
        );
        let current = footprint();
        println!(
            "session {:02}: history={rows}; footprint={current:.3} MB; delta={:+.3} MB",
            i + 1,
            current - previous
        );
        previous = current;
        id
    });
    println!(
        "15 filled: footprint={previous:.3} MB vs <150 MB; increase={:+.3} MB",
        previous - baseline
    );

    let start = schedule(&rt, &ids);
    let before = footprint();
    sleep_until(start + Duration::from_secs(STEADY));
    let after = footprint();
    let bytes = delivered(&rx, &ids).iter().sum::<u64>();
    let rows = ids.map(|id| history_rows(&rt, id));
    assert!(
        rows.iter().all(|row| FULL_HISTORY.contains(row)),
        "post-fill history out of range: {rows:?}"
    );
    println!(
        "{STEADY}s post-fill: {:.3} MB/s aggregate; history={rows:?}; footprint={before:.3} -> {after:.3} MB; growth={:+.3}% vs <5% (short run)",
        bytes as f64 / STEADY as f64 / 1e6,
        100.0 * (after - before) / before
    );
    rt.shutdown().unwrap();
}

#[test]
#[ignore = "release concurrent PTY CPU benchmark; set ANYONE_HOME to an empty /tmp directory"]
fn bench_streaming_cpu() {
    use AnyoneRenderResult::{AnyoneDrawn, AnyoneUnchanged};
    isolated_home();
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
    let (rt, rx) = runtime();
    let mut worker = None;
    let ids: [u64; 7] = std::array::from_fn(|i| {
        let id = match streams.get(i) {
            Some(file) => replay(&rt, file, 0, 1024, 16, WINDOW),
            None => replay(&rt, &log, 0, LOG_CHUNK, 2, WINDOW),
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
    let start = schedule(&rt, &ids);
    let end = start + Duration::from_secs(WINDOW);
    sleep_until(start);
    let wall_start = monotonic();
    let before = cpu();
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
        "wall={wall:.4}s; RUSAGE_SELF={used:.4}s ({:.3}% of one core); IO thread={worker_used:.4}s ({:.3}% of one core)",
        100.0 * used / wall,
        100.0 * worker_used / wall
    );
    rt.shutdown().unwrap();
}

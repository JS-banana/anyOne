mod compression;
mod concurrent;

use super::{test_support::RealDaemon, *};
use crate::vt::{AnyoneFrame, AnyoneRenderResult};
use anyoned::protocol::Exit;
use std::{ffi::OsString, io::Write, sync::mpsc, time::Duration};

const PI: &[u8] = include_bytes!("../../tests/fixtures/pi1.pty.bin");

fn spawn(rt: &Runtime, argv: &[&str]) -> u64 {
    rt.spawn(Spawn {
        argv: argv.iter().map(OsString::from).collect(),
        cwd: "/tmp".into(),
        size: Size {
            cols: 200,
            rows: 50,
            cell_w: 8,
            cell_h: 16,
        },
    })
    .unwrap()
    .id
}

#[test]
#[ignore = "spawn latency benchmark through anyoned"]
fn bench_spawn() {
    let daemon = RealDaemon::new();
    let rt = daemon.runtime(Box::new(|_, _| {}));
    let mut samples: [Duration; 50] = std::array::from_fn(|_| {
        let start = Instant::now();
        let id = spawn(&rt, &["/usr/bin/true"]);
        let elapsed = start.elapsed();
        rt.close(id).unwrap();
        elapsed
    });
    samples.sort_unstable();
    let ms = |percentile: usize| {
        samples[(samples.len() * percentile).div_ceil(100) - 1].as_secs_f64() * 1000.0
    };
    println!(
        "7d: {} sequential /usr/bin/true spawns; P50={:.3}ms; P95={:.3}ms",
        samples.len(),
        ms(50),
        ms(95)
    );
}

fn seconds(time: libc::timeval) -> f64 {
    time.tv_sec as f64 + time.tv_usec as f64 / 1_000_000.0
}

fn cpu() -> f64 {
    // SAFETY: getrusage fully initializes the local C output on success.
    unsafe {
        let mut value = MaybeUninit::<libc::rusage>::uninit();
        assert_eq!(libc::getrusage(libc::RUSAGE_SELF, value.as_mut_ptr()), 0);
        let value = value.assume_init();
        seconds(value.ru_utime) + seconds(value.ru_stime)
    }
}

fn process_usage(pid: i32) -> libc::rusage_info_v4 {
    // SAFETY: RUSAGE_INFO_V4 selects the matching writable struct, initialized
    // on success. Despite the signature's typedef, buffer points to the struct.
    unsafe {
        let mut usage = MaybeUninit::<libc::rusage_info_v4>::uninit();
        let status = libc::proc_pid_rusage(pid, libc::RUSAGE_INFO_V4, usage.as_mut_ptr().cast());
        assert_eq!(
            status,
            0,
            "proc_pid_rusage: {}",
            std::io::Error::last_os_error()
        );
        usage.assume_init()
    }
}

fn footprint() -> f64 {
    footprint_of(std::process::id() as i32)
}

fn footprint_of(pid: i32) -> f64 {
    process_usage(pid).ri_phys_footprint as f64 / 1e6
}

// proc_pid_rusage's CPU counters are Mach ticks, unlike getrusage's timevals.
#[allow(deprecated)]
fn process_cpu(pid: i32) -> f64 {
    let usage = process_usage(pid);
    let mut base = libc::mach_timebase_info_data_t { numer: 0, denom: 0 };
    // SAFETY: base is writable storage for Darwin's timebase output.
    let result = unsafe { libc::mach_timebase_info(&mut base) };
    assert_eq!(result, libc::KERN_SUCCESS);
    (usage.ri_user_time + usage.ri_system_time) as f64 * f64::from(base.numer)
        / f64::from(base.denom)
        / 1e9
}

#[test]
#[ignore = "release unpaced M1 fixture throughput through anyoned"]
fn bench_pty() {
    measure_pty(0);
}

#[test]
#[ignore = "release throughput of the same fixture at 60 MB/s offered load"]
fn bench_paced_throughput() {
    measure_pty(60_000_000);
}

fn measure_pty(bytes_per_second: u64) {
    let daemon = RealDaemon::new();
    let fixtures: [&[u8]; 5] = [
        include_bytes!("../../tests/fixtures/claude2.pty.bin"),
        include_bytes!("../../tests/fixtures/claude4.pty.bin"),
        include_bytes!("../../tests/fixtures/codex2.pty.bin"),
        include_bytes!("../../tests/fixtures/agy2.pty.bin"),
        PI,
    ];
    let mixed = fixtures.concat();
    let repeat = 100_000_000usize.div_ceil(mixed.len());
    let bytes = mixed.len() * repeat;
    let mut file = tempfile::NamedTempFile::new_in("/tmp").unwrap();
    for _ in 0..repeat {
        file.write_all(&mixed).unwrap();
    }
    let (tx, rx) = mpsc::channel();
    let rt = daemon.runtime(Box::new(move |_, event| {
        let item = match event {
            Event::Dirty => (true, None),
            Event::Summary(s) => (false, s.exit.map(|exit| (exit, s.dropped_replies))),
            Event::RuntimeFailed | Event::MouseMode(_) | Event::DaemonIncompatible => return,
        };
        let _ = tx.send(item);
    }));
    let id = spawn(
        &rt,
        &[
            "/bin/sh",
            "-c",
            r#"
        IFS= read -r go || exit 2
        /bin/stty raw -echo || exit 3
        exec 3<&0
        /bin/cat <&3 >/dev/null &
        reader=$!
        if [ "$2" = 0 ]; then
            /bin/cat "$1"
        else
            /usr/bin/perl -MTime::HiRes=time,sleep -e '
                open my $f, "<", $ARGV[0] or die "open: $!";
                my $start = time; my $bytes = 0;
                while (my $n = read($f, my $chunk, 262144)) {
                    print $chunk or die "write: $!";
                    $bytes += $n;
                    my $delay = $start + $bytes / $ARGV[1] - time;
                    sleep $delay if $delay > 0;
                }
            ' "$1" "$2"
        fi
        status=$?
        kill "$reader" 2>/dev/null
        wait "$reader" 2>/dev/null
        exit "$status"
    "#,
            "sh",
            file.path().to_str().unwrap(),
            &bytes_per_second.to_string(),
        ],
    );
    rt.visible(id, true).unwrap();
    let mut dirty = 0;
    let pid = daemon.pid();
    let daemon_before = process_cpu(pid);
    let before = cpu();
    let start = Instant::now();
    rt.write(id, b"go\n").unwrap();
    let end = start + Duration::from_secs(8);
    let (exit, dropped) = loop {
        let remaining = end.saturating_duration_since(Instant::now());
        assert!(!remaining.is_zero(), "timed out draining benchmark PTY");
        let item = rx
            .recv_timeout(remaining)
            .expect("no final daemon exit delivered");
        dirty += usize::from(item.0);
        if let Some(finished) = item.1 {
            break finished;
        }
    };
    let wall = start.elapsed().as_secs_f64();
    let used = cpu() - before;
    let daemon_used = process_cpu(pid) - daemon_before;
    assert_eq!(exit, Exit::Code(0));
    println!(
        "{bytes} bytes; wall={wall:.3}s; {:.2} MB/s; core CPU={used:.3}s; daemon CPU={daemon_used:.3}s; Dirty={dirty}; dropped replies={dropped}",
        bytes as f64 / 1_000_000.0 / wall,
    );
}

#[test]
#[ignore = "60s release frame benchmark plus selected cells: 200×50, warm cache and atlas"]
fn bench_render_frame() {
    use AnyoneRenderResult::AnyoneDrawn;
    let (tx, rx) = mpsc::channel();
    let rt = Runtime::new(
        Box::new(move |_, ev| {
            if let Event::Summary(s) = ev
                && s.exit.is_some()
            {
                let _ = tx.send(());
            }
        }),
        None,
    )
    .unwrap();
    let size = Size {
        cols: 200,
        rows: 50,
        cell_w: 8,
        cell_h: 16,
    };
    let id = rt.replay(b"", size).unwrap();
    rx.recv_timeout(Duration::from_secs(2)).unwrap();
    let screen = rt.screen(id).unwrap();
    rt.reset_glyphs(128, 32);
    let mut cells = vec![MaybeUninit::uninit(); usize::from(size.cols) * usize::from(size.rows)];
    let full = b"AB".map(|ch| {
        let mut bytes = b"\x1b[H".to_vec();
        for row in 0..size.rows {
            if row != 0 {
                bytes.extend_from_slice(b"\r\n");
            }
            bytes.extend(std::iter::repeat_n(ch, usize::from(size.cols)));
        }
        bytes.extend_from_slice(b"\x1b[25;1H");
        bytes
    });
    let partial = [b"\x1b[25;1HA", b"\x1b[25;1HB"];
    let mut frame = |bytes: &[u8]| {
        screen.lock().unwrap().write(bytes); // Not timed: this is VT input.
        let mut info = AnyoneFrame::default();
        let start = Instant::now();
        let result = rt.render_frame(id, &mut cells, &mut info);
        let elapsed = start.elapsed();
        assert_eq!(result, AnyoneDrawn);
        // SAFETY: Drawn initialized the full buffer just above.
        let endpoints = unsafe { (cells[0].assume_init(), cells.last().unwrap().assume_init()) };
        (
            elapsed,
            info.missing_count,
            endpoints.0.flags & crate::vt::ANYONE_CELL_SELECTED != 0
                && endpoints.1.flags & crate::vt::ANYONE_CELL_SELECTED != 0,
        )
    };
    for bytes in &full {
        frame(bytes);
    }
    for (case, data, seconds, selected) in [
        ("all rows", full.each_ref().map(Vec::as_slice), 30, false),
        ("one row", partial.map(|s| s.as_slice()), 30, false),
        (
            "all rows with selection",
            full.each_ref().map(Vec::as_slice),
            10,
            true,
        ),
    ] {
        if selected {
            assert!(screen.lock().unwrap().select_all());
        }
        let mut rounds = 0;
        let mut samples = Vec::new();
        let end = Instant::now() + Duration::from_secs(seconds);
        while Instant::now() < end {
            let (elapsed, missing, covered) = frame(data[rounds % 2]);
            assert_eq!(missing, 0);
            assert_eq!(covered, selected);
            // Sample 1/32 in small batches to measure both alternating frames
            // while bounding the storage used by the faster case.
            if rounds % 64 < 2 {
                samples.push(elapsed);
            }
            rounds += 1;
        }
        samples.sort_unstable();
        let us = |p: usize| samples[(samples.len() * p).div_ceil(100) - 1].as_secs_f64() * 1e6;
        println!(
            "200×50 {case}: {rounds} frames, {} samples; P50={:.2}µs P95={:.2}µs",
            samples.len(),
            us(50),
            us(95)
        );
    }
}

fn worker_cpu(thread: libc::mach_port_t) -> f64 {
    // SAFETY: thread_basic_info matches THREAD_BASIC_INFO and is initialized on success.
    unsafe {
        let mut info = MaybeUninit::<libc::thread_basic_info>::uninit();
        let mut count = libc::THREAD_BASIC_INFO_COUNT;
        assert_eq!(
            libc::thread_info(
                thread,
                libc::THREAD_BASIC_INFO as u32,
                info.as_mut_ptr().cast(),
                &mut count
            ),
            0
        );
        let info = info.assume_init();
        f64::from(info.user_time.seconds + info.system_time.seconds)
            + f64::from(info.user_time.microseconds + info.system_time.microseconds) / 1_000_000.0
    }
}

#[test]
#[ignore = "idle benchmark through anyoned"]
fn bench_idle() {
    let daemon = RealDaemon::new();
    let (tx, rx) = mpsc::channel();
    let rt = daemon.runtime(Box::new(move |_, event| {
        if let Event::Summary(s) = event
            && s.title == "probe"
            && s.exit.is_none()
        {
            // SAFETY: this is the live IO pthread, which stays alive during measurement.
            let _ = tx.send(unsafe { libc::pthread_mach_thread_np(libc::pthread_self()) });
        }
    }));
    spawn(
        &rt,
        &[
            "/bin/sh",
            "-c",
            "printf '\\033]2;probe\\007'; exec /bin/sleep 30",
        ],
    );
    let thread = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    for _ in 0..9 {
        spawn(&rt, &["/bin/sleep", "30"]);
    }
    let start = Instant::now();
    let before = worker_cpu(thread);
    std::thread::sleep(Duration::from_secs(5));
    let used = worker_cpu(thread) - before;
    println!(
        "7c: 10 sleeping PTYs; wall={:.3}s; IO thread CPU={used:.6}s",
        start.elapsed().as_secs_f64()
    );
}

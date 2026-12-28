//! Release-only workspace acceptance workloads. Keep fake agents and
//! the real daemon outside the client process measured here.
mod metrics;

use super::*;
use crate::{
    agents::AgentKind,
    test_support::{RealDaemon, STREAMS as FIXTURES},
    vt::{AnyoneFrame, AnyoneRenderResult},
};
use metrics::{Interval, Sample, monotonic, sleep_until};
use std::{
    cell::OnceCell,
    collections::HashSet,
    io::BufWriter,
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU32},
    },
};

const AGENT: &str = include_str!("../../io/bench/workspace.pl");
const FRAME_HZ: u32 = 60;
const TERMINAL: Size = Size {
    cols: 200,
    rows: 50,
    ..SIZE
};
const LEGACY: &str = "io::bench::concurrent::bench_streaming_cpu";
static INTERRUPTED: AtomicBool = AtomicBool::new(false);

thread_local! {
    static IDLE_PROBE: OnceCell<Arc<Probe>> = const { OnceCell::new() };
}

pub(in crate::state) fn idle_receive(deadline: bool) {
    IDLE_PROBE.with(|slot| {
        if let Some(probe) = slot.get() {
            probe.state_receives.fetch_add(1, Ordering::Relaxed);
            if deadline {
                probe.state_timeouts.fetch_add(1, Ordering::Relaxed);
            }
        }
    });
}

#[derive(Default)]
struct Probe {
    io_thread: AtomicU32,
    io_callbacks: AtomicU64,
    state_receives: AtomicU64,
    state_timeouts: AtomicU64,
    quiet: AtomicBool,
    trace: Mutex<Trace>,
}

#[derive(Default)]
struct Trace {
    rows: Vec<(Uuid, Vec<(u64, Duration)>)>,
    ready: HashSet<u64>,
    done: HashSet<u64>,
    saw_running_subcall: bool,
    failure: Option<String>,
}

impl Probe {
    fn observe(&self, event: &Event<'_>) -> bool {
        match event {
            Event::Io { id, event } => {
                self.io_callbacks.fetch_add(1, Ordering::Relaxed);
                if self.io_thread.load(Ordering::Relaxed) == 0 {
                    self.io_thread.store(thread_port(), Ordering::Relaxed);
                }
                if let IoEvent::Summary(s) = event {
                    match s.title.as_str() {
                        "workspace-bench-ready" => {
                            self.trace.lock().unwrap().ready.insert(*id);
                        }
                        "workspace-bench-done" => {
                            self.trace.lock().unwrap().done.insert(*id);
                        }
                        _ => (),
                    }
                }
                let failure = match event {
                    IoEvent::Summary(s)
                        if s.io_error
                            || s.callback_panicked
                            || s.dropped_replies != 0
                            || s.exit.is_some() =>
                    {
                        Some(format!(
                            "PTY {id}: IO={}, callback={}, dropped={}, exit={:?}",
                            s.io_error, s.callback_panicked, s.dropped_replies, s.exit
                        ))
                    }
                    IoEvent::RuntimeFailed => Some("IO runtime failed".into()),
                    _ => None,
                };
                if let Some(failure) = failure {
                    self.trace.lock().unwrap().failure = Some(failure);
                }
                false
            }
            Event::Snapshot(snapshot) if self.quiet.load(Ordering::Relaxed) => {
                let mut trace = self.trace.lock().unwrap();
                if !trace.rows.is_empty() {
                    let published = monotonic();
                    for (id, history) in &mut trace.rows {
                        let count = session(snapshot, *id).unwrap().tokens_output;
                        if history.last().is_none_or(|&(last, _)| count > last) {
                            history.push((count, published));
                        }
                    }
                }
                trace.saw_running_subcall |= snapshot.running_count == 6
                    && snapshot.subcalls.iter().any(|call| {
                        call.agent_kind == AgentKind::Codex
                            && call.model.as_deref() == Some("gpt-bench-subcall")
                            && call.ended_at_ms == 0
                    });
                false
            }
            Event::Snapshot(_) | Event::Command { .. } => true,
            Event::Warning(error) => {
                self.trace.lock().unwrap().failure = Some(format!("{error:?}"));
                false
            }
            _ => false,
        }
    }
}

fn thread_port() -> libc::mach_port_t {
    // SAFETY: this names the live callback thread for the duration of the test.
    unsafe { libc::pthread_mach_thread_np(libc::pthread_self()) }
}

struct WorkspaceLoad {
    client: Client,
    fixture: Fixture,
    probe: Arc<Probe>,
    state_thread: libc::mach_port_t,
    project: i64,
    pid: i32,
    daemon: RealDaemon,
}

impl WorkspaceLoad {
    fn new(idle_probe: bool) -> Self {
        let daemon = RealDaemon::new();
        let home = daemon.home().canonicalize().unwrap();
        assert!(home.parent() == Some(Path::new("/private/tmp")));
        let fixture = Fixture::new(&home);
        // The same hydrated variables used for session dispatch must send
        // each production transcript locator to this temporary HOME.
        let roots = [
            (AgentKind::Claude, ".claude"),
            (AgentKind::Codex, ".codex"),
            (AgentKind::Agy, ".gemini/antigravity-cli"),
            (AgentKind::Pi, ".pi/agent"),
        ];
        for (kind, relative) in roots {
            assert_eq!(
                crate::agents::data_directory(kind, &fixture.vars(None), &fixture.project),
                Some(home.join(relative)),
            );
            assert!(!home.join(relative).exists());
        }
        for kind in ["claude", "codex", "agy", "pi", "shell"] {
            let path = fixture.bin.join(kind);
            fs::write(&path, AGENT).unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
        }
        let subcall = home.join("subcall");
        fs::create_dir(&subcall).unwrap();
        script(
            &subcall.join("codex"),
            "test \"$1\" = exec || exit 2\n/bin/sleep 8\n:",
        );
        fs::create_dir(home.join("run")).unwrap();
        fs::set_permissions(home.join("run"), fs::Permissions::from_mode(0o700)).unwrap();
        fs::create_dir(home.join("run/tap")).unwrap();
        fs::set_permissions(home.join("run/tap"), fs::Permissions::from_mode(0o700)).unwrap();

        // The fake shell produces the seventh stream. Hydration itself always
        // uses the fixture's separate hydrator, with no login scripts.
        let (mut store, _) = store::Store::open_at(&home).unwrap();
        let mut shell = store
            .load()
            .unwrap()
            .profiles
            .into_iter()
            .find(|p| p.fields.agent_kind == "shell")
            .unwrap();
        shell.fields.launch.extra_env_json =
            serde_json::json!({"SHELL": fixture.bin.join("shell")}).to_string();
        store.update_profile(shell.id, &shell.fields).unwrap();
        drop(store);

        init_git(&fixture);
        fixture.warm();
        let probe = Arc::<Probe>::default();
        let callback = Arc::clone(&probe);
        let mut client = Client::filtered(
            &home,
            Some(fixture.hydrate(None)),
            Some(daemon.executable().into()),
            move |event| {
                if idle_probe && matches!(event, Event::Snapshot(_)) {
                    IDLE_PROBE.with(|slot| {
                        slot.get_or_init(|| Arc::clone(&callback));
                    });
                }
                callback.observe(event)
            },
        );
        let project = client.project(&fixture.project);
        let request = client.workspace.refresh_git(vec![project]).unwrap();
        client.result(request).unwrap();
        let (_, _, state_thread) = client.snapshot(|s| {
            s.projects.iter().any(|p| {
                p.id == project
                    && matches!(
                        p.git,
                        ProjectGitSnapshot::Ready {
                            changed_files: 2,
                            ..
                        }
                    )
            })
        });
        Self {
            pid: 0,
            client,
            fixture,
            probe,
            state_thread,
            project,
            daemon,
        }
    }

    fn launch(&mut self, kinds: impl IntoIterator<Item = &'static str>) -> Vec<(Uuid, u64)> {
        let (initial, ..) = self.client.snapshot(|s| !s.profiles.is_empty());
        let launched: Vec<_> = kinds
            .into_iter()
            .map(|kind| {
                let profile = initial
                    .profiles
                    .iter()
                    .find(|p| p.agent_kind == kind)
                    .unwrap();
                self.client
                    .launch(&self.fixture.project, self.project, profile.id)
            })
            .collect();
        let (ready, ..) = self.client.snapshot(|s| {
            launched.iter().all(|id| {
                session(s, *id).is_some_and(|s| {
                    s.core_id.is_some()
                        && (s.agent_kind == "shell"
                            || (s.lifecycle == Lifecycle::Ready && s.tokens_output == 1))
                })
            })
        });
        self.pid = self.daemon.pid();
        let ids: Vec<_> = launched
            .into_iter()
            .map(|id| (id, session(&ready, id).unwrap().core_id.unwrap()))
            .collect();
        eventually(|| {
            let trace = self.probe.trace.lock().unwrap();
            ids.iter()
                .all(|&(_, core_id)| trace.ready.contains(&core_id))
        });
        ids
    }

    fn visible(&mut self, id: Uuid) {
        let request = self.client.workspace.focus(id).unwrap();
        self.client.result(request).unwrap();
        let request = self.client.workspace.set_visible(id, true).unwrap();
        self.client.result(request).unwrap();
        // Keep the original benchmark load, including the opt-in system sampler.
        let request = self.client.workspace.set_system_metrics(true).unwrap();
        self.client.result(request).unwrap();
        self.window(true);
    }

    fn window(&mut self, visible: bool) {
        let request = self.client.workspace.set_window_visible(visible).unwrap();
        self.client.result(request).unwrap();
    }

    fn healthy(&self) {
        let trace = self.probe.trace.lock().unwrap();
        assert!(
            trace.failure.is_none(),
            "workspace error: {:?}",
            trace.failure
        );
    }
}

fn init_git(fixture: &Fixture) {
    let git = |args: &[&str]| {
        let output = Process::new("/usr/bin/git")
            .args(args)
            .current_dir(&fixture.project)
            .env_clear()
            .envs(fixture.vars(None))
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
    };
    git(&["init", "-q"]);
    let tracked = fixture.project.join("tracked.txt");
    fs::write(&tracked, "baseline\n").unwrap();
    git(&["add", "tracked.txt"]);
    git(&[
        "-c",
        "user.name=Fixture",
        "-c",
        "user.email=fixture@example.invalid",
        "commit",
        "-qm",
        "baseline",
    ]);
    fs::write(tracked, "baseline\nmodified\n").unwrap();
    fs::write(fixture.project.join("untracked.txt"), "new\n").unwrap();
}

fn write_replays(home: &Path) {
    for (index, (_, bytes)) in FIXTURES.iter().enumerate() {
        fs::write(home.join(format!("replay-{index}")), bytes).unwrap();
    }
    let line: &[u8; 100] = b"2026-12-01T12:00:00Z INFO worker completed request method=GET path=/health status=200 duration=1ms\r\n";
    fs::write(home.join("replay-6"), line.repeat(400)).unwrap();
}

fn stream(duration: Duration, soak: Option<&Path>) -> bool {
    use AnyoneRenderResult::{AnyoneDrawn, AnyoneUnchanged};
    let mut load = WorkspaceLoad::new(false);
    write_replays(&load.fixture.home);
    let ids = load.launch(FIXTURES.map(|(kind, _)| kind).into_iter().chain(["shell"]));
    let rt = load.client.workspace.runtime();
    for &(_, core_id) in &ids {
        rt.resize(core_id, TERMINAL).unwrap();
    }
    let (visible, core_id) = ids[0];
    load.visible(visible);
    load.client.snapshot(|s| {
        s.system_mem_total_bytes > 0 && session(s, visible).is_some_and(|s| s.visible)
    });

    let trace_latency = soak.is_none();
    if trace_latency {
        load.probe.trace.lock().unwrap().rows =
            ids[..6].iter().map(|&(id, _)| (id, Vec::new())).collect();
    }
    load.probe.quiet.store(true, Ordering::Relaxed);
    load.client.queued.clear();

    let mut csv = soak.map(|path| {
        let mut csv = BufWriter::new(fs::File::create(path).unwrap());
        writeln!(
            csv,
            "elapsed_seconds,core_phys_footprint_bytes,daemon_phys_footprint_bytes,core_cpu_percent,daemon_cpu_percent"
        ).unwrap();
        csv
    });
    rt.reset_glyphs(128, 32);
    let mut cells =
        vec![MaybeUninit::uninit(); usize::from(TERMINAL.cols) * usize::from(TERMINAL.rows)];
    let start = monotonic() + Duration::from_millis(250);
    let mode = if soak.is_some() { "soak" } else { "stream" };
    for (index, &(_, id)) in ids.iter().enumerate() {
        rt.write(
            id,
            format!(
                "\x1fworkspace-bench:{:.9}:{}:{index}:{mode}\n",
                start.as_secs_f64(),
                duration.as_secs()
            )
            .as_bytes(),
        )
        .unwrap();
    }
    assert!(monotonic() < start);
    sleep_until(start);
    let before = Sample::take(&load);
    let mut previous = before;
    let mut steady = None;
    let mut last = before;
    let mut drawn = 0_u64;
    let mut unchanged = 0_u64;
    let mut minute = 0;
    let seconds = u32::try_from(duration.as_secs()).unwrap();
    let step = Duration::from_secs(1) / FRAME_HZ;
    for second in 0..=seconds {
        if INTERRUPTED.load(Ordering::Relaxed) {
            eprintln!(
                "soak interrupted after {:.1}s; partial CSV retained",
                (monotonic() - start).as_secs_f64()
            );
            return false;
        }
        let boundary = start + Duration::from_secs(u64::from(second));
        sleep_until(boundary);
        if let Some(csv) = &mut csv
            && second % 60 == 0
        {
            last = if second == 0 {
                before
            } else {
                Sample::take(&load)
            };
            last.csv(csv, second, previous);
            previous = last;
            minute = second / 60;
            if minute == 10 {
                steady = Some(last);
            }
        }
        if second == seconds {
            break;
        }
        if soak.is_some() && second % 20 >= 4 {
            continue;
        }
        for frame in 0..FRAME_HZ {
            let due = boundary + step * frame;
            sleep_until(due);
            if monotonic() >= due + step {
                continue;
            }
            match rt.render_frame(core_id, &mut cells, &mut AnyoneFrame::default()) {
                AnyoneDrawn => drawn += 1,
                AnyoneUnchanged => unchanged += 1,
                result => panic!("render failed: {result:?}"),
            }
        }
    }
    let after = if soak.is_some() {
        last
    } else {
        Sample::take(&load)
    };
    assert!(drawn > 0);
    eventually(|| {
        let trace = load.probe.trace.lock().unwrap();
        ids.iter()
            .all(|&(_, core_id)| trace.done.contains(&core_id))
    });
    let mut rates = Vec::new();
    let mut latency = Vec::new();
    let mut expected_rows = Vec::new();
    let active_seconds = duration.as_secs_f64() * if soak.is_some() { 0.2 } else { 1.0 };
    for &(id, _) in &ids {
        let result = load
            .fixture
            .home
            .join(format!("result-{}", model::uuid_text(&id)));
        eventually(|| result.is_file());
        let result = fs::read_to_string(result).unwrap();
        let mut lines = result.lines();
        let (bytes, rows) = pair(lines.next().unwrap());
        let rate = bytes.parse::<f64>().unwrap() / active_seconds / 1e6;
        rates.push(rate);
        let rows: u64 = rows.parse().unwrap();
        expected_rows.push(rows);
        latency.push(
            lines
                .map(|line| {
                    let (count, when) = pair(line);
                    (
                        count.parse::<u64>().unwrap(),
                        Duration::from_secs_f64(when.parse().unwrap()),
                    )
                })
                .collect::<Vec<_>>(),
        );
    }
    assert!(
        rates[..6]
            .iter()
            .all(|&rate| (0.060..=0.064).contains(&rate)),
        "{rates:?}"
    );
    assert!((19.0..=20.0).contains(&rates[6]), "log rate: {}", rates[6]);
    assert!(expected_rows[..6].iter().all(|&count| count > 2));
    load.healthy();
    let interval = Interval::between(before, after);
    println!(
        "{mode}: streams={:.4?} MB/s; log={:.3} MB/s (target 20); frames={drawn} drawn/{unchanged} unchanged",
        &rates[..6],
        rates[6]
    );
    interval.print_cpu(mode);
    after.print_memory(mode);

    if trace_latency {
        eventually(|| {
            let trace = load.probe.trace.lock().unwrap();
            trace
                .rows
                .iter()
                .zip(&expected_rows)
                .all(|((_, history), &count)| {
                    history.last().is_some_and(|&(visible, _)| visible >= count)
                })
        });
        let trace = load.probe.trace.lock().unwrap();
        assert!(
            trace.saw_running_subcall,
            "missing live codex exec under the six working sessions"
        );
        let mut delays = Vec::new();
        for (index, ((_, history), written)) in trace.rows.iter().zip(&latency).enumerate() {
            assert_eq!(written.len() as u64, expected_rows[index] - 1);
            let mut session_delays: Vec<_> = written
                .iter()
                .map(|&(count, at)| {
                    let &(_, delivered) = history
                        .iter()
                        .find(|&&(visible, _)| visible >= count)
                        .unwrap();
                    delivered
                        .checked_sub(at)
                        .expect("snapshot predates the appended row")
                })
                .collect();
            delays.extend_from_slice(&session_delays);
            print_latency(FIXTURES[index].0, &mut session_delays);
        }
        print_latency("combined", &mut delays);
    } else if let Some(steady) = steady.filter(|_| minute > 10) {
        return soak_within_budget(steady.total_memory(), after.total_memory(), minute);
    } else {
        println!("soak growth: need a sample after minute 10 to evaluate < 5%");
    }
    true
}

fn soak_within_budget(start: u64, end: u64, minute: u32) -> bool {
    let pass = u128::from(end) * 100 < u128::from(start) * 105;
    let growth = 100.0 * (end as f64 / start as f64 - 1.0);
    let result = if pass { "PASS < 5%" } else { "FAIL >= 5%" };
    println!("soak growth minute 10 -> {minute}: {growth:+.3}% ({result})");
    pass
}

#[test]
fn soak_fails_at_the_limit_even_if_the_workload_completed() {
    assert!(soak_within_budget(10_000, 10_499, 240));
    assert!(!soak_within_budget(10_000, 10_500, 240));
    assert!(!soak_within_budget(29_672_384, 31_785_920, 240));
}

fn pair(line: &str) -> (&str, &str) {
    line.split_once(' ').unwrap()
}

fn print_latency(name: &str, delays: &mut [Duration]) {
    delays.sort_unstable();
    let ms = |p: usize| delays[(delays.len() * p).div_ceil(100) - 1].as_secs_f64() * 1000.0;
    println!(
        "{name} latency: n={} P50={:.1} ms P95={:.1} ms",
        delays.len(),
        ms(50),
        ms(95)
    );
}

fn cold_transcripts() {
    const FILES: usize = 30;
    const ROWS: usize = 256;
    let mut load = WorkspaceLoad::new(false);
    let id = load.launch(["claude"])[0].0;
    load.client.workspace.close();
    let directory = load
        .fixture
        .home
        .join(".claude/projects/bench")
        .join(model::uuid_text(&id))
        .join("subagents");
    fs::create_dir_all(&directory).unwrap();
    let mut bytes = 0;
    let content = "z".repeat(384);
    for file in 0..FILES {
        let mut writer = BufWriter::new(
            fs::File::create(directory.join(format!("agent-{file}.jsonl"))).unwrap(),
        );
        for i in 0..ROWS {
            let row = serde_json::json!({"type":"assistant","message":{
                "id":format!("cold-{file}-{i}"), "model":"bench-claude",
                "usage":{"input_tokens":100,"output_tokens":1},
                "content":[{"type":"text","text":content}],
            }})
            .to_string();
            writeln!(writer, "{row}").unwrap();
            bytes += row.len() + 1;
        }
        writer.flush().unwrap();
    }
    let start = Instant::now();
    let mut reopened = Client::open_with_daemon(
        &load.fixture.home,
        load.fixture.hydrate(None),
        Some(load.daemon.executable().into()),
    );
    let (_, published, _) = reopened
        .snapshot(|s| session(s, id).is_some_and(|s| s.tokens_output == (FILES * ROWS + 1) as u64));
    println!(
        "cold workspace: {FILES} child transcripts, {bytes} bytes, {} rows, {:.1} ms to full snapshot",
        FILES * ROWS,
        (published - start).as_secs_f64() * 1000.0
    );
}

#[test]
#[ignore = "release workspace + daemon streaming CPU, transcript latency and cold startup"]
fn bench_workspace_streaming_cpu() {
    assert!(stream(Duration::from_secs(10), None));
    cold_transcripts();
    // Run the untouched IO-only test in a fresh process so it has an independent
    // heap and daemon, while retaining the same machine and release build.
    let status = Process::new(std::env::current_exe().unwrap())
        .args(["--exact", LEGACY, "--ignored", "--nocapture"])
        .status()
        .unwrap();
    assert!(status.success());
}

#[test]
#[ignore = "release workspace idle CPU and wakeups; 60 seconds per visibility and sampling mode"]
fn bench_workspace_idle_cpu() {
    let mut load = WorkspaceLoad::new(true);
    let fake_agents = ["pi", "claude", "codex", "agy"];
    let ids = load.launch(fake_agents.into_iter().cycle().take(15));
    load.visible(ids[0].0);
    load.client.snapshot(|s| s.system_mem_total_bytes > 0);
    for (visible, metrics, name) in [
        (true, true, "idle visible with metrics"),
        (true, false, "idle visible without metrics"),
        (false, true, "idle hidden"),
    ] {
        if !visible {
            let request = load.client.workspace.set_visible(ids[0].0, false).unwrap();
            load.client.result(request).unwrap();
            load.window(false);
        }
        let request = load.client.workspace.set_system_metrics(metrics).unwrap();
        load.client.result(request).unwrap();
        load.probe.quiet.store(true, Ordering::Relaxed);
        thread::sleep(Duration::from_secs(10));
        let before = Sample::take(&load);
        thread::sleep(Duration::from_secs(60));
        let after = Sample::take(&load);
        let interval = Interval::between(before, after);
        interval.print_cpu(name);
        interval.print_idle(name);
        after.print_memory(name);
        assert_eq!(interval.disk_written, [0, 0]);
        assert_eq!(interval.logical_writes, [0, 0]);
        load.probe.quiet.store(false, Ordering::Relaxed);
        if !visible || !metrics {
            assert_eq!(
                interval.state_timeouts, 0,
                "idle state thread has a deadline with sampling off"
            );
            assert_eq!(
                interval.state_receives, 0,
                "idle state thread handled work with sampling off"
            );
        }
        load.healthy();
    }
}

// Run alone in Release with the matching signed App. Select the first pi
// terminal in the marked test window during warmup, then leave it visible.
#[test]
#[ignore = "requires ANYONE_BENCH_APP and a visible test window with the first stream selected"]
fn bench_bundled_workspace() {
    let mut load = WorkspaceLoad::new(false);
    write_replays(&load.fixture.home);
    let ids = load.launch(FIXTURES.map(|(kind, _)| kind).into_iter().chain([
        "shell", "claude", "codex", "pi", "agy", "claude", "codex", "pi", "agy",
    ]));
    let seconds = Duration::from_secs;
    let start = monotonic() + seconds(125);
    let duration = 20;
    for (i, &(_, id)) in ids.iter().enumerate() {
        let gate = format!(
            "\x1fworkspace-bench:{:.9}:{duration}:{}:window\n",
            start.as_secs_f64(),
            i.min(7)
        );
        load.client
            .workspace
            .runtime()
            .write(id, gate.as_bytes())
            .unwrap();
    }
    // Drain the setup client's async writes before it relinquishes the PTYs.
    eventually(|| {
        ids.iter().all(|(uuid, _)| {
            load.fixture
                .home
                .join(format!("primed-{}", model::uuid_text(uuid)))
                .exists()
        })
    });
    load.client.workspace.close();
    let app = load.fixture.open_window();
    let pids = [app.0.id() as i32, load.pid];
    println!(
        "window app={} daemon={} home={} first={} (select first pi within 60s)",
        pids[0],
        pids[1],
        load.fixture.home.display(),
        model::uuid_text(&ids[0].0)
    );
    std::io::stdout().flush().unwrap();
    sleep_until(start - seconds(61));
    metrics::window_interval(pids, "15 idle", start - seconds(1));
    sleep_until(start);
    let end = start + seconds(duration);
    metrics::window_interval(pids, "6 streams + log + 8 idle", end);
    sleep_until(end + seconds(4));
    metrics::window_interval(pids, "15 filling", end + seconds(8));
    for (index, &(uuid, _)) in ids.iter().enumerate() {
        let id = model::uuid_text(&uuid);
        assert!(load.fixture.home.join(format!("filled-{id}")).exists());
        if index < 7 {
            let output =
                fs::read_to_string(load.fixture.home.join(format!("result-{id}"))).unwrap();
            let bytes = pair(output.lines().next().unwrap())
                .0
                .parse::<f64>()
                .unwrap();
            let rate = bytes / duration as f64 / 1e6;
            println!("window stream {index} delivered {rate:.4} MB/s");
            let expected = if index == 6 {
                19.0..=20.0
            } else {
                0.060..=0.064
            };
            assert!(expected.contains(&rate));
        }
    }
    metrics::window_interval(pids, "15 settled", end + seconds(23));
}

extern "C" fn stop_soak(_: libc::c_int) {
    INTERRUPTED.store(true, Ordering::Relaxed);
}

#[test]
#[ignore = "run via scripts/soak.sh"]
fn bench_workspace_soak() {
    let minutes: u32 = std::env::var("ANYONE_SOAK_MINUTES")
        .unwrap()
        .parse()
        .unwrap();
    let seconds = minutes
        .checked_mul(60)
        .filter(|&seconds| seconds > 0)
        .unwrap();
    let path = std::env::var_os("ANYONE_SOAK_OUT").expect("set by scripts/soak.sh");
    // SAFETY: this isolated test process installs a handler that only sets an atomic flag.
    unsafe {
        assert_ne!(
            libc::signal(libc::SIGINT, stop_soak as *const () as libc::sighandler_t),
            libc::SIG_ERR
        );
        assert_ne!(
            libc::signal(libc::SIGTERM, stop_soak as *const () as libc::sighandler_t),
            libc::SIG_ERR
        );
    }
    assert!(stream(
        Duration::from_secs(u64::from(seconds)),
        Some(Path::new(&path))
    ));
}

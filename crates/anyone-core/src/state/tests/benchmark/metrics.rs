use super::*;

pub(super) fn monotonic() -> Duration {
    // SAFETY: success initializes the timespec.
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

pub(super) fn sleep_until(deadline: Duration) {
    let delay = deadline.saturating_sub(monotonic());
    if !delay.is_zero() {
        thread::sleep(delay);
    }
}

#[derive(Clone, Copy)]
struct Usage {
    cpu_ticks: u64,
    footprint: u64,
    interrupt_wakes: u64,
    package_wakes: u64,
    pageins: u64,
    disk_read: u64,
    disk_written: u64,
    logical_writes: u64,
}

impl Usage {
    fn of(pid: i32) -> Self {
        let mut info = MaybeUninit::<libc::rusage_info_v4>::uninit();
        // SAFETY: RUSAGE_INFO_V4 selects the matching output layout.
        let raw = unsafe {
            assert_eq!(
                libc::proc_pid_rusage(pid, libc::RUSAGE_INFO_V4, info.as_mut_ptr().cast()),
                0,
                "proc_pid_rusage({pid}): {}",
                std::io::Error::last_os_error()
            );
            info.assume_init()
        };
        Self {
            cpu_ticks: raw.ri_user_time + raw.ri_system_time,
            footprint: raw.ri_phys_footprint,
            interrupt_wakes: raw.ri_interrupt_wkups,
            package_wakes: raw.ri_pkg_idle_wkups,
            pageins: raw.ri_pageins,
            disk_read: raw.ri_diskio_bytesread,
            disk_written: raw.ri_diskio_byteswritten,
            logical_writes: raw.ri_logical_writes,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Sample {
    time: Duration,
    processes: [Usage; 2],
    state_cpu: i64,
    io_cpu: i64,
    state_receives: u64,
    state_timeouts: u64,
    io_callbacks: u64,
}

impl Sample {
    pub(super) fn take(load: &WorkspaceLoad) -> Self {
        let io = load.probe.io_thread.load(Ordering::Relaxed);
        assert_ne!(io, 0, "missing IO thread");
        Self {
            time: monotonic(),
            processes: [Usage::of(std::process::id() as i32), Usage::of(load.pid)],
            state_cpu: thread_cpu_micros(load.state_thread),
            io_cpu: thread_cpu_micros(io),
            state_receives: load.probe.state_receives.load(Ordering::Relaxed),
            state_timeouts: load.probe.state_timeouts.load(Ordering::Relaxed),
            io_callbacks: load.probe.io_callbacks.load(Ordering::Relaxed),
        }
    }

    pub(super) fn total_memory(self) -> u64 {
        self.processes.iter().map(|p| p.footprint).sum()
    }

    pub(super) fn print_memory(self, label: &str) {
        let [core, daemon] = self.processes.map(|p| p.footprint as f64 / 1e6);
        println!(
            "{label} phys_footprint: core={core:.3} MB; daemon={daemon:.3} MB; combined={:.3} MB",
            core + daemon
        );
    }

    pub(super) fn csv(self, out: &mut impl Write, second: u32, previous: Self) {
        let [core, daemon] = self.processes.map(|p| p.footprint);
        if second == 0 {
            writeln!(out, "0,{core},{daemon},,").unwrap();
        } else {
            let [core_cpu, daemon_cpu] = Interval::between(previous, self).cpu;
            writeln!(
                out,
                "{second},{core},{daemon},{core_cpu:.4},{daemon_cpu:.4}"
            )
            .unwrap();
        }
        out.flush().unwrap();
    }
}

pub(super) struct Interval {
    elapsed: f64,
    cpu: [f64; 2],
    state_cpu: f64,
    io_cpu: f64,
    interrupt_wakes: [u64; 2],
    package_wakes: [u64; 2],
    pageins: [u64; 2],
    disk_read: [u64; 2],
    pub(super) disk_written: [u64; 2],
    pub(super) logical_writes: [u64; 2],
    pub(super) state_receives: u64,
    pub(super) state_timeouts: u64,
    io_callbacks: u64,
}

#[allow(deprecated)]
fn cpu_percent(elapsed: f64) -> impl Fn(u64) -> f64 {
    let mut base = libc::mach_timebase_info_data_t { numer: 0, denom: 0 };
    // SAFETY: base is writable storage for the timebase.
    let status = unsafe { libc::mach_timebase_info(&mut base) };
    assert_eq!(status, libc::KERN_SUCCESS);
    move |ticks: u64| {
        100.0 * ticks as f64 * f64::from(base.numer) / f64::from(base.denom) / 1e9 / elapsed
    }
}

// Sample outside the signed App. Do not charge the test driver or the
// synthetic terminal processes to the GUI, or invent per-thread readings.
pub(super) fn window_interval(pids: [i32; 2], label: &str, until: Duration) {
    let start = monotonic();
    assert!(start < until, "missed {label} input gate");
    let before = pids.map(Usage::of);
    let mut peak = 0;
    let after = loop {
        sleep_until(until.min(monotonic() + Duration::from_millis(100)));
        let current = pids.map(Usage::of);
        peak = peak.max(current[0].footprint + current[1].footprint);
        if monotonic() >= until {
            break current;
        }
    };
    let elapsed = (monotonic() - start).as_secs_f64();
    let diff = |get: fn(Usage) -> u64| -> [u64; 2] {
        std::array::from_fn(|i| get(after[i]) - get(before[i]))
    };
    let [app, daemon] = diff(|p| p.cpu_ticks).map(cpu_percent(elapsed));
    let [a, d] = after.map(|p| p.footprint as f64 / 1e6);
    println!(
        "{label} {elapsed:.3}s: app={app:.3}%, daemon={daemon:.3}%, combined={:.3}% (one core); footprint app={a:.2}, daemon={d:.2}, combined={:.2}, sampled peak={:.2} MB; disk read/write bytes [app, daemon] {:?}/{:?}",
        app + daemon,
        a + d,
        peak as f64 / 1e6,
        diff(|p| p.disk_read),
        diff(|p| p.disk_written),
    );
}

impl Interval {
    pub(super) fn between(before: Sample, after: Sample) -> Self {
        let elapsed = (after.time - before.time).as_secs_f64();
        let cpu = cpu_percent(elapsed);
        let diff = |get: fn(Usage) -> u64| {
            std::array::from_fn(|i| get(after.processes[i]) - get(before.processes[i]))
        };
        Self {
            elapsed,
            cpu: diff(|p| p.cpu_ticks).map(cpu),
            state_cpu: 100.0 * (after.state_cpu - before.state_cpu) as f64 / 1e6 / elapsed,
            io_cpu: 100.0 * (after.io_cpu - before.io_cpu) as f64 / 1e6 / elapsed,
            interrupt_wakes: diff(|p| p.interrupt_wakes),
            package_wakes: diff(|p| p.package_wakes),
            pageins: diff(|p| p.pageins),
            disk_read: diff(|p| p.disk_read),
            disk_written: diff(|p| p.disk_written),
            logical_writes: diff(|p| p.logical_writes),
            state_receives: after.state_receives - before.state_receives,
            state_timeouts: after.state_timeouts - before.state_timeouts,
            io_callbacks: after.io_callbacks - before.io_callbacks,
        }
    }

    pub(super) fn print_cpu(&self, label: &str) {
        let [core, daemon] = self.cpu;
        println!(
            "{label} {:.3}s: core={core:.4}%; daemon={daemon:.4}%; combined={:.4}%; state={:.4}%; io={:.4}% (one core)",
            self.elapsed,
            core + daemon,
            self.state_cpu,
            self.io_cpu,
        );
    }

    pub(super) fn print_idle(&self, label: &str) {
        println!(
            "{label} wakeups: [core, daemon] interrupt={:?}, package={:?}; state mailbox={} deadlines={}; IO callbacks={}",
            self.interrupt_wakes,
            self.package_wakes,
            self.state_receives,
            self.state_timeouts,
            self.io_callbacks,
        );
        println!(
            "{label} disk bytes [core, daemon]: read={:?}, written={:?}, logical writes={:?}; pageins={:?}",
            self.disk_read, self.disk_written, self.logical_writes, self.pageins,
        );
    }
}

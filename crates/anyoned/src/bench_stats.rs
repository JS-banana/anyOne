//! Opt-in syscall counters for the two-process streaming benchmark.
//! Build both binaries with ANYONE_BENCH_STATS=1 in a separate target directory.
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

pub const ENABLED: bool = option_env!("ANYONE_BENCH_STATS").is_some();
pub const FILE: &str = "run/bench-stats";
pub const WINDOW: &str = "run/bench-window";

#[derive(Default)]
pub struct Counter {
    calls: AtomicU64,
    successes: AtomicU64,
    bytes: AtomicU64,
}

impl Counter {
    const fn new() -> Self {
        Self {
            calls: AtomicU64::new(0),
            successes: AtomicU64::new(0),
            bytes: AtomicU64::new(0),
        }
    }

    #[inline]
    pub fn record(&self, n: isize) {
        if ENABLED {
            self.calls.fetch_add(1, Relaxed);
            if n > 0 {
                self.successes.fetch_add(1, Relaxed);
                self.bytes.fetch_add(n as u64, Relaxed);
            }
        }
    }

    fn rates(&self, seconds: f64) -> String {
        let calls = self.calls.load(Relaxed);
        let successes = self.successes.load(Relaxed);
        let bytes = self.bytes.load(Relaxed);
        format!(
            "{:.1} calls/s, {:.1} with data/s, {:.0} B/positive call",
            calls as f64 / seconds,
            successes as f64 / seconds,
            bytes as f64 / successes.max(1) as f64
        )
    }
}

pub static PTY_READ: Counter = Counter::new();
pub static SOCKET_READ: Counter = Counter::new();
pub static SOCKET_WRITE: Counter = Counter::new();
pub static OUTPUT: Counter = Counter::new();
static KEVENT_CHANGE: AtomicU64 = AtomicU64::new(0);
static KEVENT_WAIT: AtomicU64 = AtomicU64::new(0);
static KEVENT_READY: AtomicU64 = AtomicU64::new(0);
static KEVENT_TIMEOUT: AtomicU64 = AtomicU64::new(0);

#[inline]
pub fn change() {
    if ENABLED {
        KEVENT_CHANGE.fetch_add(1, Relaxed);
    }
}

#[inline]
pub fn wait(events: i32, can_block: bool) {
    if ENABLED {
        KEVENT_WAIT.fetch_add(1, Relaxed);
        if events > 0 {
            KEVENT_READY.fetch_add(1, Relaxed);
        } else if events == 0 && can_block {
            KEVENT_TIMEOUT.fetch_add(1, Relaxed);
        }
    }
}

pub fn report(seconds: f64) -> String {
    let rate = |n: &AtomicU64| n.load(Relaxed) as f64 / seconds;
    format!(
        "kevent {:.1} wait/s + {:.1} change/s; {:.1} ready returns/s + {:.1} timed waits/s\n\
         PTY read: {}\nsocket read: {}\nsocket write: {}\noutput frames: {}",
        rate(&KEVENT_WAIT),
        rate(&KEVENT_CHANGE),
        rate(&KEVENT_READY),
        rate(&KEVENT_TIMEOUT),
        PTY_READ.rates(seconds),
        SOCKET_READ.rates(seconds),
        SOCKET_WRITE.rates(seconds),
        OUTPUT.rates(seconds)
    )
}

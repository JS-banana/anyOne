use std::{
    thread,
    time::{Duration, Instant},
};

// Leave the deadline, cadence and failure cleanup to the caller.
pub fn until<T>(
    deadline: Instant,
    interval: Duration,
    mut check: impl FnMut() -> Option<T>,
) -> Option<T> {
    loop {
        if let Some(value) = check() {
            return Some(value);
        }
        if Instant::now() >= deadline {
            return None;
        }
        thread::sleep(interval);
    }
}

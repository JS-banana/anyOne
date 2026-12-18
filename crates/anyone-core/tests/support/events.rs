use std::{
    sync::mpsc::{Receiver, RecvTimeoutError},
    time::{Duration, Instant},
};

pub fn until<E, T>(
    rx: &Receiver<E>,
    timeout: Duration,
    mut select: impl FnMut(E) -> Option<T>,
) -> Result<T, RecvTimeoutError> {
    let deadline = Instant::now() + timeout;
    loop {
        let event = rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))?;
        if let Some(value) = select(event) {
            return Ok(value);
        }
    }
}

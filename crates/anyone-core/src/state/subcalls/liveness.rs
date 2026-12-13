use crate::observe::processes::{Image, Liveness};
use std::time::{Duration, Instant};

const UNCERTAINTY_LIMIT: Duration = Duration::from_secs(30);

pub(super) struct Tracking {
    pub image: Option<Image>,
    pub ancestors: Vec<Image>,
    last_alive_ms: i64,
    retry: Option<Retry>,
}

struct Retry {
    until: Instant,
    due: Instant,
    delay: Duration,
}

impl Tracking {
    pub fn new(wall_ms: i64, image: Option<Image>, ancestors: Vec<Image>) -> Self {
        Self {
            image,
            ancestors,
            last_alive_ms: wall_ms,
            retry: None,
        }
    }

    pub fn confirmed(&self) -> bool {
        self.retry.is_none()
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.retry.as_ref().map(|r| r.due)
    }

    pub fn should_check(&self, now: Instant, retry_only: bool) -> bool {
        self.deadline().map_or(!retry_only, |due| due <= now)
    }

    /// Returns the wall-clock end time if observation has finished.
    pub fn update(&mut self, status: Liveness, now: Instant, wall_ms: i64) -> Option<i64> {
        match status {
            Liveness::Alive => {
                self.last_alive_ms = wall_ms;
                self.retry = None;
                None
            }
            Liveness::Ended => {
                // An explicit exit resolves earlier uncertainty. Only expiry
                // of an unconfirmed observation keeps the retry marker.
                self.retry = None;
                Some(wall_ms)
            }
            Liveness::Unconfirmed => {
                let retry = self.retry.get_or_insert(Retry {
                    until: now + UNCERTAINTY_LIMIT,
                    due: now,
                    delay: Duration::from_secs(1),
                });
                if now >= retry.until {
                    return Some(self.last_alive_ms);
                }
                retry.due = (now + retry.delay).min(retry.until);
                retry.delay = (retry.delay * 2).min(Duration::from_secs(8));
                None
            }
        }
    }
}

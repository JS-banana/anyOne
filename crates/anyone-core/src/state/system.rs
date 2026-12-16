use crate::observe::system::{SystemSample, SystemSampler};
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

const INTERVAL: Duration = Duration::from_secs(2);
const HISTORY_LIMIT: usize = 30;

#[derive(Default)]
pub(super) struct Telemetry {
    pub(super) window_visible: bool,
    enabled: bool,
    next_sample: Option<Instant>,
    sampler: SystemSampler,
    pub sample: SystemSample,
    pub cpu_history: VecDeque<f32>,
    #[cfg(test)]
    samples: usize,
}

impl Telemetry {
    pub fn set_visible(&mut self, visible: bool, now: Instant) {
        self.window_visible = visible;
        self.update_sampling(now);
    }

    pub fn set_enabled(&mut self, enabled: bool, now: Instant) {
        self.enabled = enabled;
        self.update_sampling(now);
    }

    fn update_sampling(&mut self, now: Instant) {
        let sampling = self.window_visible && self.enabled;
        if sampling == self.next_sample.is_some() {
            return;
        }
        self.next_sample = sampling.then_some(now);
        self.sampler.reset_baselines();
        self.sample.network = None;
        if !sampling {
            self.cpu_history.clear();
        }
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.next_sample
    }

    pub fn tick(&mut self, now: Instant) -> bool {
        if self.next_sample.is_none_or(|due| now < due) {
            return false;
        }
        self.next_sample = Some(now + INTERVAL);
        #[cfg(test)]
        {
            self.samples += 1;
        }
        let sample = self.sampler.sample();
        self.record(sample);
        true
    }

    fn record(&mut self, sample: SystemSample) {
        if let Some(percent) = sample.cpu_percent {
            if self.cpu_history.len() == HISTORY_LIMIT {
                self.cpu_history.pop_front();
            }
            self.cpu_history.push_back(percent);
        }
        self.sample = sample;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sampling_requires_both_the_preference_and_a_visible_window() {
        let now = Instant::now();
        let later = now + INTERVAL;
        let mut telemetry = Telemetry::default();
        telemetry.set_visible(true, now);
        assert_eq!(telemetry.deadline(), None);
        assert!(!telemetry.tick(later));
        telemetry.set_enabled(true, later);
        assert!(telemetry.tick(later));
        telemetry.set_enabled(true, later);
        assert_eq!(telemetry.deadline(), Some(later + INTERVAL));
        telemetry.set_enabled(false, later);
        assert_eq!(telemetry.deadline(), None);
        assert!(!telemetry.tick(later + INTERVAL));
        telemetry.set_visible(false, later);
        telemetry.set_enabled(true, later);
        assert_eq!(telemetry.deadline(), None);
        assert_eq!(telemetry.samples, 1);
    }

    #[test]
    fn samples_only_when_visible_and_immediately_on_each_reveal() {
        let now = Instant::now();
        let next = now + INTERVAL;
        let later = next + Duration::from_secs(60);
        let mut telemetry = Telemetry::default();
        assert_eq!(telemetry.deadline(), None);
        assert!(!telemetry.tick(now));
        assert_eq!(telemetry.samples, 0);
        telemetry.set_enabled(true, now);

        telemetry.set_visible(true, now);
        assert_eq!(telemetry.deadline(), Some(now));
        assert!(telemetry.tick(now));
        assert_eq!(telemetry.samples, 1);
        telemetry.set_visible(true, now);
        assert!(!telemetry.tick(next - Duration::from_millis(1)));
        assert!(telemetry.tick(next));
        assert_eq!(telemetry.samples, 2);

        telemetry.set_visible(false, next);
        assert_eq!(telemetry.deadline(), None);
        assert!(!telemetry.tick(later));
        assert_eq!(telemetry.samples, 2);
        telemetry.set_visible(true, later);
        assert!(telemetry.tick(later));
        assert_eq!(telemetry.samples, 3);
        assert_eq!(telemetry.sample.cpu_percent, None);
    }

    #[test]
    fn history_starts_over_after_hiding() {
        let now = Instant::now();
        let mut telemetry = Telemetry::default();
        telemetry.set_enabled(true, now);
        telemetry.set_visible(true, now);
        assert!(telemetry.tick(now));
        telemetry.record(SystemSample {
            cpu_percent: Some(42.0),
            ..SystemSample::default()
        });
        assert_eq!(telemetry.cpu_history.len(), 1);
        telemetry.set_visible(false, now + INTERVAL);
        assert!(telemetry.cpu_history.is_empty());

        let revealed = now + Duration::from_secs(60);
        telemetry.set_visible(true, revealed);
        assert!(telemetry.tick(revealed));
        assert!(telemetry.cpu_history.is_empty());
        telemetry.record(SystemSample {
            cpu_percent: Some(17.0),
            ..SystemSample::default()
        });
        assert_eq!(telemetry.cpu_history, [17.0]);
    }

    #[test]
    fn retains_last_thirty_valid_cpu_samples_in_order() {
        let mut telemetry = Telemetry::default();
        for percent in 0..40 {
            telemetry.record(SystemSample {
                cpu_percent: Some(percent as f32),
                ..SystemSample::default()
            });
        }
        telemetry.record(SystemSample::default());
        assert_eq!(
            telemetry.cpu_history.into_iter().collect::<Vec<_>>(),
            (10..40).map(|value| value as f32).collect::<Vec<_>>()
        );
    }
}

use std::time::{Duration, Instant};

#[derive(Default)]
pub struct WakeGuard {
    last_poll: Option<Instant>,
    wake: Option<Instant>,
    baseline: Option<u64>,
}
impl WakeGuard {
    /// True tells the caller to reconnect before sampling.
    pub fn poll(&mut self, now: Instant, expected: Duration, explicit_wake: bool) -> bool {
        let gap = self
            .last_poll
            .replace(now)
            .is_some_and(|last| now.duration_since(last) > expected.saturating_mul(3));
        if gap || explicit_wake {
            self.baseline = None;
            self.wake = Some(now);
            return true;
        }
        false
    }
    pub fn normal_sample(&mut self, counter: u64) -> Option<u64> {
        self.wake = None;
        counter.checked_sub(self.baseline.replace(counter)?)
    }
    pub fn suppress_alerts(&self, now: Instant) -> bool {
        self.wake
            .is_some_and(|wake| now.duration_since(wake) < Duration::from_secs(15))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wake_resets_and_suppresses_until_sample_or_timeout() {
        let mut guard = WakeGuard::default();
        let now = Instant::now();
        let interval = Duration::from_secs(2);
        assert!(!guard.poll(now, interval, false));
        guard.normal_sample(1);
        assert!(!guard.poll(now + 3 * interval, interval, false));
        assert_eq!(guard.normal_sample(3), Some(2));
        let wake = now + 7 * interval;
        assert!(guard.poll(wake, interval, false));
        assert!(guard.suppress_alerts(wake));
        assert_eq!(guard.normal_sample(30), None);
        assert!(!guard.suppress_alerts(wake));
        assert!(guard.poll(wake, interval, true));
        assert!(guard.suppress_alerts(wake + Duration::from_secs(14)));
        assert!(!guard.suppress_alerts(wake + Duration::from_secs(15)));
        assert_eq!(guard.normal_sample(45), None);
    }
}

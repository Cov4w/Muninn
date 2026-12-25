use crate::{config::Config, wake_guard::WakeGuard};
use muninn_protocol::{MetricSnapshot, Usage};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Connected,
    Degraded,
    Reconnecting,
    Offline,
}
pub fn percent(u: &Usage) -> f32 {
    if u.total_bytes == 0 {
        0.
    } else {
        100. * u.used_bytes as f32 / u.total_bytes as f32
    }
}
#[derive(Default)]
struct Limit {
    since: Option<Instant>,
    active: bool,
    notified: Option<Instant>,
}
impl Limit {
    fn check(&mut self, now: Instant, value: f32, high: f32, low: f32, delay: u64) -> bool {
        if value < high {
            self.since = None;
            if value <= low {
                self.active = false
            }
            return false;
        }
        if self.active
            || now.duration_since(*self.since.get_or_insert(now)) < Duration::from_secs(delay)
        {
            return false;
        }
        self.active = true;
        if self
            .notified
            .is_some_and(|t| now.duration_since(t) < Duration::from_secs(300))
        {
            return false;
        }
        self.notified = Some(now);
        true
    }
}

#[derive(Default)]
pub struct Alerts {
    offline: bool,
    limits: HashMap<String, Limit>,
}
impl Alerts {
    pub fn connection(
        &mut self,
        state: State,
        now: Instant,
        wake: &WakeGuard,
    ) -> Option<&'static str> {
        if state != State::Connected {
            for limit in self.limits.values_mut() {
                limit.since = None
            }
        }
        if wake.suppress_alerts(now) {
            return None;
        }
        match state {
            State::Offline if !self.offline => {
                self.offline = true;
                Some("서버 연결 끊김")
            }
            State::Connected if self.offline => {
                self.offline = false;
                Some("서버 연결 복구")
            }
            _ => None,
        }
    }

    pub fn sample(
        &mut self,
        c: &Config,
        s: &MetricSnapshot,
        now: Instant,
        wake: &WakeGuard,
    ) -> (bool, Vec<String>) {
        if wake.suppress_alerts(now) {
            self.limits.clear();
            return (false, vec![]);
        }
        let mut messages = vec![];
        let mut overloaded = false;
        let mut old = std::mem::take(&mut self.limits);
        let mut check = |label: String, value: f32, high: f32, margin: f32, delay, unit: &str| {
            let mut limit = old.remove(&label).unwrap_or_default();
            if limit.check(now, value, high, (high - margin).max(0.), delay) {
                messages.push(format!("{label} {value:.0}{unit}"));
            }
            overloaded |= limit.active || value >= high;
            self.limits.insert(label, limit);
        };
        check("CPU".into(), s.cpu, c.cpu_alert as f32, 10., 30, "%");
        check(
            "RAM".into(),
            percent(&s.memory),
            c.ram_alert as f32,
            10.,
            0,
            "%",
        );
        check(
            "Swap".into(),
            percent(&s.swap),
            c.swap_alert as f32,
            10.,
            0,
            "%",
        );
        if let Some(t) = s.temperature_c {
            check("온도".into(), t, c.temp_alert as f32, 7., 0, "°C")
        }
        for d in &s.disks {
            check(
                format!("Disk {}", d.mount),
                percent(&d.usage),
                c.disk_alert as f32,
                5.,
                0,
                "%",
            )
        }
        for a in &s.agents {
            let high = c.agent_rss_mb_alert as f32;
            check(
                format!("{} ({}) RSS", a.name, a.root_pid),
                a.rss_bytes as f32 / 1048576.,
                high,
                high * 0.1,
                0,
                " MiB",
            );
        }
        (overloaded, messages)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn duration_reset_and_cooldown() {
        let mut l = Limit::default();
        let start = Instant::now();
        let mut at = |t, v| l.check(start + Duration::from_secs(t), v, 90., 80., 30);
        assert!(!at(0, 90.));
        assert!(!at(29, 91.));
        assert!(!at(30, 89.));
        assert!(!at(31, 90.));
        assert!(at(61, 90.));
        assert!(!at(62, 80.));
        assert!(!at(63, 90.));
        assert!(!at(93, 90.));
        assert!(!at(400, 81.));
        assert!(!at(401, 91.));
        assert!(!at(431, 91.));
        assert!(!at(432, 80.));
        assert!(!at(433, 91.));
        assert!(at(463, 91.));
    }
    #[test]
    fn offline_and_recovery_after_wake() {
        let mut a = Alerts::default();
        let mut wake = WakeGuard::default();
        let now = Instant::now();
        wake.poll(now, Duration::from_secs(1), true);
        assert_eq!(a.connection(State::Offline, now, &wake), None);
        let now = now + Duration::from_secs(15);
        assert!(a.connection(State::Offline, now, &wake).is_some());
        assert_eq!(a.connection(State::Reconnecting, now, &wake), None);
        assert_eq!(a.connection(State::Offline, now, &wake), None);
        assert!(a.connection(State::Connected, now, &wake).is_some());
        assert_eq!(a.connection(State::Connected, now, &wake), None);
    }
}

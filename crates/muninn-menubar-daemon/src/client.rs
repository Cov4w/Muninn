use crate::{
    alerts::{Alerts, State},
    config::Config,
    wake_guard::WakeGuard,
};
use muninn_protocol::{
    MetricSnapshot, SamplingMode, WireMessage,
    auth::{AuthError, Session},
    framing::HEARTBEAT_LIVENESS,
};
use std::{
    net::TcpStream,
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

pub struct Update {
    pub state: State,
    pub snapshot: Option<MetricSnapshot>,
    pub overloaded: bool,
    pub messages: Vec<String>,
}

fn backoff(failures: u32) -> Duration {
    Duration::from_secs((2u64 << failures.min(4)).min(30))
}

#[derive(Default)]
struct Client {
    wake: WakeGuard,
    wall: Option<SystemTime>,
    alerts: Alerts,
    failures: u32,
}
impl Client {
    fn woke(&mut self, expected: Duration) -> bool {
        // On macOS the monotonic clock can pause during sleep.
        let wall = SystemTime::now();
        let jump = self
            .wall
            .replace(wall)
            .and_then(|old| wall.duration_since(old).ok())
            .is_some_and(|dt| dt > expected * 3);
        self.wake.poll(Instant::now(), expected, jump)
    }
    fn status(&mut self, state: State) -> Update {
        let messages = self
            .alerts
            .connection(state, Instant::now(), &self.wake)
            .into_iter()
            .map(String::from)
            .collect();
        Update {
            state,
            snapshot: None,
            overloaded: false,
            messages,
        }
    }
    fn connected(
        &mut self,
        c: &Config,
        active: &AtomicBool,
        emit: &impl Fn(Update),
    ) -> Result<(), AuthError> {
        let socket = TcpStream::connect_timeout(&c.server_addr, Duration::from_secs(5))?;
        let mut session = Session::new(socket).client(&c.server_id, &c.device_id, &c.psk)?;
        if self.woke(Duration::from_secs(4)) {
            return Ok(());
        }
        let mut mode = None;
        let mut last = Instant::now();
        let mut beat = last;
        let mut seq = 0;
        let mut degraded = false;
        loop {
            let requested = if active.load(Ordering::Relaxed) {
                SamplingMode::Active2s
            } else {
                SamplingMode::Idle5s
            };
            if mode != Some(requested) {
                session.send(&WireMessage::ClientControl { mode: requested })?;
                mode = Some(requested);
            }
            if beat.elapsed() >= Duration::from_secs(5) {
                seq += 1;
                session.send(&WireMessage::Heartbeat {
                    seq,
                    sent_at_ms: SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_millis() as u64,
                })?;
                beat = Instant::now();
            }
            let ready = session.readable(Duration::from_millis(500))?;
            if self.woke(Duration::from_secs(1)) {
                return Ok(());
            }
            if last.elapsed() >= HEARTBEAT_LIVENESS {
                return Err(AuthError::Deadline);
            }
            if !degraded && last.elapsed() > Duration::from_secs(8) {
                degraded = true;
                emit(self.status(State::Degraded));
            }
            if !ready {
                continue;
            }
            let message = session.receive()?;
            if self.woke(Duration::from_secs(2)) {
                return Ok(());
            }
            match message {
                WireMessage::MetricSnapshot(s) => {
                    last = Instant::now();
                    degraded = false;
                    self.failures = 0;
                    let mut update = self.status(State::Connected);
                    let (overloaded, messages) = self.alerts.sample(c, &s, last, &self.wake);
                    self.wake.normal_sample(s.timestamp_ms);
                    update.messages.extend(messages);
                    update.overloaded = overloaded;
                    update.snapshot = Some(s);
                    emit(update);
                }
                WireMessage::Heartbeat { .. } => {}
                _ => return Err(AuthError::UnexpectedMessage),
            }
        }
    }
}

pub fn run(c: Config, active: &AtomicBool, emit: impl Fn(Update)) {
    let mut client = Client::default();
    loop {
        client.woke(Duration::from_secs(4));
        emit(client.status(State::Reconnecting));
        let result = client.connected(&c, active, &emit);
        if client.woke(Duration::from_secs(4)) || result.is_ok() {
            client.failures = 0;
            continue;
        }
        let delay = backoff(client.failures);
        client.failures = client.failures.saturating_add(1);
        emit(client.status(if client.failures >= 2 {
            State::Offline
        } else {
            State::Degraded
        }));
        for _ in 0..delay.as_secs() {
            thread::sleep(Duration::from_secs(1));
            if client.woke(Duration::from_secs(1)) {
                client.failures = 0;
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    #[test]
    fn exponential_delay() {
        assert_eq!(
            (0..7).map(|i| backoff(i).as_secs()).collect::<Vec<_>>(),
            [2, 4, 8, 16, 30, 30, 30]
        )
    }
    #[test]
    fn controls_and_disconnect() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let config = Config::parse(&format!(
            "server_addr={}\nserver_id=s\ndevice_id=d\npsk_hex={}",
            listener.local_addr().unwrap(),
            "01".repeat(32)
        ))
        .unwrap();
        let worker = thread::spawn(move || {
            let mut session = Session::new(listener.accept().unwrap().0)
                .server("s", |_| Some(&[1; 32]), &Mutex::default())
                .unwrap();
            for mode in [SamplingMode::Idle5s, SamplingMode::Active2s] {
                assert_eq!(
                    session.receive().unwrap(),
                    WireMessage::ClientControl { mode }
                );
                session
                    .send(&WireMessage::MetricSnapshot(Default::default()))
                    .unwrap();
            }
        });
        let active = AtomicBool::new(false);
        assert!(
            Client::default()
                .connected(&config, &active, &|u| {
                    assert_eq!(u.state, State::Connected);
                    active.store(true, Ordering::Relaxed);
                })
                .is_err()
        );
        worker.join().unwrap();
    }
}

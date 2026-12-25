use crate::{
    PROTOCOL_VERSION, WireMessage,
    framing::{self, FRAME_DEADLINE, FrameError, HEARTBEAT_LIVENESS},
};
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;
use std::{
    collections::HashMap,
    io::{self, BufReader, Write},
    net::{IpAddr, TcpStream},
    sync::Mutex,
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;

pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
#[derive(Debug)]
pub enum AuthError {
    Unauthenticated,
    UnexpectedMessage,
    InvalidProof,
    InvalidVersion,
    Deadline,
    Random,
    Blocked,
    Frame(FrameError),
}
impl From<FrameError> for AuthError {
    fn from(value: FrameError) -> Self {
        Self::Frame(value)
    }
}
impl From<io::Error> for AuthError {
    fn from(value: io::Error) -> Self {
        Self::Frame(value.into())
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum AuthState {
    Unauthenticated,
    Authenticated,
}

impl AuthState {
    fn check(&self, msg: &WireMessage) -> Result<(), AuthError> {
        let data = matches!(
            msg,
            WireMessage::ClientControl { .. }
                | WireMessage::MetricSnapshot(_)
                | WireMessage::Heartbeat { .. }
        );
        match (self, data) {
            (Self::Unauthenticated, true) => Err(AuthError::Unauthenticated),
            (Self::Authenticated, false) => Err(AuthError::UnexpectedMessage),
            _ => Ok(()),
        }
    }
}

fn nonce() -> Result<[u8; 32], AuthError> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).map_err(|_| AuthError::Random)?;
    Ok(bytes)
}
pub fn hex(bytes: &[u8; 32]) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(64);
    for b in bytes {
        write!(out, "{b:02x}").unwrap();
    }
    out
}
pub fn decode(s: &str) -> Result<[u8; 32], AuthError> {
    if s.len() != 64 || !s.is_ascii() {
        return Err(AuthError::InvalidProof);
    }
    let mut out = [0; 32];
    for (i, b) in out.iter_mut().enumerate() {
        let pair = &s[i * 2..i * 2 + 2];
        if !pair.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err(AuthError::InvalidProof);
        }
        *b = u8::from_str_radix(pair, 16).map_err(|_| AuthError::InvalidProof)?;
    }
    Ok(out)
}

struct Transcript<'a> {
    server: &'a str,
    device: &'a str,
    server_nonce: [u8; 32],
    client_nonce: [u8; 32],
}
#[derive(Clone, Copy)]
enum Role {
    Client,
    Server,
}
impl Transcript<'_> {
    fn proof(&self, key: &[u8], role: Role) -> Result<[u8; 32], AuthError> {
        if key.len() != 32 || self.server.is_empty() || self.device.is_empty() {
            return Err(AuthError::InvalidProof);
        }
        let mut mac = Hmac::<Sha256>::new_from_slice(key).map_err(|_| AuthError::InvalidProof)?;
        let (domain, first, second) = match role {
            Role::Client => (b"muninn-v1-client", &self.server_nonce, &self.client_nonce),
            Role::Server => (b"muninn-v1-server", &self.client_nonce, &self.server_nonce),
        };
        mac.update(domain);
        // v1 lengths are unsigned big-endian u32 byte counts.
        for field in [
            self.server.as_bytes(),
            self.device.as_bytes(),
            first,
            second,
        ] {
            let len = u32::try_from(field.len()).map_err(|_| AuthError::InvalidProof)?;
            mac.update(&len.to_be_bytes());
            mac.update(field);
        }
        mac.update(&[PROTOCOL_VERSION]);
        Ok(mac.finalize().into_bytes().into())
    }
    fn verify(&self, key: &[u8], role: Role, received: &str) -> Result<(), AuthError> {
        if bool::from(self.proof(key, role)?.ct_eq(&decode(received)?)) {
            Ok(())
        } else {
            Err(AuthError::InvalidProof)
        }
    }
}

/// One connection per handshake. Failed handshakes consume and close the socket.
pub struct Session {
    socket: BufReader<TcpStream>,
    state: AuthState,
    started: Instant,
    last_received: Instant,
}

impl Session {
    pub fn new(socket: TcpStream) -> Self {
        let now = Instant::now();
        Self {
            socket: BufReader::new(socket),
            state: AuthState::Unauthenticated,
            started: now,
            last_received: now,
        }
    }
    pub fn state(&self) -> &AuthState {
        &self.state
    }
    fn remaining(&self) -> Result<Duration, AuthError> {
        let left = match self.state {
            AuthState::Unauthenticated => HANDSHAKE_TIMEOUT.saturating_sub(self.started.elapsed()),
            AuthState::Authenticated => {
                FRAME_DEADLINE.min(HEARTBEAT_LIVENESS.saturating_sub(self.last_received.elapsed()))
            }
        };
        if left.is_zero() {
            Err(AuthError::Deadline)
        } else {
            Ok(left)
        }
    }
    pub fn send(&mut self, msg: &WireMessage) -> Result<(), AuthError> {
        self.state.check(msg)?;
        let bytes = framing::encode(msg)?;
        let mut rest = &bytes[..];
        while !rest.is_empty() {
            let left = self.remaining()?;
            let socket = self.socket.get_mut();
            socket.set_write_timeout(Some(left))?;
            let n = socket.write(rest)?;
            if n == 0 {
                return Err(io::Error::from(io::ErrorKind::WriteZero).into());
            }
            rest = &rest[n..];
        }
        Ok(())
    }
    /// Wait for the first byte without shortening the deadline for a partial frame.
    pub fn readable(&mut self, timeout: Duration) -> Result<bool, AuthError> {
        use std::io::BufRead;
        let left = self.remaining()?.min(timeout);
        if left.is_zero() {
            return Ok(false);
        }
        self.socket.get_ref().set_read_timeout(Some(left))?;
        match self.socket.fill_buf() {
            Ok([]) => Err(io::Error::from(io::ErrorKind::UnexpectedEof).into()),
            Ok(_) => Ok(true),
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                Ok(false)
            }
            Err(e) => Err(e.into()),
        }
    }
    pub fn receive(&mut self) -> Result<WireMessage, AuthError> {
        let left = self.remaining()?;
        let msg = framing::receive(&mut self.socket, left)?;
        self.state.check(&msg)?;
        self.last_received = Instant::now();
        Ok(msg)
    }
    fn finish(mut self) -> Result<Self, AuthError> {
        self.remaining()?;
        self.state = AuthState::Authenticated;
        self.last_received = Instant::now();
        Ok(self)
    }
    pub fn client(mut self, server: &str, device: &str, key: &[u8]) -> Result<Self, AuthError> {
        let WireMessage::AuthChallenge {
            server_id,
            server_nonce_hex,
            protocol_version,
        } = self.receive()?
        else {
            return Err(AuthError::UnexpectedMessage);
        };
        if protocol_version != PROTOCOL_VERSION {
            return Err(AuthError::InvalidVersion);
        }
        if server_id != server {
            return Err(AuthError::InvalidProof);
        }
        let t = Transcript {
            server,
            device,
            server_nonce: decode(&server_nonce_hex)?,
            client_nonce: nonce()?,
        };
        self.send(&WireMessage::AuthClientProof {
            device_id: device.into(),
            client_nonce_hex: hex(&t.client_nonce),
            mac_hex: hex(&t.proof(key, Role::Client)?),
            protocol_version,
        })?;
        let WireMessage::AuthServerProof { mac_hex } = self.receive()? else {
            return Err(AuthError::UnexpectedMessage);
        };
        t.verify(key, Role::Server, &mac_hex)?;
        self.finish()
    }
    pub fn server<'a>(
        self,
        server: &str,
        lookup: impl FnOnce(&str) -> Option<&'a [u8]>,
        limiter: &Mutex<AuthRateLimiter>,
    ) -> Result<Self, AuthError> {
        let ip = self.socket.get_ref().peer_addr()?.ip();
        if limiter.lock().unwrap().blocked(ip, Instant::now()) {
            return Err(AuthError::Blocked);
        }
        let result = self.accept(server, lookup);
        limiter
            .lock()
            .unwrap()
            .record(ip, result.is_ok(), Instant::now());
        result
    }
    fn accept<'a>(
        mut self,
        server: &str,
        lookup: impl FnOnce(&str) -> Option<&'a [u8]>,
    ) -> Result<Self, AuthError> {
        let server_nonce = nonce()?;
        self.send(&WireMessage::AuthChallenge {
            server_id: server.into(),
            server_nonce_hex: hex(&server_nonce),
            protocol_version: PROTOCOL_VERSION,
        })?;
        let WireMessage::AuthClientProof {
            device_id,
            client_nonce_hex,
            mac_hex,
            protocol_version,
        } = self.receive()?
        else {
            return Err(AuthError::UnexpectedMessage);
        };
        if protocol_version != PROTOCOL_VERSION {
            return Err(AuthError::InvalidVersion);
        }
        let key = lookup(&device_id).ok_or(AuthError::InvalidProof)?;
        let t = Transcript {
            server,
            device: &device_id,
            server_nonce,
            client_nonce: decode(&client_nonce_hex)?,
        };
        t.verify(key, Role::Client, &mac_hex)?;
        self.send(&WireMessage::AuthServerProof {
            mac_hex: hex(&t.proof(key, Role::Server)?),
        })?;
        self.finish()
    }
}

#[derive(Default)]
pub struct AuthRateLimiter {
    failures: HashMap<IpAddr, (u8, Instant)>,
}
impl AuthRateLimiter {
    pub fn blocked(&mut self, ip: IpAddr, now: Instant) -> bool {
        if let Some(&(count, last)) = self.failures.get(&ip)
            && count >= 5
        {
            if now.duration_since(last) < Duration::from_secs(60) {
                return true;
            }
            self.failures.remove(&ip);
        }
        false
    }
    pub fn record(&mut self, ip: IpAddr, success: bool, now: Instant) {
        if self.blocked(ip, now) {
            return;
        }
        if success {
            self.failures.remove(&ip);
        } else {
            let entry = self.failures.entry(ip).or_insert((0, now));
            *entry = (entry.0 + 1, now);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SamplingMode;
    use std::{net::TcpListener, thread};
    fn pair() -> (Session, Session) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        (
            Session::new(listener.accept().unwrap().0),
            Session::new(client),
        )
    }
    #[test]
    fn mutual_proof_then_data() {
        let (server, client) = pair();
        let task = thread::spawn(move || {
            let mut session = server
                .server(
                    "linux",
                    |id| (id == "mac").then_some(&[9; 32]),
                    &Mutex::default(),
                )
                .unwrap();
            assert_eq!(session.state(), &AuthState::Authenticated);
            assert!(matches!(
                session.receive(),
                Ok(WireMessage::ClientControl {
                    mode: SamplingMode::Idle5s
                })
            ));
            session
                .send(&WireMessage::MetricSnapshot(Default::default()))
                .unwrap();
        });
        let mut session = client.client("linux", "mac", &[9; 32]).unwrap();
        session
            .send(&WireMessage::ClientControl {
                mode: SamplingMode::Idle5s,
            })
            .unwrap();
        assert!(matches!(
            session.receive(),
            Ok(WireMessage::MetricSnapshot(_))
        ));
        task.join().unwrap();
    }
    #[test]
    fn client_checks_version_and_server_proof() {
        for protocol_version in [1, 2] {
            let (mut server, client) = pair();
            let task = thread::spawn(move || {
                server
                    .send(&WireMessage::AuthChallenge {
                        server_id: "linux".into(),
                        server_nonce_hex: hex(&[1; 32]),
                        protocol_version,
                    })
                    .unwrap();
                if protocol_version == 1 {
                    assert!(matches!(
                        server.receive(),
                        Ok(WireMessage::AuthClientProof { .. })
                    ));
                    server
                        .send(&WireMessage::AuthServerProof {
                            mac_hex: hex(&[0; 32]),
                        })
                        .unwrap();
                }
            });
            let result = client.client("linux", "mac", &[2; 32]);
            assert!(matches!(
                (protocol_version, result),
                (1, Err(AuthError::InvalidProof)) | (2, Err(AuthError::InvalidVersion))
            ));
            task.join().unwrap();
        }
    }
    #[test]
    fn rejects_wrong_psk() {
        let (server, client) = pair();
        let task =
            thread::spawn(move || server.server("linux", |_| Some(&[1; 32]), &Mutex::default()));
        assert!(client.client("linux", "mac", &[2; 32]).is_err());
        assert!(matches!(task.join().unwrap(), Err(AuthError::InvalidProof)));
    }
    #[test]
    fn no_data_before_proof() {
        let (mut server, mut client) = pair();
        for msg in [
            WireMessage::ClientControl {
                mode: SamplingMode::Active2s,
            },
            WireMessage::MetricSnapshot(Default::default()),
            WireMessage::Heartbeat {
                seq: 0,
                sent_at_ms: 1,
            },
        ] {
            assert!(matches!(client.send(&msg), Err(AuthError::Unauthenticated)));
            client
                .socket
                .get_mut()
                .write_all(&framing::encode(&msg).unwrap())
                .unwrap();
            assert!(matches!(server.receive(), Err(AuthError::Unauthenticated)));
        }
        server.started -= HANDSHAKE_TIMEOUT;
        assert!(matches!(server.receive(), Err(AuthError::Deadline)));
    }
    #[test]
    fn proof_binds_role_and_nonce() {
        let mut t = Transcript {
            server: "a",
            device: "bc",
            server_nonce: [1; 32],
            client_nonce: [2; 32],
        };
        let tag = hex(&t.proof(&[3; 32], Role::Client).unwrap());
        assert_eq!(
            tag,
            "50745bec372276faf95a71e06293df40974ccd2f84f8d990c17d2533edafe327"
        );
        assert_eq!(
            hex(&t.proof(&[3; 32], Role::Server).unwrap()),
            "f3ec6a0e78509abb038fdc12d49d58c20f0d4727042c8032c4e0de15119560f8"
        );
        assert!(t.verify(&[3; 32], Role::Server, &tag).is_err());
        t.server_nonce = nonce().unwrap();
        assert!(t.verify(&[3; 32], Role::Client, &tag).is_err());
        assert!(decode(&"+1".repeat(32)).is_err());
    }
    #[test]
    fn limiter_per_ip_and_consecutive() {
        let mut l = AuthRateLimiter::default();
        let now = Instant::now();
        let ip = "127.0.0.1".parse().unwrap();
        l.record(ip, false, now);
        l.record(ip, true, now);
        for _ in 0..5 {
            assert!(!l.blocked(ip, now));
            l.record(ip, false, now);
        }
        assert!(!l.blocked("127.0.0.2".parse().unwrap(), now));
        assert!(l.blocked(ip, now + Duration::from_secs(59)));
        assert!(!l.blocked(ip, now + Duration::from_secs(60)));
    }
}

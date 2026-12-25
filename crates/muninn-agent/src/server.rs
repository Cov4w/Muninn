use crate::{
    bind::{self, Whois},
    collector::Collector,
};
use muninn_protocol::{
    MetricSnapshot, SamplingMode, WireMessage,
    auth::{AuthError, AuthRateLimiter, Session, decode},
};
use std::{
    collections::HashMap,
    fs,
    io::{self, Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    os::unix::{
        fs::{OpenOptionsExt, PermissionsExt},
        net::UnixStream,
    },
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

pub struct Server {
    pub server_id: String,
    pub keys: HashMap<String, [u8; 32]>,
    pub require_tailscale_whois: bool,
    pub allowed_peers: Vec<String>,
}

pub fn load_keys(path: &Path) -> io::Result<HashMap<String, [u8; 32]>> {
    let mut file = fs::File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.permissions().mode() & 0o077 != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "keys file must be private (0600)",
        ));
    }
    let mut raw = String::new();
    file.read_to_string(&mut raw)?;
    let mut keys = HashMap::new();
    for line in raw
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.starts_with('#'))
    {
        let (id, hex) = line.split_once('=').ok_or(io::ErrorKind::InvalidData)?;
        let key = decode(hex).map_err(|_| io::ErrorKind::InvalidData)?;
        if id.trim().is_empty() || keys.insert(id.trim().into(), key).is_some() {
            return Err(io::ErrorKind::InvalidData.into());
        }
    }
    if keys.is_empty() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(keys)
}

fn whois_node(response: &[u8]) -> Option<serde_json::Value> {
    let split = response.windows(4).position(|w| w == b"\r\n\r\n")?;
    let mut headers = std::str::from_utf8(&response[..split]).ok()?.split("\r\n");
    if !headers.next()?.starts_with("HTTP/1.1 200 ") {
        return None;
    }
    let mut body = &response[split + 4..];
    let mut decoded = Vec::new();
    let mut chunked = false;
    let mut length = None;
    for line in headers {
        let (name, value) = line.split_once(':')?;
        if name.eq_ignore_ascii_case("transfer-encoding") {
            if chunked || !value.trim().eq_ignore_ascii_case("chunked") {
                return None;
            }
            chunked = true;
        } else if name.eq_ignore_ascii_case("content-length") {
            if length.is_some() {
                return None;
            }
            length = Some(value.trim().parse::<usize>().ok()?);
        }
    }
    if chunked {
        if length.is_some() {
            return None;
        }
        loop {
            let end = body.windows(2).position(|w| w == b"\r\n")?;
            let n = usize::from_str_radix(std::str::from_utf8(&body[..end]).ok()?, 16).ok()?;
            body = &body[end + 2..];
            decoded.extend_from_slice(body.get(..n)?);
            body = body[n..].strip_prefix(b"\r\n")?;
            if n == 0 {
                if !body.is_empty() {
                    return None;
                }
                break;
            }
        }
        body = &decoded;
    } else if length.is_some_and(|n| n != body.len()) {
        return None;
    }
    let mut response: serde_json::Value = serde_json::from_slice(body).ok()?;
    Some(response.get_mut("Node")?.take())
}
fn allowed(response: &[u8], peers: &[String]) -> bool {
    let Some(node) = whois_node(response) else {
        return false;
    };
    let Some(name) = node["Name"].as_str().filter(|v| !v.is_empty()) else {
        return false;
    };
    peers.iter().any(|p| {
        if p.starts_with("tag:") {
            node["Tags"]
                .as_array()
                .is_some_and(|tags| tags.iter().any(|t| t.as_str() == Some(p)))
        } else {
            p == name || node["StableID"].as_str() == Some(p)
        }
    })
}
impl Whois for Server {
    fn is_allowlisted(&self, peer: SocketAddr) -> io::Result<bool> {
        let mut sock = UnixStream::connect("/var/run/tailscale/tailscaled.sock")?;
        sock.set_read_timeout(Some(Duration::from_secs(2)))?;
        sock.set_write_timeout(Some(Duration::from_secs(2)))?;
        write!(
            sock,
            "GET /localapi/v0/whois?addr={peer} HTTP/1.1\r\nHost: local-tailscaled.sock\r\nConnection: close\r\n\r\n"
        )?;
        let mut response = Vec::new();
        sock.take(131073).read_to_end(&mut response)?;
        Ok(response.len() <= 131072 && allowed(&response, &self.allowed_peers))
    }
}

impl Server {
    fn handle(
        &self,
        socket: TcpStream,
        limiter: &Mutex<AuthRateLimiter>,
        mut collect: impl FnMut() -> io::Result<MetricSnapshot>,
    ) -> Result<(), AuthError> {
        let peer = socket.peer_addr()?;
        bind::check_peer(peer, self.require_tailscale_whois, Some(self))
            .map_err(|_| AuthError::Blocked)?;
        let mut session = Session::new(socket).server(
            &self.server_id,
            |id| self.keys.get(id).map(|k| k.as_slice()),
            limiter,
        )?;
        let mut interval = Duration::from_secs(5);
        let mut last = None;
        loop {
            let now = Instant::now();
            if last.is_none_or(|t| now.duration_since(t) >= interval) {
                session.send(&WireMessage::MetricSnapshot(collect()?))?;
                last = Some(now);
            }
            if !session.readable(interval.saturating_sub(last.unwrap().elapsed()))? {
                continue;
            }
            match session.receive()? {
                WireMessage::ClientControl { mode } => {
                    interval = Duration::from_secs(match mode {
                        SamplingMode::Active2s => 2,
                        SamplingMode::Idle5s => 5,
                    })
                }
                beat @ WireMessage::Heartbeat { .. } => session.send(&beat)?,
                _ => return Err(AuthError::UnexpectedMessage),
            }
        }
    }
    pub fn run(self, listener: TcpListener) -> io::Result<()> {
        let server = Arc::new(self);
        let limiter = Arc::new(Mutex::new(AuthRateLimiter::default()));
        let count = Arc::new(AtomicUsize::new(0));
        for socket in listener.incoming() {
            let socket = socket?;
            if count.load(Ordering::Relaxed) >= 4 {
                continue;
            }
            count.fetch_add(1, Ordering::Relaxed);
            let count = count.clone();
            let server = server.clone();
            let limiter = limiter.clone();
            thread::Builder::new().spawn(move || {
                let mut collector = Collector::default();
                let _ = server.handle(socket, &limiter, || collector.collect(Path::new("/")));
                count.fetch_sub(1, Ordering::Relaxed);
            })?;
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn private_keys_reject_duplicates_and_bad_hex() {
        let path = std::env::temp_dir().join(format!("muninn-keys-{}", std::process::id()));
        let mut file = fs::File::options()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .unwrap();
        let line = format!("mac={}\n", "ac".repeat(32));
        file.write_all(line.as_bytes()).unwrap();
        assert_eq!(load_keys(&path).unwrap()["mac"], [0xac; 32]);
        file.write_all(line.as_bytes()).unwrap();
        assert!(load_keys(&path).is_err());
        fs::write(&path, "mac=xyz").unwrap();
        assert!(load_keys(&path).is_err());
        fs::write(&path, line).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(load_keys(&path).is_err());
        fs::remove_file(path).unwrap();
    }
    #[test]
    fn whois_requires_exact_identity() {
        let body = r#"{"Node":{"Name":"mac.example.","Tags":["tag:mac"]}}"#;
        let response = format!(
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{body}\r\n0\r\n\r\n",
            body.len()
        );
        assert!(allowed(response.as_bytes(), &["tag:mac".into()]));
        assert!(allowed(response.as_bytes(), &["mac.example.".into()]));
        assert!(!allowed(response.as_bytes(), &["mac".into()]));
        assert!(!allowed(
            response.replace("200", "403").as_bytes(),
            &["tag:mac".into()]
        ));
        assert!(!allowed(response.trim().as_bytes(), &["tag:mac".into()]));
    }
    #[test]
    fn loopback_switches_interval() {
        let listener = bind::bind("127.0.0.1:0".parse().unwrap(), true).unwrap();
        let addr = listener.local_addr().unwrap();
        let server = Server {
            server_id: "linux".into(),
            keys: HashMap::from([("mac".into(), [9; 32])]),
            require_tailscale_whois: false,
            allowed_peers: vec![],
        };
        let worker = thread::spawn(move || {
            server.handle(listener.accept().unwrap().0, &Mutex::default(), || {
                Ok(MetricSnapshot::default())
            })
        });
        let mut client = Session::new(TcpStream::connect(addr).unwrap())
            .client("linux", "mac", &[9; 32])
            .unwrap();
        assert!(matches!(
            client.receive(),
            Ok(WireMessage::MetricSnapshot(_))
        ));
        let now = Instant::now();
        client
            .send(&WireMessage::ClientControl {
                mode: SamplingMode::Active2s,
            })
            .unwrap();
        let beat = WireMessage::Heartbeat {
            seq: 1,
            sent_at_ms: 2,
        };
        client.send(&beat).unwrap();
        assert_eq!(client.receive().unwrap(), beat);
        assert!(matches!(
            client.receive(),
            Ok(WireMessage::MetricSnapshot(_))
        ));
        assert!((1.5..4.5).contains(&now.elapsed().as_secs_f32()));
        client
            .send(&WireMessage::ClientControl {
                mode: SamplingMode::Idle5s,
            })
            .unwrap();
        assert!(!client.readable(Duration::from_millis(2500)).unwrap());
        assert!(matches!(
            client.receive(),
            Ok(WireMessage::MetricSnapshot(_))
        ));
        drop(client);
        assert!(worker.join().unwrap().is_err());
    }
}

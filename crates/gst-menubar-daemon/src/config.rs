use gst_protocol::auth::{decode, hex};
use std::{
    collections::HashMap,
    fs,
    io::{self, Read, Write},
    net::SocketAddr,
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::Path,
};

pub struct Config {
    pub server_addr: SocketAddr,
    pub server_id: String,
    pub device_id: String,
    pub psk: [u8; 32],
    pub cpu_alert: u8,
    pub ram_alert: u8,
    pub swap_alert: u8,
    pub disk_alert: u8,
    pub temp_alert: u8,
    pub agent_rss_mb_alert: u64,
}
fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "invalid gear-server-trace config",
    )
}
impl Config {
    pub fn load(path: &Path) -> io::Result<Self> {
        let mut f = fs::File::options()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(path)?;
        let meta = f.metadata()?;
        if !meta.is_file() || meta.permissions().mode() & 0o077 != 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "config.txt must be private (0600)",
            ));
        }
        let mut raw = String::new();
        f.read_to_string(&mut raw)?;
        Self::parse(&raw)
    }
    pub fn parse(raw: &str) -> io::Result<Self> {
        let mut map = HashMap::new();
        for s in raw
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
        {
            let (name, v) = s.split_once('=').ok_or_else(invalid)?;
            if v.trim().is_empty() || map.insert(name.trim(), v.trim()).is_some() {
                return Err(invalid());
            }
        }
        let mut required = |name| map.remove(name).ok_or_else(invalid);
        let server_addr = required("server_addr")?
            .parse::<SocketAddr>()
            .map_err(|_| invalid())?;
        let server_id = required("server_id")?.into();
        let device_id = required("device_id")?.into();
        let psk = decode(required("psk_hex")?).map_err(|_| invalid())?;
        let mut threshold = |name, default, max| {
            map.remove(name)
                .unwrap_or(default)
                .parse::<u8>()
                .ok()
                .filter(|v| (1..=max).contains(v))
                .ok_or_else(invalid)
        };
        let cfg = Self {
            server_addr,
            server_id,
            device_id,
            psk,
            cpu_alert: threshold("cpu_alert", "90", 100)?,
            ram_alert: threshold("ram_alert", "90", 100)?,
            swap_alert: threshold("swap_alert", "80", 100)?,
            disk_alert: threshold("disk_alert", "90", 100)?,
            temp_alert: threshold("temp_alert", "85", 150)?,
            agent_rss_mb_alert: map
                .remove("agent_rss_mb_alert")
                .unwrap_or("4096")
                .parse()
                .map_err(|_| invalid())?,
        };
        if !map.is_empty()
            || server_addr.ip().is_unspecified()
            || server_addr.port() == 0
            || !(1..=u64::MAX >> 20).contains(&cfg.agent_rss_mb_alert)
        {
            return Err(invalid());
        }
        Ok(cfg)
    }
    pub fn save(&self, path: &Path) -> io::Result<()> {
        let data = format!(
            "server_addr={}\nserver_id={}\ndevice_id={}\npsk_hex={}\ncpu_alert={}\nram_alert={}\nswap_alert={}\ndisk_alert={}\ntemp_alert={}\nagent_rss_mb_alert={}\n",
            self.server_addr,
            self.server_id,
            self.device_id,
            hex(&self.psk),
            self.cpu_alert,
            self.ram_alert,
            self.swap_alert,
            self.disk_alert,
            self.temp_alert,
            self.agent_rss_mb_alert
        );
        Self::parse(&data)?;
        fs::create_dir_all(path.parent().ok_or_else(invalid)?)?;
        let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
        let mut file = fs::File::options()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&tmp)?;
        let result = file
            .write_all(data.as_bytes())
            .and_then(|_| fs::rename(&tmp, path));
        if result.is_err() {
            let _ = fs::remove_file(tmp);
        }
        result
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn private_roundtrip() {
        let data = format!(
            "server_addr=127.0.0.1:19480\nserver_id=server\ndevice_id=mac\npsk_hex={}\ncpu_alert=94",
            "ab".repeat(32)
        );
        let c = Config::parse(&data).unwrap();
        let path = std::env::temp_dir().join(format!("gst-{}.txt", std::process::id()));
        c.save(&path).unwrap();
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let loaded = Config::load(&path).unwrap();
        assert_eq!(
            (loaded.cpu_alert, loaded.swap_alert, loaded.psk),
            (94, 80, [0xab; 32])
        );
        fs::remove_file(path).unwrap();
        assert!(Config::parse(&data.replace("=94", "=102")).is_err());
        assert!(Config::parse(&data.replace("abab", "xx")).is_err());
    }
}

use crate::agent_tree::{Process, ProcessKey, aggregate};
use muninn_protocol::{Disk, MetricSnapshot, Network, Usage};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{self, Read},
    path::Path,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

#[derive(Default)]
pub struct Collector {
    boot: String,
    cpu: (u64, u64),
    net: (u64, u64),
    last: Option<Instant>,
    processes: HashMap<ProcessKey, u64>,
}

fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}
fn number(s: Option<&str>) -> io::Result<u64> {
    s.and_then(|v| v.parse().ok()).ok_or_else(invalid)
}

fn cpu(stat: &str) -> io::Result<(u64, u64)> {
    let mut fields = stat.lines().next().ok_or_else(invalid)?.split_whitespace();
    if fields.next() != Some("cpu") {
        return Err(invalid());
    }
    // Guest time is already included in user and nice.
    let mut total = 0u64;
    let mut idle = 0;
    for i in 0..8 {
        let Some(field) = fields.next() else {
            if i < 4 {
                return Err(invalid());
            }
            break;
        };
        let n = number(Some(field))?;
        total = total.checked_add(n).ok_or_else(invalid)?;
        if matches!(i, 3 | 4) {
            idle += n
        }
    }
    Ok((total, idle))
}

fn memory(info: &str) -> io::Result<(Usage, Usage)> {
    let bytes = |key: &str| {
        number(
            info.lines()
                .find_map(|s| s.strip_prefix(key))
                .and_then(|v| v.split_whitespace().next()),
        )?
        .checked_mul(1024)
        .ok_or_else(invalid)
    };
    let usage = |total, free| -> io::Result<Usage> {
        let total_bytes = bytes(total)?;
        Ok(Usage {
            total_bytes,
            used_bytes: total_bytes.saturating_sub(bytes(free)?),
        })
    };
    Ok((
        usage("MemTotal:", "MemAvailable:")?,
        usage("SwapTotal:", "SwapFree:")?,
    ))
}

fn network(dev: &str) -> io::Result<(u64, u64)> {
    let mut rx = 0u64;
    let mut tx = 0u64;
    for (name, row) in dev.lines().filter_map(|l| l.split_once(':')) {
        if name.trim() == "lo" {
            continue;
        }
        let mut cols = row.split_whitespace();
        rx = rx.saturating_add(number(cols.next())?);
        tx = tx.saturating_add(number(cols.nth(7))?);
    }
    Ok((rx, tx))
}

#[cfg(target_os = "linux")]
fn capacity(path: &Path) -> Option<(u64, Usage)> {
    let name = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()).ok()?;
    let mut out = std::mem::MaybeUninit::uninit();
    // statvfs initializes the output only on success.
    if unsafe { libc::statvfs(name.as_ptr(), out.as_mut_ptr()) } != 0 {
        return None;
    }
    let v = unsafe { out.assume_init() };
    Some((
        v.f_fsid as u64,
        Usage {
            total_bytes: (v.f_blocks as u64).saturating_mul(v.f_frsize as u64),
            used_bytes: (v.f_blocks.saturating_sub(v.f_bfree) as u64)
                .saturating_mul(v.f_frsize as u64),
        },
    ))
}
#[cfg(not(target_os = "linux"))]
fn capacity(_: &Path) -> Option<(u64, Usage)> {
    None
}

fn disks(root: &Path, mounts: &str, stat: impl Fn(&Path) -> Option<(u64, Usage)>) -> Vec<Disk> {
    let mut seen = HashSet::new();
    let mut devices = HashSet::new();
    let mut result = Vec::new();
    for line in mounts.lines() {
        let mut fields = line.split_whitespace();
        let (Some(device), Some(mount), Some(kind)) = (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        if matches!(
            kind,
            "tmpfs"
                | "devtmpfs"
                | "proc"
                | "sysfs"
                | "overlay"
                | "squashfs"
                | "cgroup"
                | "cgroup2"
                | "debugfs"
                | "tracefs"
                | "securityfs"
                | "pstore"
                | "autofs"
                | "mqueue"
                | "hugetlbfs"
                | "devpts"
                | "fusectl"
                | "configfs"
                | "bpf"
                | "ramfs"
                | "nsfs"
                | "binfmt_misc"
                | "efivarfs"
        ) || kind.starts_with("fuse.")
            || devices.contains(device)
        {
            continue;
        }
        let mount = mount
            .replace("\\040", " ")
            .replace("\\011", "\t")
            .replace("\\012", "\n")
            .replace("\\134", "\\");
        if let Some((id, usage)) = stat(&root.join(mount.trim_start_matches('/')))
            && usage.total_bytes > 0
            && (id == 0 || seen.insert(id))
        {
            devices.insert(device);
            result.push(Disk { mount, usage });
        }
    }
    result
}

fn temperature(class: &Path) -> Option<f32> {
    let read = |path| {
        fs::read_to_string(path)
            .ok()?
            .trim()
            .parse::<i32>()
            .ok()
            .map(|v| v as f32 / 1000.)
    };
    let mut best = None;
    for d in fs::read_dir(class.join("hwmon"))
        .into_iter()
        .flatten()
        .flatten()
    {
        if !d.file_name().as_encoded_bytes().starts_with(b"hwmon") {
            continue;
        }
        let Ok(name) = fs::read_to_string(d.path().join("name")) else {
            continue;
        };
        let Some(rank) = ["coretemp", "k10temp", "zenpower", "acpitz"]
            .iter()
            .position(|&n| n == name.trim())
        else {
            continue;
        };
        for f in fs::read_dir(d.path()).into_iter().flatten().flatten() {
            let name = f.file_name();
            let name = name.to_string_lossy();
            if name.starts_with("temp")
                && name.ends_with("_input")
                && let Some(t) = read(f.path())
                && best.is_none_or(|(r, v)| rank < r || (rank == r && t > v))
            {
                best = Some((rank, t))
            }
        }
    }
    best.map(|(_, t)| t).or_else(|| {
        fs::read_dir(class.join("thermal"))
            .ok()?
            .flatten()
            .filter(|d| {
                d.file_name()
                    .as_encoded_bytes()
                    .starts_with(b"thermal_zone")
            })
            .filter_map(|d| read(d.path().join("temp")))
            .max_by(f32::total_cmp)
    })
}

fn process(path: &Path, pid: u32, boot: &str, page: u64) -> Option<Process> {
    let stat = || {
        let raw = fs::read(path.join("stat")).ok()?;
        let mut fields = std::str::from_utf8(&raw[raw.iter().rposition(|&b| b == b')')? + 1..])
            .ok()?
            .split_whitespace();
        let ppid = fields.nth(1)?.parse().ok()?;
        let user = fields.nth(9)?.parse::<u64>().ok()?;
        let ticks = user.checked_add(fields.next()?.parse().ok()?)?;
        let start = fields.nth(6)?.parse().ok()?;
        Some((ppid, ticks, start))
    };
    let (ppid, cpu_ticks, starttime_ticks) = stat()?;
    if pid == 2 || ppid == 2 {
        return None;
    }
    let mut cmdline = Vec::new();
    fs::File::open(path.join("cmdline"))
        .ok()?
        .take(4096)
        .read_to_end(&mut cmdline)
        .ok()?;
    if cmdline.is_empty() {
        return None;
    }
    let rss_bytes = fs::read_to_string(path.join("statm"))
        .ok()?
        .split_whitespace()
        .nth(1)?
        .parse::<u64>()
        .ok()?
        .checked_mul(page)?;
    let (parent, _, start) = stat()?;
    if start != starttime_ticks || parent != ppid {
        return None;
    }
    Some(Process {
        key: ProcessKey {
            boot_id: boot.into(),
            pid,
            starttime_ticks,
        },
        ppid,
        cmdline,
        cpu_ticks,
        rss_bytes,
    })
}

impl Collector {
    pub fn collect(&mut self, root: &Path) -> io::Result<MetricSnapshot> {
        self.sample(root, Instant::now(), capacity)
    }
    fn sample(
        &mut self,
        root: &Path,
        now: Instant,
        stat: impl Fn(&Path) -> Option<(u64, Usage)>,
    ) -> io::Result<MetricSnapshot> {
        let proc = root.join("proc");
        let read = |file: &str| fs::read_to_string(proc.join(file));
        let boot_id = read("sys/kernel/random/boot_id")?.trim().to_owned();
        if boot_id.is_empty() {
            return Err(invalid());
        }
        let uptime = read("uptime")?
            .split_whitespace()
            .next()
            .ok_or_else(invalid)?
            .parse::<f64>()
            .map_err(|_| invalid())?;
        if !uptime.is_finite() || uptime < 0. {
            return Err(invalid());
        }
        let (memory, swap) = memory(&read("meminfo")?)?;
        let counts = cpu(&read("stat")?)?;
        let net = network(&read("net/dev")?)?;
        let disks = disks(root, &read("mounts")?, stat);
        let temperature_c = temperature(&root.join("sys/class"));
        let hz = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
        let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
        if hz <= 0 || page <= 0 {
            return Err(io::Error::last_os_error());
        }
        let processes: Vec<_> = fs::read_dir(proc)?
            .flatten()
            .filter_map(|d| {
                process(
                    &d.path(),
                    d.file_name().to_str()?.parse().ok()?,
                    &boot_id,
                    page as u64,
                )
            })
            .collect();
        let elapsed = self
            .last
            .filter(|_| self.boot == boot_id)
            .map_or(0., |last| now.duration_since(last).as_secs_f64());
        let delta = counts.0.saturating_sub(self.cpu.0);
        let cpu = if elapsed > 0. && delta > 0 {
            100. * delta.saturating_sub(counts.1.saturating_sub(self.cpu.1)) as f32 / delta as f32
        } else {
            0.
        };
        let rate = |n: u64, p| {
            if elapsed > 0. {
                (n.saturating_sub(p) as f64 / elapsed) as u64
            } else {
                0
            }
        };
        let network = Network {
            rx_bytes_per_sec: rate(net.0, self.net.0),
            tx_bytes_per_sec: rate(net.1, self.net.1),
        };
        let agents = aggregate(
            &processes,
            &mut self.processes,
            (elapsed * hz as f64).round() as u64,
            (uptime * hz as f64) as u64,
            hz as u64,
        );
        self.last = Some(now);
        self.boot.clone_from(&boot_id);
        self.net = net;
        self.cpu = counts;
        Ok(MetricSnapshot {
            timestamp_ms: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64,
            boot_id,
            uptime_secs: uptime as u64,
            cpu: cpu.clamp(0., 100.),
            memory,
            swap,
            disks,
            temperature_c,
            network,
            agents,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn linux_fixture() {
        let root = std::env::temp_dir().join(format!("muninn-fixture-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let put = |path: &str, s: &str| {
            let path = root.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, s).unwrap()
        };
        put("proc/sys/kernel/random/boot_id", "boot1\n");
        put("proc/uptime", "102.45 44.00");
        put("proc/stat", "cpu 10 0 10 80 0 0 0 0 2\n");
        put(
            "proc/meminfo",
            "MemTotal: 32 kB\nMemAvailable: 12 kB\nSwapTotal: 10 kB\nSwapFree: 4 kB",
        );
        put("proc/net/dev", "eth0: 1 0 0 0 0 0 0 0 2");
        put(
            "proc/mounts",
            "tmpfs /tmp tmpfs\nfoo /test fuse.sshfs\nd1 / ext4\nd2 /copy ext4\nd1 /bind ext4",
        );
        put(
            "proc/45/stat",
            "45 (test ) () task) S 1 0 0 0 0 0 0 0 0 0 18 2 0 0 0 0 0 0 100",
        );
        put("proc/45/statm", "42 3");
        put("proc/45/cmdline", "codex\0");
        let mut c = Collector::default();
        let now = Instant::now();
        let stat = |p: &Path| {
            assert!(p == root || p == root.join("copy"));
            Some((
                10,
                Usage {
                    total_bytes: 50,
                    used_bytes: 12,
                },
            ))
        };
        let s = c.sample(&root, now, stat).unwrap();
        assert_eq!((&*s.boot_id, s.uptime_secs, s.cpu), ("boot1", 102, 0.));
        assert_eq!(s.memory.used_bytes, 20 * 1024);
        assert_eq!(s.swap.used_bytes, 6 * 1024);
        assert_eq!(s.disks.len(), 1);
        assert_eq!(s.disks[0].mount, "/");
        assert_eq!(s.temperature_c, None);
        assert_eq!(s.network, Network::default());
        assert_eq!(s.agents[0].root_pid, 45);
        assert_eq!(
            s.agents[0].rss_bytes,
            3 * unsafe { libc::sysconf(libc::_SC_PAGESIZE) } as u64
        );
        put("sys/class/thermal/thermal_zone0/temp", "42000");
        assert_eq!(temperature(&root.join("sys/class")), Some(42.));
        put("sys/class/hwmon/hwmon0/name", "acpitz");
        put("sys/class/hwmon/hwmon0/temp1_input", "50000");
        put("sys/class/hwmon/hwmon1/name", "coretemp");
        put("sys/class/hwmon/hwmon1/temp2_input", "43500");
        put(
            "proc/net/dev",
            "eth0: 11 0 0 0 0 0 0 0 22\nlo: 999 0 0 0 0 0 0 0 999\nwlan: 4 0 0 0 0 0 0 0 6",
        );
        put("proc/stat", "cpu 35 0 10 155 0 0 0 0 10");
        let s = c
            .sample(&root, now + std::time::Duration::from_secs(2), stat)
            .unwrap();
        assert_eq!(s.cpu, 25.);
        assert_eq!(s.temperature_c, Some(43.5));
        assert_eq!(
            s.network,
            Network {
                rx_bytes_per_sec: 7,
                tx_bytes_per_sec: 13
            }
        );
        fs::remove_dir_all(root).unwrap();
    }
}

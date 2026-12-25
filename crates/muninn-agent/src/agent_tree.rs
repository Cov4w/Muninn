use muninn_protocol::AgentGroupMetrics;
use std::collections::HashMap;

#[derive(Debug, Clone, Hash, PartialEq, Eq)]
pub struct ProcessKey {
    pub boot_id: String,
    pub pid: u32,
    pub starttime_ticks: u64,
}

pub struct Process {
    pub key: ProcessKey,
    pub ppid: u32,
    pub cmdline: Vec<u8>,
    pub cpu_ticks: u64,
    pub rss_bytes: u64,
}

fn classify(name: &str) -> Option<&'static str> {
    match name {
        "claude" | "claude-code" => Some("claude"),
        "codex" => Some("codex"),
        "gemini" | "gemini-cli" | "antigravity" => Some("gemini"),
        "opencode" => Some("opencode"),
        "cursor" => Some("cursor"),
        "orca" | "orcad" => Some("orca"),
        "ollama" | "vllm" | "llama-server" => Some("ollama"),
        _ => None,
    }
}
fn agent(cmdline: &[u8]) -> Option<&'static str> {
    let mut args = cmdline[..cmdline.len().min(4096)]
        .split(|&b| b == 0)
        .filter_map(|b| std::str::from_utf8(b).ok());
    let exe = args.next()?.rsplit('/').next()?;
    if exe == "node" || exe == "python" || exe.starts_with("python3") {
        return args
            .flat_map(|a| a.split('/'))
            .find_map(|part| classify(part.split('.').next()?));
    }
    classify(exe)
}

fn root<'a>(
    mut p: &'a Process,
    tree: &HashMap<u32, &'a Process>,
) -> Option<(&'a Process, &'static str)> {
    // Bound traversal even if a snapshot contains a parent cycle.
    for _ in 0..tree.len() {
        if let Some(name) = agent(&p.cmdline) {
            return Some((p, name));
        }
        if p.ppid <= 1 {
            return None;
        }
        let parent = *tree.get(&p.ppid)?;
        if parent.key.boot_id != p.key.boot_id || parent.key.starttime_ticks > p.key.starttime_ticks
        {
            return None;
        }
        p = parent;
    }
    None
}

/// elapsed_ticks is wall time in clock ticks. One fully busy core is 100%.
pub fn aggregate(
    processes: &[Process],
    previous: &mut HashMap<ProcessKey, u64>,
    elapsed_ticks: u64,
    uptime_ticks: u64,
    hz: u64,
) -> Vec<AgentGroupMetrics> {
    let tree: HashMap<_, _> = processes
        .iter()
        .filter(|p| p.key.pid != 2 && p.ppid != 2 && !p.cmdline.is_empty())
        .map(|p| (p.key.pid, p))
        .collect();
    let mut groups = HashMap::new();
    let mut next = HashMap::new();
    for &p in tree.values() {
        let Some((owner, name)) = root(p, &tree) else {
            continue;
        };
        let group = groups
            .entry(owner.key.pid)
            .or_insert_with(|| AgentGroupMetrics {
                name: name.into(),
                root_pid: owner.key.pid,
                runtime_secs: uptime_ticks
                    .saturating_sub(owner.key.starttime_ticks)
                    .checked_div(hz)
                    .unwrap_or_default(),
                ..Default::default()
            });
        if elapsed_ticks > 0
            && let Some(&last) = previous.get(&p.key)
        {
            group.cpu_percent +=
                100.0 * p.cpu_ticks.saturating_sub(last) as f64 / elapsed_ticks as f64;
        }
        next.insert(p.key.clone(), p.cpu_ticks);
        group.process_count += 1;
        group.rss_bytes = group.rss_bytes.saturating_add(p.rss_bytes);
    }
    *previous = next;
    let mut result: Vec<_> = groups.into_values().collect();
    result.sort_by_key(|g| g.root_pid);
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    fn process(pid: u32, ppid: u32, cmd: &str) -> Process {
        Process {
            key: ProcessKey {
                boot_id: "boot".into(),
                pid,
                starttime_ticks: pid.into(),
            },
            ppid,
            cmdline: cmd.into(),
            cpu_ticks: 10,
            rss_bytes: 20,
        }
    }
    #[test]
    fn reuse_resets_delta() {
        let mut p = [process(10, 1, "claude")];
        let mut prev = HashMap::new();
        aggregate(&p, &mut prev, 100, 1000, 100);
        p[0].cpu_ticks = 50;
        assert_eq!(aggregate(&p, &mut prev, 100, 1000, 100)[0].cpu_percent, 40.);
        p[0].key.starttime_ticks += 1;
        p[0].cpu_ticks = 100;
        assert_eq!(aggregate(&p, &mut prev, 100, 1000, 100)[0].cpu_percent, 0.);
    }
    #[test]
    fn nearest_only() {
        let mut p = [
            process(10, 1, "orca"),
            process(11, 10, "/bin/node\0/pkg/@openai/codex/bin/codex.js"),
            process(12, 11, "cargo"),
        ];
        let mut prev = HashMap::new();
        aggregate(&p, &mut prev, 100, 1000, 100);
        p[2].cpu_ticks += 30;
        let groups = aggregate(&p, &mut prev, 100, 1000, 100);
        assert_eq!(groups.len(), 2);
        assert_eq!((groups[0].rss_bytes, groups[0].cpu_percent), (20, 0.));
        assert_eq!(groups[1].name, "codex");
        assert_eq!((groups[1].rss_bytes, groups[1].cpu_percent), (40, 30.));
        assert_eq!(agent(b"python3.12\0-m\0vllm.entrypoints"), Some("ollama"));
    }
    #[test]
    fn orphan_and_kernel_threads() {
        let p = [
            process(10, 99, "cargo"),
            process(11, 1, "cargo"),
            process(12, 2, "codex"),
            process(13, 10, ""),
            process(2, 1, "orca"),
        ];
        assert!(aggregate(&p, &mut HashMap::new(), 100, 1000, 100).is_empty());
    }
}

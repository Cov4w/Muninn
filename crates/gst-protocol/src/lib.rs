pub mod auth;
pub mod framing;

use serde::{Deserialize, Serialize};

pub const PROTOCOL_VERSION: u8 = 1;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", deny_unknown_fields)]
pub enum WireMessage {
    AuthChallenge {
        server_id: String,
        server_nonce_hex: String,
        protocol_version: u8,
    },
    AuthClientProof {
        device_id: String,
        client_nonce_hex: String,
        mac_hex: String,
        protocol_version: u8,
    },
    AuthServerProof {
        mac_hex: String,
    },
    AuthError {
        code: String,
        message: String,
    },
    ClientControl {
        mode: SamplingMode,
    },
    MetricSnapshot(MetricSnapshot),
    Heartbeat {
        seq: u64,
        sent_at_ms: u64,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SamplingMode {
    Active2s,
    Idle5s,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MetricSnapshot {
    pub timestamp_ms: u64,
    pub boot_id: String,
    pub uptime_secs: u64,
    pub cpu: f32,
    pub memory: Usage,
    pub swap: Usage,
    pub disks: Vec<Disk>,
    pub temperature_c: Option<f32>,
    pub network: Network,
    pub agents: Vec<AgentGroupMetrics>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Usage {
    pub used_bytes: u64,
    pub total_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Disk {
    pub mount: String,
    pub usage: Usage,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Network {
    pub rx_bytes_per_sec: u64,
    pub tx_bytes_per_sec: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AgentGroupMetrics {
    pub name: String,
    pub root_pid: u32,
    pub cpu_percent: f64,
    pub rss_bytes: u64,
    pub process_count: u32,
    pub runtime_secs: u64,
}

//! Wire types shared by `coordinator`, `agent` and `web`.
//! `cargo test -p protocol` writes the TypeScript copies to `web/src/gen/`.

use serde::{Deserialize, Serialize};
use ts_rs::TS;
use uuid::Uuid;

/// Unix time in milliseconds.
pub type UnixMs = i64;

/// The largest WebSocket message either side of a connection accepts.
pub const MAX_MESSAGE_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct HostId(pub Uuid);

/// Tailscale login name of a person, such as `alice@github`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct UserLogin(pub String);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum Engine {
    Blender,
    Unreal,
    Unity,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum GpuVendor {
    Nvidia,
    Amd,
    Intel,
    Apple,
}

/// Hardware and software that only changes when the machine changes.
/// The agent sends it once per connection.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct HostSpec {
    pub hostname: String,
    pub os: String,
    pub kernel: String,
    pub agent_version: String,
    pub cpu: CpuSpec,
    #[ts(type = "number")]
    pub ram_bytes: u64,
    pub disks: Vec<DiskSpec>,
    pub gpus: Vec<GpuSpec>,
    pub engines: Vec<EngineInstall>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CpuSpec {
    pub model: String,
    pub physical_cores: u32,
    pub threads: u32,
    pub max_mhz: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DiskSpec {
    pub mount: String,
    #[ts(type = "number")]
    pub total_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct GpuSpec {
    /// Position in the driver's device list. Telemetry refers to GPUs by this index.
    pub index: u32,
    pub uuid: String,
    pub name: String,
    pub vendor: GpuVendor,
    #[ts(type = "number")]
    pub vram_bytes: u64,
    pub driver_version: String,
    pub cuda_version: Option<String>,
    pub power_limit_w: Option<f32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct EngineInstall {
    pub engine: Engine,
    pub version: String,
    pub path: String,
}

/// One sample, taken by the agent once per second.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Telemetry {
    #[ts(type = "number")]
    pub at: UnixMs,
    pub cpu_util_pct: f32,
    #[ts(type = "number")]
    pub ram_used_bytes: u64,
    #[ts(type = "number")]
    pub disk_free_bytes: u64,
    #[ts(type = "number")]
    pub net_rx_bytes_per_s: u64,
    #[ts(type = "number")]
    pub net_tx_bytes_per_s: u64,
    pub gpus: Vec<GpuTelemetry>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct GpuTelemetry {
    pub index: u32,
    pub util_pct: f32,
    #[ts(type = "number")]
    pub vram_used_bytes: u64,
    pub temp_c: f32,
    pub power_w: Option<f32>,
    pub sm_clock_mhz: Option<u32>,
    pub mem_clock_mhz: Option<u32>,
    pub fan_pct: Option<f32>,
}

/// What the coordinator believes a host is doing.
/// `Busy` arrives with jobs in phase 2. Phase 1 hosts are idle, paused or offline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum HostStatus {
    Idle,
    Busy,
    Paused,
    Offline,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Host {
    pub id: HostId,
    pub owner: UserLogin,
    pub spec: HostSpec,
    pub status: HostStatus,
    #[ts(type = "number")]
    pub last_seen: UnixMs,
}

/// Agent to coordinator, one JSON message per WebSocket text frame.
/// The first message on a connection is always `Hello`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
#[ts(export)]
pub enum AgentMessage {
    /// `host_id` is generated once by the agent and kept in its state file,
    /// so a reconnect updates the same host instead of adding a new one.
    Hello {
        host_id: HostId,
        spec: HostSpec,
        paused: bool,
    },
    Telemetry {
        sample: Telemetry,
    },
    /// The owner paused or resumed the host locally.
    PausedChanged {
        paused: bool,
    },
}

/// Coordinator to agent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
#[ts(export)]
pub enum CoordinatorMessage {
    Welcome {
        owner: UserLogin,
    },
    /// The owner paused or resumed the host from the dashboard.
    SetPaused {
        paused: bool,
    },
}

/// Coordinator to browser, over `/api/events`.
/// A new connection first gets `Snapshot`, then deltas.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
#[ts(export)]
pub enum BrowserEvent {
    /// Every known host, with its recent in-memory samples (oldest first).
    Snapshot {
        hosts: Vec<HostWithRecent>,
    },
    HostUpserted {
        host: Host,
    },
    HostTelemetry {
        host_id: HostId,
        sample: Telemetry,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct HostWithRecent {
    pub host: Host,
    pub recent: Vec<Telemetry>,
}

/// One-minute rollup stored in SQLite, served by `GET /api/hosts/{id}/history`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TelemetryRollup {
    #[ts(type = "number")]
    pub minute: UnixMs,
    pub cpu_util_avg: f32,
    #[ts(type = "number")]
    pub ram_used_max: u64,
    pub gpus: Vec<GpuRollup>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct GpuRollup {
    pub index: u32,
    pub util_avg: f32,
    #[ts(type = "number")]
    pub vram_used_max: u64,
    pub temp_max: f32,
    pub power_avg: Option<f32>,
}

/// `GET /api/me`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Me {
    pub login: UserLogin,
    pub display_name: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agent_message_wire_shape() {
        let msg = AgentMessage::PausedChanged { paused: true };
        let json = serde_json::to_string(&msg).unwrap();
        assert_eq!(json, r#"{"type":"paused_changed","paused":true}"#);
        assert_eq!(serde_json::from_str::<AgentMessage>(&json).unwrap(), msg);
    }
}

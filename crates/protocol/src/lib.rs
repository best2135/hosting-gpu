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
    Hello { host_id: HostId, spec: HostSpec, paused: bool },
    Telemetry { sample: Telemetry },
    /// The owner paused or resumed the host locally.
    PausedChanged { paused: bool },
    /// The engine process for this attempt has started.
    TaskStarted { task_id: TaskId, attempt: u32 },
    /// `frames_done` counts finished frames in this task. `frame_progress`
    /// is how far through the current frame the engine is, from 0 to 1.
    TaskProgress { task_id: TaskId, attempt: u32, frames_done: u32, frame_progress: Option<f32> },
    /// New engine output lines, stdout and stderr merged, oldest first.
    TaskLog { task_id: TaskId, attempt: u32, lines: Vec<String> },
    /// Sent once per attempt. On success every output blob is already uploaded.
    TaskFinished { task_id: TaskId, attempt: u32, outcome: TaskOutcome },
}

/// Coordinator to agent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
#[ts(export)]
pub enum CoordinatorMessage {
    Welcome { owner: UserLogin },
    /// The owner paused or resumed the host from the dashboard.
    SetPaused { paused: bool },
    /// Run this task on `assignment.gpu_index`. One task per GPU.
    AssignTask { assignment: TaskAssignment },
    /// Kill the engine for this attempt and send `TaskFinished` with `Cancelled`.
    CancelTask { task_id: TaskId, attempt: u32 },
}

/// Coordinator to browser, over `/api/events`.
/// A new connection first gets `Snapshot`, then deltas.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
#[ts(export)]
pub enum BrowserEvent {
    /// Every known host, with its recent in-memory samples (oldest first),
    /// and every job that is not older than 7 days, newest first.
    Snapshot { hosts: Vec<HostWithRecent>, jobs: Vec<Job> },
    HostUpserted { host: Host },
    HostTelemetry { host_id: HostId, sample: Telemetry },
    JobUpserted { job: Job },
    TaskUpserted { task: Task },
    /// New log lines for a running task, for anyone watching its job.
    TaskLog { task_id: TaskId, lines: Vec<String> },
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

// ---------------------------------------------------------------------------
// Jobs (phase 2). See docs/phase-2-jobs-design.md.
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct JobId(pub Uuid);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TaskId(pub Uuid);

/// Lowercase hex SHA-256 of a blob's bytes. Blobs live at `/api/blobs/{hash}`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct BlobHash(pub String);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum JobStatus {
    Queued,
    Running,
    Succeeded,
    Failed,
    Cancelled,
}

/// `Queued` to `Assigned` when sent to an agent, to `Running` on `TaskStarted`,
/// then one of the three end states. Host loss or an owner pause sends a task
/// back to `Queued` with no retry penalty. An engine failure retries on
/// another host until `max_attempts`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum TaskStatus {
    Queued,
    Assigned,
    Running,
    Succeeded,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum CyclesDevice {
    /// Best available: OPTIX, then CUDA, then HIP, then METAL, then CPU.
    Auto,
    Optix,
    Cuda,
    Hip,
    Metal,
    Cpu,
}

/// One file in a job's input set, placed at `rel_path` in the task's work dir.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct InputFile {
    /// Relative POSIX path. No `..` and no leading `/`.
    pub rel_path: String,
    pub hash: BlobHash,
    #[ts(type = "number")]
    pub size_bytes: u64,
}

/// What a job renders. Unreal, Unity and container jobs are added later as
/// new variants.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "engine", rename_all = "snake_case")]
#[ts(export)]
pub enum JobSpec {
    Blender {
        /// Relative path of the `.blend` to open, one of the job's inputs.
        blend_file: String,
        scene: Option<String>,
        /// Frame list like `"1-100"` or `"1,5-10,20"`.
        frames: String,
        /// Frames per task.
        chunk_size: u32,
        /// Blender image format, such as `"PNG"` or `"OPEN_EXR"`.
        format: String,
        device: CyclesDevice,
    },
}

/// `POST /api/jobs`. Every input blob must already be uploaded.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CreateJob {
    pub name: String,
    pub spec: JobSpec,
    pub inputs: Vec<InputFile>,
    /// Empty means any host with the engine.
    pub target_hosts: Vec<HostId>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Job {
    pub id: JobId,
    pub name: String,
    pub submitter: UserLogin,
    pub spec: JobSpec,
    pub target_hosts: Vec<HostId>,
    pub status: JobStatus,
    pub tasks_total: u32,
    pub tasks_succeeded: u32,
    pub frames_total: u32,
    pub frames_done: u32,
    pub error: Option<String>,
    #[ts(type = "number")]
    pub created_at: UnixMs,
    #[ts(type = "number | null")]
    pub finished_at: Option<UnixMs>,
}

/// The engine-specific slice of a job that one task renders.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "engine", rename_all = "snake_case")]
#[ts(export)]
pub enum TaskPayload {
    Blender {
        blend_file: String,
        scene: Option<String>,
        /// Sorted ascending.
        frames: Vec<i32>,
        format: String,
        device: CyclesDevice,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Task {
    pub id: TaskId,
    pub job_id: JobId,
    /// Position in the job, from 0.
    pub index: u32,
    pub payload: TaskPayload,
    pub status: TaskStatus,
    /// Incremented on every dispatch. Agent reports carry it, and the
    /// coordinator drops any report whose attempt is not the current one.
    pub attempt: u32,
    pub max_attempts: u32,
    pub host: Option<HostId>,
    pub gpu_index: Option<u32>,
    pub frames_done: u32,
    pub frame_progress: Option<f32>,
    /// Hosts whose engine failed this task. It is not retried on them.
    pub failed_on: Vec<HostId>,
    pub error: Option<String>,
    #[ts(type = "number | null")]
    pub started_at: Option<UnixMs>,
    #[ts(type = "number | null")]
    pub finished_at: Option<UnixMs>,
}

/// Everything an agent needs to run one attempt.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TaskAssignment {
    pub task_id: TaskId,
    pub job_id: JobId,
    pub attempt: u32,
    pub gpu_index: u32,
    pub inputs: Vec<InputFile>,
    pub payload: TaskPayload,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "result", rename_all = "snake_case")]
#[ts(export)]
pub enum TaskOutcome {
    Succeeded { outputs: Vec<OutputFile> },
    Failed { error: String },
    Cancelled,
}

/// A file the engine wrote, already uploaded as a blob.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct OutputFile {
    pub rel_path: String,
    pub frame: Option<i32>,
    pub hash: BlobHash,
    #[ts(type = "number")]
    pub size_bytes: u64,
}

/// A stored output of a finished task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Artifact {
    pub task_id: TaskId,
    pub rel_path: String,
    pub frame: Option<i32>,
    pub hash: BlobHash,
    #[ts(type = "number")]
    pub size_bytes: u64,
}

/// `GET /api/jobs/{id}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct JobDetail {
    pub job: Job,
    pub tasks: Vec<Task>,
    /// Sorted by frame, then path.
    pub artifacts: Vec<Artifact>,
}

/// `POST /api/blobs/missing` request and response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct BlobList {
    pub hashes: Vec<BlobHash>,
}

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
    #[serde(default)]
    pub capabilities: HostCapabilities,
    /// The binary the agent runs. Agents from before self-update send none.
    #[serde(default)]
    pub build: Option<RunningBuild>,
}

/// Which agent binary a host runs, so the coordinator can offer it a newer one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RunningBuild {
    /// Rust target triple the binary was built for.
    pub target: String,
    /// Lowercase hex SHA-256 of the running binary.
    pub sha256: String,
    /// False when the host's owner turned self-update off.
    pub auto_update: bool,
    /// Builds this agent tried and rolled back from, newest last.
    #[serde(default)]
    pub rejected: Vec<String>,
}

/// How a host's agent compares with the build the coordinator serves for it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum AgentUpdate {
    /// The agent is too old to report its build, or no build is served for its target.
    #[default]
    Unknown,
    /// It runs the served build.
    Current,
    /// A different build is served; the agent switches once no task runs.
    Pending,
    /// The agent is switching to the served build now.
    Updating,
    /// The agent tried the served build and went back to its old one.
    Failed,
    /// A different build is served, but the owner turned self-update off.
    Manual,
}

/// Optional runtime capabilities detected on a host at startup.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct HostCapabilities {
    /// Docker daemon is reachable on this host.
    #[serde(default)]
    pub docker: bool,
    /// Docker can pass NVIDIA GPUs through (`--gpus`).
    #[serde(default)]
    pub docker_gpu: bool,
    /// `ffmpeg` is available on PATH.
    #[serde(default)]
    pub ffmpeg: bool,
    /// Python 3 version string if `python3` is available on PATH.
    #[serde(default)]
    pub python: Option<String>,
    /// Host's Tailscale IPv4 address if detected.
    #[serde(default)]
    pub tailscale_ip: Option<String>,
    /// A POSIX `sh` can run scripts. Only a Windows host without Git for
    /// Windows lacks one; agents too old to report it are assumed to have it.
    #[serde(default = "default_true")]
    pub shell: bool,
}

impl Default for HostCapabilities {
    fn default() -> Self {
        HostCapabilities {
            docker: false,
            docker_gpu: false,
            ffmpeg: false,
            python: None,
            tailscale_ip: None,
            shell: true,
        }
    }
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
    #[serde(default)]
    pub source: EngineSource,
}

/// Matches a requested version or a prefix ending at a version component.
pub fn engine_version_matches(installed: &str, requested: &str) -> bool {
    requested.is_empty()
        || installed.strip_prefix(requested).is_some_and(|rest| {
            rest.is_empty()
                || rest.starts_with(['.', '-'])
                || (requested.ends_with(|c: char| c.is_ascii_digit())
                    && rest.starts_with(['a', 'b', 'f', 'p'])
                    && rest.as_bytes().get(1).is_some_and(u8::is_ascii_digit))
        })
}

/// Where the agent learned of an engine install.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum EngineSource {
    /// Found in a standard install location or on `PATH`.
    #[default]
    Detected,
    /// Added by the owner from the dashboard. Only these can be removed there.
    Custom,
    /// Passed to the agent with `--engine`.
    Flag,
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
    #[serde(default)]
    pub update: AgentUpdate,
}

/// Agent to coordinator, one JSON message per WebSocket text frame.
/// The first message on a connection is always `Hello`.
#[allow(clippy::large_enum_variant)]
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
    /// The engine process for this attempt has started.
    TaskStarted {
        task_id: TaskId,
        attempt: u32,
    },
    /// `frames_done` counts finished frames in this task. `frame_progress`
    /// is how far through the current frame the engine is, from 0 to 1.
    TaskProgress {
        task_id: TaskId,
        attempt: u32,
        frames_done: u32,
        frame_progress: Option<f32>,
    },
    /// New engine output lines, stdout and stderr merged, oldest first.
    TaskLog {
        task_id: TaskId,
        attempt: u32,
        lines: Vec<String>,
    },
    /// Sent once per attempt. On success every output blob is already uploaded.
    TaskFinished {
        task_id: TaskId,
        attempt: u32,
        outcome: TaskOutcome,
    },
    /// Interactive session container is listening and ready to receive proxied traffic.
    /// `upstream_url` is the host-reachable HTTP base URL (e.g. `http://100.64.0.12:41234` or `http://127.0.0.1:41234`).
    TaskEndpoint {
        task_id: TaskId,
        attempt: u32,
        upstream_url: String,
    },
    /// Owner paused a host running an AI/session workload; agent sent SIGTERM and is waiting
    /// until `deadline_at` (e.g. 60s grace) before SIGKILL.
    TaskReclaiming {
        task_id: TaskId,
        attempt: u32,
        #[ts(type = "number")]
        deadline_at: UnixMs,
    },
    /// The engine list after an owner added or removed one. Sent before the
    /// `EngineChangeResult` it belongs to.
    EnginesChanged {
        engines: Vec<EngineInstall>,
    },
    /// Answers the `AddEngine` or `RemoveEngine` with the same `request_id`,
    /// with the install added or removed, or why the agent refused.
    EngineChangeResult {
        request_id: Uuid,
        result: Result<EngineInstall, String>,
    },
    /// What every service container on this host is doing. Sent after each
    /// reconcile pass that changed something, and once per connection.
    ServiceReports {
        reports: Vec<ServiceReport>,
    },
    /// Answers the `ServiceLogs` with the same `request_id`: the newest
    /// lines, oldest first, or why the agent could not read them.
    ServiceLogs {
        request_id: Uuid,
        result: Result<Vec<String>, String>,
    },
    /// The agent is about to restart into the build with this SHA-256.
    Updating {
        sha256: String,
    },
    /// Answers the `SandboxRequest` with the same `request_id`.
    SandboxResult {
        request_id: Uuid,
        result: Result<SandboxReply, String>,
    },
    /// Answers the `DeliverInbox` with the same `request_id`: the messages
    /// are in the owner's T3 Code inbox thread, or why they are not.
    InboxDelivered {
        request_id: Uuid,
        result: Result<(), String>,
    },
}

/// Coordinator to agent.
#[allow(clippy::large_enum_variant)]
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
    /// Run this task on `assignment.gpu_index`.
    AssignTask {
        assignment: TaskAssignment,
    },
    /// Kill the engine for this attempt and send `TaskFinished` with `Cancelled`.
    CancelTask {
        task_id: TaskId,
        attempt: u32,
    },
    /// The owner added an engine from the dashboard. `path` is the executable
    /// or a folder that holds it, as typed on the host's OS.
    AddEngine {
        request_id: Uuid,
        engine: Engine,
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        version: Option<String>,
    },
    /// The owner removed an engine they added from the dashboard.
    RemoveEngine {
        request_id: Uuid,
        path: String,
    },
    /// Every service this host should run. Sent after `Welcome` and after any
    /// change, always the whole set: a service missing from it is deleted.
    SetServices {
        services: Vec<ServiceAssignment>,
    },
    /// Read the last `tail` lines of a service's container output.
    ServiceLogs {
        request_id: Uuid,
        service_id: ServiceId,
        tail: u32,
    },
    /// The coordinator serves a different agent build for this host's target,
    /// at `/download/agent/{target}`. Sent after `Welcome` and whenever the
    /// served build changes. Agents from before self-update ignore it.
    UpdateAvailable {
        build: AgentBuild,
    },
    /// Every sandbox this host should keep. Sent after `Welcome`; the agent
    /// removes any other sandbox container and volume, such as one closed or
    /// reclaimed while it was offline.
    SetSandboxes {
        ids: Vec<SandboxId>,
    },
    /// Do `op` in a sandbox and answer with `SandboxResult`.
    SandboxRequest {
        request_id: Uuid,
        sandbox_id: SandboxId,
        op: SandboxOp,
    },
    /// Hand these messages, oldest first, to the owner's T3 Code inbox thread
    /// and answer with `InboxDelivered`. A message the agent already handed
    /// over is acknowledged without being sent again.
    DeliverInbox {
        request_id: Uuid,
        messages: Vec<ChatMessage>,
    },
}

/// Coordinator to browser, over `/api/events`.
/// A new connection first gets `Snapshot`, then deltas.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
#[ts(export)]
pub enum BrowserEvent {
    /// Every known host, with its recent in-memory samples (oldest first),
    /// and every job that is not older than 7 days, newest first.
    Snapshot {
        hosts: Vec<HostWithRecent>,
        jobs: Vec<Job>,
        #[serde(default)]
        active_tasks: Vec<Task>,
        #[serde(default)]
        #[ts(as = "Option<Vec<Service>>", optional)]
        services: Vec<Service>,
    },
    HostUpserted {
        host: Host,
    },
    HostTelemetry {
        host_id: HostId,
        sample: Telemetry,
    },
    JobUpserted {
        job: Job,
    },
    TaskUpserted {
        task: Task,
    },
    /// New log lines for a running task, for anyone watching its job.
    TaskLog {
        task_id: TaskId,
        lines: Vec<String>,
    },
    ServiceUpserted {
        service: Service,
    },
    ServiceRemoved {
        id: ServiceId,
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
    /// The Tailscale account's avatar, when its identity provider has one.
    #[serde(default)]
    pub profile_pic_url: Option<String>,
}

/// `GET /api/members`: a person the coordinator has identified at least once.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Member {
    pub login: UserLogin,
    pub display_name: String,
    pub profile_pic_url: Option<String>,
    #[ts(type = "number")]
    pub first_seen_ms: UnixMs,
    #[ts(type = "number")]
    pub last_seen_ms: UnixMs,
}

/// `GET /api/chat`: one message in the group chat.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ChatMessage {
    /// Increases with each message, so `?after=<id>` asks for newer ones.
    #[ts(type = "number")]
    pub id: i64,
    /// `None` for the bot.
    pub author: Option<UserLogin>,
    pub display_name: String,
    pub text: String,
    #[ts(type = "number")]
    pub created_at_ms: UnixMs,
    /// The message tagged the bot, so it went to T3 Code too.
    pub to_bot: bool,
    /// The member whose own agent this message is addressed to. `None` for
    /// the whole chat.
    #[serde(default)]
    pub to: Option<UserLogin>,
    /// The message this one answers.
    #[serde(default)]
    #[ts(type = "number | null")]
    pub reply_to: Option<i64>,
    /// An agent sent it through the MCP server, on behalf of `author`.
    #[serde(default)]
    pub from_agent: bool,
    /// When an agent of `to` took the message into its T3 Code inbox. `None`
    /// while it waits for one of their machines.
    #[serde(default)]
    #[ts(type = "number | null")]
    pub delivered_at_ms: Option<UnixMs>,
}

/// `GET /api/messages`: what an agent's member has to read.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentInbox {
    /// Messages to the member or the whole chat, oldest first, leaving out
    /// their own agent's.
    pub messages: Vec<ChatMessage>,
    /// Pass as `after` to read only newer messages.
    pub cursor: i64,
    /// The member's addressed messages that no agent of the recipient has
    /// taken yet, because none of their machines is online or has T3 Code.
    pub undelivered: Vec<ChatMessage>,
}

/// The T3 Code bot that answers chat messages tagging it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum ChatBot {
    /// The coordinator cannot run the T3 Code CLI.
    Unavailable,
    Idle,
    Working,
}

/// One emoji on one chat message, and who reacted with it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ChatReaction {
    #[ts(type = "number")]
    pub message_id: i64,
    pub emoji: String,
    /// Oldest reaction first.
    pub logins: Vec<UserLogin>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ChatState {
    /// Oldest first.
    pub messages: Vec<ChatMessage>,
    pub bot: ChatBot,
    /// Every reaction on the latest messages, whatever `after` asked for, so
    /// clients replace theirs with it on each poll. Ordered by message, then
    /// by each emoji's first use.
    #[serde(default)]
    pub reactions: Vec<ChatReaction>,
}

/// `GET /api/coordinator`: how people outside the browser's own tailnet reach
/// this coordinator. Both are `None` when Tailscale is unavailable or the
/// coordinator listens on loopback.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CoordinatorInfo {
    /// Full MagicDNS name, such as `renderbox.tail1234.ts.net`, without the trailing dot.
    pub dns_name: Option<String>,
    pub tailscale_ipv4: Option<String>,
}

/// `GET /api/android/build`: the Android app the coordinator serves at
/// `/download/android/hosting-gpu.apk`, or `null` when it has none.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AndroidBuild {
    #[ts(type = "number")]
    pub size_bytes: u64,
    /// When the APK was copied onto the coordinator.
    #[ts(type = "number")]
    pub modified_at: UnixMs,
    /// The APK's `versionCode`, from the file beside it. Installed apps with a
    /// lower one must update before they open.
    #[serde(default)]
    #[ts(type = "number | null")]
    pub version_code: Option<i64>,
}

/// `GET /api/agent/builds`: an agent binary the coordinator serves at
/// `/download/agent/{target}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AgentBuild {
    /// Rust target triple, such as `x86_64-unknown-linux-gnu`.
    pub target: String,
    pub os: AgentOs,
    pub arch: AgentArch,
    #[ts(type = "number")]
    pub size_bytes: u64,
    /// Lowercase hex SHA-256 of the binary.
    pub sha256: String,
}

/// Windows x64 targets, most preferred first. Either build runs on any
/// Windows x64 machine, and install.ps1 and install-mcp.ps1 prefer MSVC.
const WINDOWS_X64: [&str; 2] = ["x86_64-pc-windows-msvc", "x86_64-pc-windows-gnu"];

/// Whether a build for `build_target` may replace a binary built for `target`.
pub fn can_replace(build_target: &str, target: &str) -> bool {
    build_target == target || (WINDOWS_X64.contains(&build_target) && WINDOWS_X64.contains(&target))
}

/// The build in `builds` that should replace a binary built for `target`. A
/// Windows binary takes the MSVC build when there is one, so a GNU build made
/// locally moves to CI's MSVC build.
pub fn replacement_for<'a>(builds: &'a [AgentBuild], target: &str) -> Option<&'a AgentBuild> {
    let find = |t: &str| builds.iter().find(|b| b.target == t);
    if WINDOWS_X64.contains(&target) {
        WINDOWS_X64.into_iter().find_map(find)
    } else {
        find(target)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum AgentOs {
    Linux,
    Macos,
    Windows,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum AgentArch {
    X86_64,
    Aarch64,
}

#[cfg(test)]
mod tests {
    #[test]
    fn windows_binaries_prefer_the_msvc_build_and_others_take_their_own() {
        let build = |target: &str| super::AgentBuild {
            target: target.into(),
            os: super::AgentOs::Windows,
            arch: super::AgentArch::X86_64,
            size_bytes: 1,
            sha256: target.into(),
        };
        let gnu_only = [
            build("x86_64-pc-windows-gnu"),
            build("x86_64-unknown-linux-gnu"),
        ];
        let both = [
            build("x86_64-pc-windows-gnu"),
            build("x86_64-pc-windows-msvc"),
        ];
        let target = |builds, t| super::replacement_for(builds, t).map(|b| b.target.as_str());

        assert_eq!(
            target(&both, "x86_64-pc-windows-gnu"),
            Some("x86_64-pc-windows-msvc")
        );
        assert_eq!(
            target(&gnu_only, "x86_64-pc-windows-msvc"),
            Some("x86_64-pc-windows-gnu")
        );
        assert_eq!(
            target(&gnu_only, "x86_64-unknown-linux-gnu"),
            Some("x86_64-unknown-linux-gnu")
        );
        assert_eq!(target(&both, "aarch64-apple-darwin"), None);
        assert!(super::can_replace(
            "x86_64-pc-windows-msvc",
            "x86_64-pc-windows-gnu"
        ));
        assert!(!super::can_replace(
            "x86_64-pc-windows-msvc",
            "x86_64-unknown-linux-gnu"
        ));
    }

    #[test]
    fn engine_version_prefixes_end_at_component_boundaries() {
        for (installed, requested, matches) in [
            ("5.4.3", "5.4.3", true),
            ("5.4.3", "5.4", true),
            ("5.4.3", "", true),
            ("5.10", "5.1", false),
            ("5.4.30", "5.4.3", false),
            ("5.4-custom", "5.4", true),
            ("2022.3.60f1", "2022.3", true),
            ("2022.3.60f1", "2022.3.60", true),
            ("2022.3.60f1", "2022.3.6", false),
            ("2022.3.60f10", "2022.3.60f1", false),
        ] {
            assert_eq!(super::engine_version_matches(installed, requested), matches);
        }
    }

    use super::*;

    #[test]
    fn agent_message_wire_shape() {
        let msg = AgentMessage::PausedChanged { paused: true };
        let json = serde_json::to_string(&msg).unwrap();
        assert_eq!(json, r#"{"type":"paused_changed","paused":true}"#);
        assert_eq!(serde_json::from_str::<AgentMessage>(&json).unwrap(), msg);
    }

    #[test]
    fn engine_changes_round_trip_and_old_installs_read_as_detected() {
        let old: EngineInstall = serde_json::from_str(
            r#"{"engine":"blender","version":"4.5","path":"/usr/bin/blender"}"#,
        )
        .unwrap();
        assert_eq!(old.source, EngineSource::Detected);

        let request_id = Uuid::from_u128(7);
        let add = CoordinatorMessage::AddEngine {
            request_id,
            engine: Engine::Unity,
            path: r"D:\Unity\6000.0.1f1".into(),
            version: Some("6000.0.1f2".into()),
        };
        let json = serde_json::to_value(&add).unwrap();
        assert_eq!(json["type"], "add_engine");
        assert_eq!(json["version"], "6000.0.1f2");
        let mut old_add = json.clone();
        old_add.as_object_mut().unwrap().remove("version");
        assert!(matches!(
            serde_json::from_value::<CoordinatorMessage>(old_add).unwrap(),
            CoordinatorMessage::AddEngine { version: None, .. }
        ));
        assert_eq!(
            serde_json::from_value::<CoordinatorMessage>(json).unwrap(),
            add
        );

        let install = EngineInstall {
            source: EngineSource::Custom,
            ..old
        };
        for msg in [
            AgentMessage::EngineChangeResult {
                request_id,
                result: Ok(install.clone()),
            },
            AgentMessage::EngineChangeResult {
                request_id,
                result: Err("no such file".into()),
            },
            AgentMessage::EnginesChanged {
                engines: vec![install],
            },
        ] {
            let json = serde_json::to_string(&msg).unwrap();
            assert_eq!(serde_json::from_str::<AgentMessage>(&json).unwrap(), msg);
        }
    }

    #[test]
    fn phase3_job_spec_and_task_payload_round_trip() {
        let specs = vec![
            JobSpec::Blender {
                blend_file: "scene.blend".into(),
                scene: Some("Main".into()),
                frames: "1-4".into(),
                chunk_size: 2,
                format: "PNG".into(),
                device: CyclesDevice::Auto,
                render_engine: Some("CYCLES".into()),
                samples: Some(64),
                resolution: Some([1920, 1080]),
                python_script: Some("setup.py".into()),
                encode_video: true,
                video_fps: Some(60),
                video_crf: Some(14),
            },
            JobSpec::Container {
                image: "pytorch/pytorch:2.9.0-cuda12.8-cudnn9-runtime".into(),
                command: vec!["python3".into(), "train.py".into()],
                env: vec![EnvVar {
                    key: "EPOCHS".into(),
                    value: "5".into(),
                }],
                tasks: 4,
                use_gpu: true,
                min_vram_bytes: 8_000_000_000,
                min_cuda: Some("12.0".into()),
                whole_host: true,
            },
            JobSpec::Command {
                script: "python3 sweep.py".into(),
                env: vec![EnvVar {
                    key: "SEED".into(),
                    value: "42".into(),
                }],
                tasks: 2,
                min_vram_bytes: 0,
                min_cuda: None,
                whole_host: false,
            },
            JobSpec::Unreal {
                project_file: "Game.uproject".into(),
                map: "/Game/Maps/Main".into(),
                sequence: "/Game/Seq/Shot01".into(),
                config: "/Game/MRQ/Config".into(),
                engine_version: Some("5.4".into()),
                frames: "1-10".into(),
                chunk_size: 5,
                encode_video: true,
                video_fps: Some(30),
                video_crf: Some(18),
            },
            JobSpec::Unity {
                task_count: 3,
                project_dir: ".".into(),
                execute_method: "BuildTool.Run".into(),
                build_target: Some("Linux64".into()),
                engine_version: Some("6000.0".into()),
                extra_args: vec!["-release".into()],
                no_graphics: false,
            },
        ];

        for spec in specs {
            let json = serde_json::to_string(&spec).unwrap();
            let decoded: JobSpec = serde_json::from_str(&json).unwrap();
            assert_eq!(decoded, spec);
        }

        let payloads = vec![
            TaskPayload::Blender {
                blend_file: "scene.blend".into(),
                scene: None,
                frames: vec![1, 2],
                format: "PNG".into(),
                device: CyclesDevice::Optix,
                render_engine: None,
                samples: Some(32),
                resolution: Some([1280, 720]),
                python_script: None,
            },
            TaskPayload::Container {
                image: "alpine:3.20".into(),
                command: vec!["echo".into(), "hi".into()],
                env: vec![],
                task_index: 0,
                task_count: 2,
                use_gpu: false,
                whole_host: false,
            },
            TaskPayload::Command {
                script: "echo ok".into(),
                env: vec![],
                task_index: 1,
                task_count: 2,
                whole_host: false,
            },
            TaskPayload::Unreal {
                project_file: "Game.uproject".into(),
                map: "/Game/Maps/Main".into(),
                sequence: "/Game/Seq/Shot01".into(),
                config: "/Game/MRQ/Config".into(),
                engine_version: None,
                frames: vec![1, 2, 3],
            },
            TaskPayload::Unity {
                task_index: 1,
                task_count: 3,
                project_dir: "Proj".into(),
                execute_method: "Bake.Run".into(),
                build_target: None,
                engine_version: Some("2022.3".into()),
                extra_args: vec![],
                no_graphics: true,
            },
        ];

        for payload in payloads {
            let json = serde_json::to_string(&payload).unwrap();
            let decoded: TaskPayload = serde_json::from_str(&json).unwrap();
            assert_eq!(decoded, payload);
        }
    }

    #[test]
    fn phase2_json_deserializes_with_defaults() {
        let old_host_spec = r#"{
            "hostname": "node1",
            "os": "linux",
            "kernel": "6.12",
            "agent_version": "0.1.0",
            "cpu": { "model": "Ryzen", "physical_cores": 8, "threads": 16, "max_mhz": 5000 },
            "ram_bytes": 34359738368,
            "disks": [],
            "gpus": [],
            "engines": []
        }"#;
        let host_spec: HostSpec = serde_json::from_str(old_host_spec).unwrap();
        assert_eq!(host_spec.capabilities, HostCapabilities::default());

        let old_job_spec = r#"{
            "engine": "blender",
            "blend_file": "scene.blend",
            "scene": null,
            "frames": "1-4",
            "chunk_size": 2,
            "format": "PNG",
            "device": "auto"
        }"#;
        let job_spec: JobSpec = serde_json::from_str(old_job_spec).unwrap();
        assert!(matches!(
            job_spec,
            JobSpec::Blender {
                encode_video: false,
                video_fps: None,
                video_crf: None,
                samples: None,
                resolution: None,
                render_engine: None,
                python_script: None,
                ..
            }
        ));

        let old_unity_spec = r#"{
            "engine": "unity",
            "project_dir": ".",
            "execute_method": "Build.Run"
        }"#;
        let unity_spec: JobSpec = serde_json::from_str(old_unity_spec).unwrap();
        assert!(matches!(
            unity_spec,
            JobSpec::Unity {
                task_count: 1,
                no_graphics: false,
                ..
            }
        ));

        let unity_payload: TaskPayload = serde_json::from_str(old_unity_spec).unwrap();
        assert!(matches!(
            unity_payload,
            TaskPayload::Unity {
                task_index: 0,
                task_count: 1,
                no_graphics: false,
                ..
            }
        ));

        let old_task_payload = r#"{
            "engine": "blender",
            "blend_file": "scene.blend",
            "scene": null,
            "frames": [1, 2],
            "format": "PNG",
            "device": "auto"
        }"#;
        let task_payload: TaskPayload = serde_json::from_str(old_task_payload).unwrap();
        assert!(matches!(
            task_payload,
            TaskPayload::Blender {
                samples: None,
                resolution: None,
                render_engine: None,
                python_script: None,
                ..
            }
        ));

        let old_snapshot = r#"{"type":"snapshot","hosts":[],"jobs":[]}"#;
        let snapshot: BrowserEvent = serde_json::from_str(old_snapshot).unwrap();
        assert!(matches!(
            snapshot,
            BrowserEvent::Snapshot { active_tasks, .. } if active_tasks.is_empty()
        ));
    }

    #[test]
    fn phase4_session_and_distributed_round_trip() {
        let session_spec = JobSpec::Session {
            runtime: SessionRuntime::Jupyter,
            image: "quay.io/jupyter/pytorch-notebook:cuda12-latest".into(),
            command: vec![],
            env: vec![EnvVar {
                key: "JUPYTER_ENABLE_LAB".into(),
                value: "yes".into(),
            }],
            port: 8888,
            persist_workspace: true,
            use_gpu: true,
            min_vram_bytes: 12_000_000_000,
            min_cuda: Some("12.0".into()),
            whole_host: false,
            replicas: 1,
        };
        let dist_spec = JobSpec::Distributed {
            image: "pytorch/pytorch:2.9.0-cuda12.8-cudnn9-runtime".into(),
            command: vec!["torchrun".into(), "train.py".into()],
            env: vec![],
            nodes: 4,
            master_port: 29500,
            use_gpu: true,
            min_vram_bytes: 16_000_000_000,
            min_cuda: Some("12.4".into()),
            whole_host: true,
        };
        for spec in [session_spec, dist_spec] {
            let json = serde_json::to_string(&spec).unwrap();
            assert_eq!(serde_json::from_str::<JobSpec>(&json).unwrap(), spec);
        }

        let payloads = [
            TaskPayload::Session {
                runtime: SessionRuntime::ComfyUi,
                image: "comfyanonymous/comfyui:latest".into(),
                command: vec!["python3".into(), "main.py".into()],
                env: vec![],
                port: 8188,
                persist_workspace: true,
                owner: UserLogin("alice@github".into()),
                base_path: "/sessions/123".into(),
                auth_token: "secret".into(),
                use_gpu: true,
                whole_host: true,
            },
            TaskPayload::Distributed {
                image: "pytorch/pytorch:2.9.0-cuda12.8-cudnn9-runtime".into(),
                command: vec!["python3".into(), "train.py".into()],
                env: vec![],
                node_rank: 1,
                world_size: 4,
                master_addr: "100.64.0.10".into(),
                master_port: 29500,
                use_gpu: true,
                whole_host: true,
            },
        ];
        for payload in payloads {
            let json = serde_json::to_string(&payload).unwrap();
            assert_eq!(serde_json::from_str::<TaskPayload>(&json).unwrap(), payload);
        }

        let msgs = [
            AgentMessage::TaskEndpoint {
                task_id: TaskId(Uuid::nil()),
                attempt: 1,
                upstream_url: "http://100.64.0.10:41234".into(),
            },
            AgentMessage::TaskReclaiming {
                task_id: TaskId(Uuid::nil()),
                attempt: 1,
                deadline_at: 1_700_000_060_000,
            },
        ];
        for msg in msgs {
            let json = serde_json::to_string(&msg).unwrap();
            assert_eq!(serde_json::from_str::<AgentMessage>(&json).unwrap(), msg);
        }
    }

    #[test]
    fn older_job_records_requests_and_assignments_default_to_one_task_per_gpu() {
        use serde_json::json;

        let spec = json!({"engine": "unity", "project_dir": ".", "execute_method": "Build.Run"});
        let request: CreateJob = serde_json::from_value(json!({
            "name": "Unity",
            "spec": spec,
            "inputs": [],
            "target_hosts": []
        }))
        .unwrap();
        assert_eq!(request.tasks_per_gpu, 1);

        let job_id = JobId(Uuid::nil());
        let job: Job = serde_json::from_value(json!({
            "id": job_id,
            "name": "Unity",
            "submitter": "alice",
            "spec": spec,
            "target_hosts": [],
            "status": "queued",
            "tasks_total": 1,
            "tasks_succeeded": 0,
            "frames_total": 0,
            "frames_done": 0,
            "created_at": 42,
        }))
        .unwrap();
        assert_eq!(job.tasks_per_gpu, 1);

        let assignment: TaskAssignment = serde_json::from_value(json!({
            "task_id": TaskId(Uuid::nil()),
            "job_id": job_id,
            "attempt": 1,
            "gpu_index": 0,
            "inputs": [],
            "payload": spec,
        }))
        .unwrap();
        assert_eq!(assignment.tasks_per_gpu, 1);
    }

    #[test]
    fn phase3_task_and_minimal_phase4_specs_deserialize_with_defaults() {
        let phase3_task_json = r#"{
            "id": "00000000-0000-0000-0000-000000000001",
            "job_id": "00000000-0000-0000-0000-000000000002",
            "index": 0,
            "payload": {
                "engine": "command",
                "script": "echo ok",
                "env": [],
                "task_index": 0,
                "task_count": 1,
                "whole_host": false
            },
            "status": "running",
            "attempt": 1,
            "max_attempts": 3,
            "host": null,
            "gpu_index": null,
            "frames_done": 0,
            "frame_progress": null,
            "failed_on": [],
            "error": null,
            "started_at": 100,
            "finished_at": null
        }"#;
        let task: Task = serde_json::from_str(phase3_task_json).unwrap();
        assert_eq!(task.endpoint_url, None);
        assert_eq!(task.reclaim_deadline_at, None);

        let min_session = r#"{
            "engine": "session",
            "runtime": "jupyter",
            "image": "pytorch/pytorch:latest",
            "port": 8888
        }"#;
        let parsed_session: JobSpec = serde_json::from_str(min_session).unwrap();
        assert!(matches!(
            parsed_session,
            JobSpec::Session {
                persist_workspace: true,
                use_gpu: true,
                whole_host: false,
                replicas: 1,
                ..
            }
        ));

        let min_dist = r#"{
            "engine": "distributed",
            "image": "pytorch/pytorch:latest",
            "nodes": 2
        }"#;
        let parsed_dist: JobSpec = serde_json::from_str(min_dist).unwrap();
        assert!(matches!(
            parsed_dist,
            JobSpec::Distributed {
                master_port: 29500,
                use_gpu: true,
                whole_host: true,
                ..
            }
        ));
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

/// Environment variable passed to container or script workloads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct EnvVar {
    pub key: String,
    pub value: String,
}

fn default_one() -> u32 {
    1
}

fn default_true() -> bool {
    true
}

fn default_master_port() -> u16 {
    29500
}

/// Interactive session runtime kind exposed over the coordinator reverse proxy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum SessionRuntime {
    Jupyter,
    ComfyUi,
    Vllm,
    Custom,
}

/// What a job runs across hosts.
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
        /// Optional render engine override, such as `"CYCLES"` or `"BLENDER_EEVEE"`.
        #[serde(default)]
        render_engine: Option<String>,
        /// Optional Cycles sample count override.
        #[serde(default)]
        samples: Option<u32>,
        /// Optional `[width, height]` pixel resolution override.
        #[serde(default)]
        resolution: Option<[u32; 2]>,
        /// Optional relative path of a Python script among the job's inputs (`--python`).
        #[serde(default)]
        python_script: Option<String>,
        /// If true, assemble rendered frames into `output.mp4` via ffmpeg on completion.
        #[serde(default)]
        encode_video: bool,
        /// Optional MP4 framerate (1-240). Defaults to 24 when omitted.
        #[serde(default)]
        video_fps: Option<u32>,
        /// Optional H.264 CRF quality (0 lossless - 51 worst). Defaults to 18 when omitted.
        #[serde(default)]
        video_crf: Option<u8>,
    },
    Container {
        image: String,
        #[serde(default)]
        command: Vec<String>,
        #[serde(default)]
        env: Vec<EnvVar>,
        #[serde(default = "default_one")]
        tasks: u32,
        #[serde(default = "default_true")]
        use_gpu: bool,
        #[serde(default)]
        #[ts(type = "number")]
        min_vram_bytes: u64,
        #[serde(default)]
        min_cuda: Option<String>,
        #[serde(default)]
        whole_host: bool,
    },
    Command {
        script: String,
        #[serde(default)]
        env: Vec<EnvVar>,
        #[serde(default = "default_one")]
        tasks: u32,
        #[serde(default)]
        #[ts(type = "number")]
        min_vram_bytes: u64,
        #[serde(default)]
        min_cuda: Option<String>,
        #[serde(default)]
        whole_host: bool,
    },
    Unreal {
        project_file: String,
        map: String,
        sequence: String,
        config: String,
        #[serde(default)]
        engine_version: Option<String>,
        frames: String,
        chunk_size: u32,
        /// If true, assemble rendered frames into `output.mp4` via ffmpeg on completion.
        #[serde(default)]
        encode_video: bool,
        /// Optional MP4 framerate (1-240). Defaults to 24 when omitted.
        #[serde(default)]
        video_fps: Option<u32>,
        /// Optional H.264 CRF quality (0 lossless - 51 worst). Defaults to 18 when omitted.
        #[serde(default)]
        video_crf: Option<u8>,
    },
    Unity {
        #[serde(default = "default_one")]
        #[ts(as = "Option<u32>", optional)]
        task_count: u32,
        project_dir: String,
        execute_method: String,
        #[serde(default)]
        build_target: Option<String>,
        #[serde(default)]
        engine_version: Option<String>,
        #[serde(default)]
        extra_args: Vec<String>,
        /// Pass `-nographics` (disables GPU; false by default so GPU lightmaps/renders work).
        #[serde(default)]
        no_graphics: bool,
    },
    /// Long-lived interactive GPU session (JupyterLab, ComfyUI, vLLM, or custom web UI).
    Session {
        runtime: SessionRuntime,
        image: String,
        #[serde(default)]
        command: Vec<String>,
        #[serde(default)]
        env: Vec<EnvVar>,
        /// Container port to expose through the coordinator reverse proxy.
        port: u16,
        /// Mount persistent per-user `/workspace` volume on the host.
        #[serde(default = "default_true")]
        persist_workspace: bool,
        #[serde(default = "default_true")]
        use_gpu: bool,
        #[serde(default)]
        #[ts(type = "number")]
        min_vram_bytes: u64,
        #[serde(default)]
        min_cuda: Option<String>,
        #[serde(default)]
        whole_host: bool,
        /// Identical containers to run. Above 1 (vLLM or custom only), the coordinator
        /// spreads requests to `/swarms/{job_id}/` across the ready replicas.
        #[serde(default = "default_one")]
        #[ts(as = "Option<u32>", optional)]
        replicas: u32,
    },
    /// Gang-scheduled multi-node distributed compute/training job (PyTorch DDP/FSDP, NCCL, etc.).
    Distributed {
        image: String,
        #[serde(default)]
        command: Vec<String>,
        #[serde(default)]
        env: Vec<EnvVar>,
        /// Number of hosts (nodes) to reserve simultaneously (`WORLD_SIZE` / `NNODES`).
        nodes: u32,
        /// Master rendezvous TCP port on rank-0 node (`MASTER_PORT`, default 29500).
        #[serde(default = "default_master_port")]
        master_port: u16,
        #[serde(default = "default_true")]
        use_gpu: bool,
        #[serde(default)]
        #[ts(type = "number")]
        min_vram_bytes: u64,
        #[serde(default)]
        min_cuda: Option<String>,
        /// Reserve all GPUs on each participating node (default true).
        #[serde(default = "default_true")]
        whole_host: bool,
    },
}

/// `POST /api/jobs`. Every input blob must already be uploaded.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CreateJob {
    /// Maximum concurrent tasks from the same job on one GPU or CPU slot.
    #[serde(default = "default_one")]
    #[ts(as = "Option<u32>", optional)]
    pub tasks_per_gpu: u32,
    pub name: String,
    pub spec: JobSpec,
    pub inputs: Vec<InputFile>,
    /// Empty means any host with the engine.
    pub target_hosts: Vec<HostId>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Job {
    /// Maximum concurrent tasks from the same job on one GPU or CPU slot.
    #[serde(default = "default_one")]
    pub tasks_per_gpu: u32,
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

impl Job {
    /// Coordinator path that spreads requests across a session's replicas.
    pub fn swarm_path(&self) -> Option<String> {
        matches!(self.spec, JobSpec::Session { replicas: 2.., .. })
            .then(|| format!("/swarms/{}/", self.id.0))
    }
}

/// The engine-specific slice of a job that one task executes.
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
        #[serde(default)]
        render_engine: Option<String>,
        #[serde(default)]
        samples: Option<u32>,
        #[serde(default)]
        resolution: Option<[u32; 2]>,
        #[serde(default)]
        python_script: Option<String>,
    },
    Container {
        image: String,
        #[serde(default)]
        command: Vec<String>,
        #[serde(default)]
        env: Vec<EnvVar>,
        task_index: u32,
        task_count: u32,
        use_gpu: bool,
        whole_host: bool,
    },
    Command {
        script: String,
        #[serde(default)]
        env: Vec<EnvVar>,
        task_index: u32,
        task_count: u32,
        whole_host: bool,
    },
    Unreal {
        project_file: String,
        map: String,
        sequence: String,
        config: String,
        #[serde(default)]
        engine_version: Option<String>,
        frames: Vec<i32>,
    },
    Unity {
        #[serde(default)]
        task_index: u32,
        #[serde(default = "default_one")]
        task_count: u32,
        project_dir: String,
        execute_method: String,
        #[serde(default)]
        build_target: Option<String>,
        #[serde(default)]
        engine_version: Option<String>,
        #[serde(default)]
        extra_args: Vec<String>,
        #[serde(default)]
        no_graphics: bool,
    },
    Session {
        runtime: SessionRuntime,
        image: String,
        #[serde(default)]
        command: Vec<String>,
        #[serde(default)]
        env: Vec<EnvVar>,
        port: u16,
        persist_workspace: bool,
        /// Workspace owner login (used to name per-user persistent volume on host).
        owner: UserLogin,
        /// Coordinator base path prefix (e.g. `/sessions/{task_id}`) for Jupyter `--ServerApp.base_url` etc.
        base_path: String,
        /// Per-session bearer/query token generated by coordinator for runtime auth when applicable.
        auth_token: String,
        use_gpu: bool,
        whole_host: bool,
    },
    Distributed {
        image: String,
        #[serde(default)]
        command: Vec<String>,
        #[serde(default)]
        env: Vec<EnvVar>,
        node_rank: u32,
        world_size: u32,
        master_addr: String,
        master_port: u16,
        use_gpu: bool,
        whole_host: bool,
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
    /// Coordinator-relative URL for interactive sessions once ready (e.g. `/sessions/{task_id}/`).
    /// Never exposes raw host IPs/ports directly to browsers; coordinator proxies to the agent's upstream.
    #[serde(default)]
    pub endpoint_url: Option<String>,
    /// If the host owner initiated a soft reclaim (60s grace), the UnixMs deadline before SIGKILL.
    #[serde(default)]
    #[ts(type = "number | null")]
    pub reclaim_deadline_at: Option<UnixMs>,
}

/// Everything an agent needs to run one attempt.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TaskAssignment {
    /// Maximum concurrent tasks from the same job on one GPU or CPU slot.
    #[serde(default = "default_one")]
    pub tasks_per_gpu: u32,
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

// ---------------------------------------------------------------------------
// Always-on services: one container pinned to one host, restarted until stopped.
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ServiceId(pub Uuid);

/// What a service runs. Changing any of it redeploys the container.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ServiceSpec {
    pub image: String,
    /// Empty runs the image's own entrypoint and command.
    #[serde(default)]
    pub command: Vec<String>,
    #[serde(default)]
    pub env: Vec<EnvVar>,
    /// Uploaded files, mounted at `/work`, which is also the working directory.
    #[serde(default)]
    pub inputs: Vec<InputFile>,
    #[serde(default)]
    pub use_gpu: bool,
    /// Mount a Docker volume at `/data` that outlives redeploys.
    #[serde(default)]
    pub persist_data: bool,
}

/// `POST /api/services` and `PUT /api/services/{id}`. Every input blob must already be uploaded.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CreateService {
    pub name: String,
    pub host: HostId,
    pub spec: ServiceSpec,
}

/// What a service is doing, as the dashboard shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ServiceState {
    /// Wanted running, and the agent has not reported this revision yet.
    Starting,
    Running,
    /// The container exited and is waiting to start again.
    Restarting,
    Stopped,
    /// The host's owner paused it, which stops its services until they resume.
    HostPaused,
    HostOffline,
}

/// The agent's view of one service container.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ServiceReport {
    pub id: ServiceId,
    /// The revision of the container the agent found.
    pub revision: u32,
    pub state: ServiceState,
    pub restart_count: u32,
    pub exit_code: Option<i32>,
    #[ts(type = "number | null")]
    pub started_at: Option<UnixMs>,
    /// Why the agent could not start the container, such as a failed pull.
    pub error: Option<String>,
}

/// One service an agent should run, sent in `SetServices`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ServiceAssignment {
    pub id: ServiceId,
    /// Bumped by every redeploy and restart. A container from another
    /// revision is replaced.
    pub revision: u32,
    pub name: String,
    pub spec: ServiceSpec,
    /// False when someone stopped the service.
    pub running: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Service {
    pub id: ServiceId,
    pub name: String,
    pub owner: UserLogin,
    pub host: HostId,
    pub spec: ServiceSpec,
    /// False after someone stopped it.
    pub running: bool,
    pub revision: u32,
    #[ts(type = "number")]
    pub created_at: UnixMs,
    #[ts(type = "number")]
    pub updated_at: UnixMs,
    pub state: ServiceState,
    pub restart_count: u32,
    pub exit_code: Option<i32>,
    #[ts(type = "number | null")]
    pub started_at: Option<UnixMs>,
    pub error: Option<String>,
}

#[cfg(test)]
mod service_tests {
    use super::*;

    #[test]
    fn service_messages_round_trip_and_minimal_specs_default() {
        let spec: ServiceSpec = serde_json::from_str(r#"{"image":"node:22"}"#).unwrap();
        assert_eq!(
            spec,
            ServiceSpec {
                image: "node:22".into(),
                command: vec![],
                env: vec![],
                inputs: vec![],
                use_gpu: false,
                persist_data: false,
            }
        );
        let id = ServiceId(Uuid::from_u128(3));
        let set = CoordinatorMessage::SetServices {
            services: vec![ServiceAssignment {
                id,
                revision: 2,
                name: "jinx".into(),
                spec,
                running: true,
            }],
        };
        let json = serde_json::to_value(&set).unwrap();
        assert_eq!(json["type"], "set_services");
        assert_eq!(
            serde_json::from_value::<CoordinatorMessage>(json).unwrap(),
            set
        );

        let reports = AgentMessage::ServiceReports {
            reports: vec![ServiceReport {
                id,
                revision: 2,
                state: ServiceState::Restarting,
                restart_count: 4,
                exit_code: Some(1),
                started_at: Some(1_700_000_000_000),
                error: None,
            }],
        };
        let json = serde_json::to_string(&reports).unwrap();
        assert_eq!(
            serde_json::from_str::<AgentMessage>(&json).unwrap(),
            reports
        );
    }
}

// ---------------------------------------------------------------------------
// Sandboxes: a long-lived, locked-down container on someone else's host that
// one member's AI agent works inside, through exec and file copies.
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SandboxId(pub Uuid);

/// The container a sandbox runs. Fixed for its life.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SandboxSpec {
    pub image: String,
    pub use_gpu: bool,
    /// Hard memory limit, swap included.
    #[ts(type = "number")]
    pub memory_bytes: u64,
    pub cpus: u32,
}

/// `POST /api/sandboxes`. Unset fields take the coordinator's defaults.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct OpenSandbox {
    pub host: HostId,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub image: Option<String>,
    #[serde(default)]
    pub use_gpu: bool,
    #[serde(default)]
    pub memory_gb: Option<f64>,
    #[serde(default)]
    pub cpus: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Sandbox {
    pub id: SandboxId,
    pub name: String,
    /// Who opened it. Only they and the host's owner can use or close it.
    pub owner: UserLogin,
    pub host: HostId,
    pub spec: SandboxSpec,
    #[ts(type = "number")]
    pub created_at: UnixMs,
    #[ts(type = "number")]
    pub last_used_at: UnixMs,
    /// When the coordinator closes it unless someone uses it first.
    #[ts(type = "number")]
    pub expires_at: UnixMs,
}

/// `GET /api/sandboxes`: the caller's sandboxes and those on hosts they own.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SandboxList {
    pub sandboxes: Vec<Sandbox>,
    /// Hosts whose owner turned sandboxes off.
    pub disabled_hosts: Vec<HostId>,
}

/// Work inside a sandbox. `POST /api/sandboxes/{id}/op` takes every op but
/// `Create` and `Remove`, which open and close it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "op", rename_all = "snake_case")]
#[ts(export)]
pub enum SandboxOp {
    Create {
        spec: SandboxSpec,
    },
    /// `sh -c command`. In the background it answers at once with a job id.
    Exec {
        command: String,
        #[serde(default)]
        workdir: Option<String>,
        #[serde(default)]
        timeout_secs: Option<u32>,
        #[serde(default)]
        background: bool,
    },
    /// Whether a background job ended, and the end of its output.
    JobOutput {
        job_id: String,
        #[serde(default)]
        tail_bytes: Option<u32>,
    },
    /// Extract this uploaded tar into `dest_dir`, made if missing.
    Upload {
        blob: BlobHash,
        dest_dir: String,
    },
    /// Upload a tar of `path` as a blob.
    Download {
        path: String,
    },
    Remove,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "reply", rename_all = "snake_case")]
#[ts(export)]
pub enum SandboxReply {
    Created,
    Exec(ExecOutput),
    Started {
        job_id: String,
    },
    Job(JobOutput),
    Uploaded,
    Downloaded {
        blob: BlobHash,
        #[ts(type = "number")]
        size_bytes: u64,
    },
    Removed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ExecOutput {
    /// `None` when the command was killed for running past its timeout.
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    /// What was cut, such as "stdout: kept the last 65536 of 120000 bytes".
    pub truncated: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct JobOutput {
    /// `None` while the job runs.
    pub exit_code: Option<i32>,
    /// The end of its stdout and stderr, merged.
    pub output: String,
    #[ts(type = "number")]
    pub output_bytes: u64,
    pub truncated: Option<String>,
}

#[cfg(test)]
mod sandbox_tests {
    use super::*;

    #[test]
    fn sandbox_messages_round_trip_with_tagged_ops() {
        let request = CoordinatorMessage::SandboxRequest {
            request_id: Uuid::from_u128(1),
            sandbox_id: SandboxId(Uuid::from_u128(2)),
            op: SandboxOp::Exec {
                command: "nvidia-smi".into(),
                workdir: None,
                timeout_secs: Some(30),
                background: false,
            },
        };
        let json = serde_json::to_value(&request).unwrap();
        assert_eq!(json["type"], "sandbox_request");
        assert_eq!(json["op"]["op"], "exec");
        assert_eq!(
            serde_json::from_value::<CoordinatorMessage>(json).unwrap(),
            request
        );
        let op: SandboxOp = serde_json::from_str(r#"{"op":"exec","command":"ls"}"#).unwrap();
        assert!(matches!(
            op,
            SandboxOp::Exec {
                background: false,
                timeout_secs: None,
                ..
            }
        ));

        let result = AgentMessage::SandboxResult {
            request_id: Uuid::from_u128(1),
            result: Ok(SandboxReply::Exec(ExecOutput {
                exit_code: Some(0),
                stdout: "ok".into(),
                stderr: String::new(),
                truncated: None,
            })),
        };
        let json = serde_json::to_string(&result).unwrap();
        assert_eq!(serde_json::from_str::<AgentMessage>(&json).unwrap(), result);
    }
}

package dev.hostinggpu.app

import kotlinx.serialization.ExperimentalSerializationApi
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonNamingStrategy

// Mirrors crates/protocol & web/src/gen/*.ts.
// Unknown enum values fall back to Unknown via coerceInputValues so forward-compatible additions never fail decoding.

@OptIn(ExperimentalSerializationApi::class)
val CoordinatorJson = Json {
    ignoreUnknownKeys = true
    coerceInputValues = true
    encodeDefaults = true
    namingStrategy = JsonNamingStrategy.SnakeCase
}

@Serializable
data class Me(
    val login: String,
    val displayName: String = "",
    val profilePicUrl: String? = null,
)

@Serializable
data class CoordinatorInfo(
    val dnsName: String? = null,
    val tailscaleIpv4: String? = null,
)

@Serializable
data class Member(
    val login: String,
    val displayName: String,
    val profilePicUrl: String? = null,
    val firstSeenMs: Long = 0,
    val lastSeenMs: Long = 0,
)

@Serializable
data class AgentBuild(
    val target: String,
    val os: String,
    val arch: String,
    val sizeBytes: Long,
    val sha256: String,
)

@Serializable
data class AndroidBuild(
    val sizeBytes: Long,
    val modifiedAt: Long,
    /** Null when the coordinator doesn't know it, which turns off forced updates. */
    val versionCode: Long? = null,
)

@Serializable
data class HostWithRecent(val host: Host, val recent: List<Telemetry>)

@Serializable
data class Host(
    val id: String,
    val owner: String,
    val spec: HostSpec,
    val status: HostStatus = HostStatus.Unknown,
    val lastSeen: Long,
)

@Serializable
enum class HostStatus {
    @SerialName("idle") Idle,
    @SerialName("busy") Busy,
    @SerialName("paused") Paused,
    @SerialName("offline") Offline,
    Unknown,
}

@Serializable
data class CpuSpec(
    val model: String = "",
    val physicalCores: Int = 0,
    val threads: Int = 0,
    val maxMhz: Int = 0,
)

@Serializable
data class DiskSpec(
    val mount: String,
    val totalBytes: Long,
)

@Serializable
data class EngineInstall(
    val engine: String,
    val version: String,
    val path: String,
    val source: String = "detected",
)

@Serializable
data class HostCapabilities(
    val docker: Boolean = false,
    val dockerGpu: Boolean = false,
    val ffmpeg: Boolean = false,
    val python: String? = null,
    val tailscaleIp: String? = null,
    /** False on a Windows host without Git for Windows, which has no `sh` for scripts. */
    val shell: Boolean = true,
)

@Serializable
data class HostSpec(
    val hostname: String,
    val gpus: List<GpuSpec>,
    val os: String = "",
    val kernel: String = "",
    val agentVersion: String = "",
    val cpu: CpuSpec = CpuSpec(),
    val ramBytes: Long = 0,
    val disks: List<DiskSpec> = emptyList(),
    val engines: List<EngineInstall> = emptyList(),
    val capabilities: HostCapabilities = HostCapabilities(),
)

@Serializable
data class GpuSpec(
    val name: String,
    val vramBytes: Long,
    val index: Int = 0,
    val vendor: String = "nvidia",
    val driverVersion: String = "",
    val cudaVersion: String? = null,
    val powerLimitW: Double? = null,
)

@Serializable
data class Telemetry(
    val at: Long,
    val cpuUtilPct: Double,
    val ramUsedBytes: Long,
    val gpus: List<GpuTelemetry>,
    val diskFreeBytes: Long = 0,
    val netRxBytesPerS: Long = 0,
    val netTxBytesPerS: Long = 0,
)

@Serializable
data class GpuTelemetry(
    val utilPct: Double,
    val vramUsedBytes: Long,
    val tempC: Double,
    val powerW: Double? = null,
    val index: Int = 0,
    val smClockMhz: Int? = null,
    val memClockMhz: Int? = null,
    val fanPct: Double? = null,
)

@Serializable
data class TelemetryRollup(
    val minute: Long,
    val cpuUtilAvg: Double,
    val ramUsedMax: Long,
    val gpus: List<GpuRollup> = emptyList(),
)

@Serializable
data class GpuRollup(
    val index: Int = 0,
    val utilAvg: Double,
    val vramUsedMax: Long,
    val tempMax: Double,
    val powerAvg: Double? = null,
)

@Serializable
data class Job(
    val id: String,
    val name: String,
    val submitter: String,
    val spec: JobSpec,
    val status: JobStatus = JobStatus.Unknown,
    val tasksTotal: Int,
    val tasksSucceeded: Int,
    val framesTotal: Int,
    val framesDone: Int,
    val error: String? = null,
    val createdAt: Long,
    val finishedAt: Long? = null,
    val targetHosts: List<String> = emptyList(),
    val tasksPerGpu: Int = 1,
)

/** Union view of JobSpec decoding the engine tag plus common per-engine fields for display. */
@Serializable
data class JobSpec(
    val engine: String,
    val runtime: String? = null,
    val image: String? = null,
    val port: Int? = null,
    val replicas: Int? = null,
    val persistWorkspace: Boolean = false,
    val useGpu: Boolean = true,
    val wholeHost: Boolean = false,
    val nodes: Int? = null,
    val script: String? = null,
    val blendFile: String? = null,
    val frames: String? = null,
    val executeMethod: String? = null,
    val projectFile: String? = null,
)

@Serializable
enum class JobStatus {
    @SerialName("queued") Queued,
    @SerialName("running") Running,
    @SerialName("succeeded") Succeeded,
    @SerialName("failed") Failed,
    @SerialName("cancelled") Cancelled,
    Unknown;

    val active get() = this == Queued || this == Running
}

@Serializable
data class Artifact(
    val taskId: String,
    val relPath: String,
    val frame: Int? = null,
    val hash: String,
    val sizeBytes: Long,
)

@Serializable
data class JobDetail(
    val job: Job,
    val tasks: List<Task>,
    val artifacts: List<Artifact> = emptyList(),
)

@Serializable
data class Task(
    val id: String,
    val index: Int,
    val payload: TaskPayload,
    val status: TaskStatus = TaskStatus.Unknown,
    val attempt: Int,
    val host: String? = null,
    val gpuIndex: Int? = null,
    val framesDone: Int,
    val frameProgress: Double? = null,
    val error: String? = null,
    val startedAt: Long? = null,
    val finishedAt: Long? = null,
    val endpointUrl: String? = null,
    val reclaimDeadlineAt: Long? = null,
)

@Serializable
data class TaskPayload(
    val engine: String,
    val frames: List<Int>? = null,
    val runtime: String? = null,
    val image: String? = null,
    val port: Int? = null,
    val nodeRank: Int? = null,
    val worldSize: Int? = null,
    val wholeHost: Boolean = false,
    val useGpu: Boolean = true,
)

@Serializable
enum class TaskStatus {
    @SerialName("queued") Queued,
    @SerialName("assigned") Assigned,
    @SerialName("running") Running,
    @SerialName("succeeded") Succeeded,
    @SerialName("failed") Failed,
    @SerialName("cancelled") Cancelled,
    Unknown,
}

@Serializable
data class InputFile(
    val relPath: String,
    val hash: String,
    val sizeBytes: Long,
)

@Serializable
data class BlobList(val hashes: List<String>)

@Serializable
data class ChatState(
    val messages: List<ChatMessage> = emptyList(),
    val bot: ChatBot = ChatBot.Unavailable,
    /** Every reaction on the latest messages, whatever `after` asked for. */
    val reactions: List<ChatReaction> = emptyList(),
)

/** One emoji on one chat message, and who reacted with it, oldest first. */
@Serializable
data class ChatReaction(val messageId: Long, val emoji: String, val logins: List<String> = emptyList())

/** A null [author] is the bot. */
@Serializable
data class ChatMessage(
    val id: Long,
    val author: String? = null,
    val displayName: String = "",
    val text: String,
    val createdAtMs: Long = 0,
    val toBot: Boolean = false,
)

@Serializable
enum class ChatBot {
    @SerialName("unavailable") Unavailable,
    @SerialName("idle") Idle,
    @SerialName("working") Working,
}

@Serializable
data class EnvVar(val key: String, val value: String)

/** What a service runs. Changing any of it redeploys the container. */
@Serializable
data class ServiceSpec(
    val image: String,
    val command: List<String> = emptyList(),
    val env: List<EnvVar> = emptyList(),
    val inputs: List<InputFile> = emptyList(),
    val useGpu: Boolean = false,
    val persistData: Boolean = false,
)

@Serializable
enum class ServiceState {
    @SerialName("starting") Starting,
    @SerialName("running") Running,
    @SerialName("restarting") Restarting,
    @SerialName("stopped") Stopped,
    @SerialName("host_paused") HostPaused,
    @SerialName("host_offline") HostOffline,
    Unknown,
}

/** An always-on container pinned to one host. `running` is false after someone stopped it. */
@Serializable
data class Service(
    val id: String,
    val name: String,
    val owner: String,
    val host: String,
    val spec: ServiceSpec,
    val running: Boolean = true,
    val revision: Long = 1,
    val createdAt: Long = 0,
    val updatedAt: Long = 0,
    val state: ServiceState = ServiceState.Unknown,
    val restartCount: Long = 0,
    val exitCode: Long? = null,
    val startedAt: Long? = null,
    val error: String? = null,
)

@Serializable
data class CreateService(val name: String, val host: String, val spec: ServiceSpec)

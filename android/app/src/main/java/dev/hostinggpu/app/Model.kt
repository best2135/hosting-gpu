package dev.hostinggpu.app

import kotlinx.serialization.ExperimentalSerializationApi
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonNamingStrategy

// Subsets of web/src/gen/*.ts. Fields the app does not show are left out and ignored when decoding.
// Each status field defaults to its enum's Unknown, so a value added to the coordinator later decodes as Unknown
// through coerceInputValues instead of failing the whole list.

@OptIn(ExperimentalSerializationApi::class)
val CoordinatorJson = Json {
    ignoreUnknownKeys = true
    coerceInputValues = true
    namingStrategy = JsonNamingStrategy.SnakeCase
}

@Serializable
data class Me(val login: String)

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
data class HostSpec(val hostname: String, val gpus: List<GpuSpec>)

@Serializable
data class GpuSpec(val name: String, val vramBytes: Long)

@Serializable
data class Telemetry(
    val at: Long,
    val cpuUtilPct: Double,
    val ramUsedBytes: Long,
    val gpus: List<GpuTelemetry>,
)

@Serializable
data class GpuTelemetry(
    val utilPct: Double,
    val vramUsedBytes: Long,
    val tempC: Double,
    val powerW: Double? = null,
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
)

/** The `engine` tag of the web's JobSpec union. The per-engine fields are not shown. */
@Serializable
data class JobSpec(val engine: String)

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
data class JobDetail(val job: Job, val tasks: List<Task>)

@Serializable
data class Task(
    val id: String,
    val index: Int,
    val payload: TaskPayload,
    val status: TaskStatus = TaskStatus.Unknown,
    val attempt: Int,
    val host: String? = null,
    val framesDone: Int,
    val frameProgress: Double? = null,
    val error: String? = null,
    val endpointUrl: String? = null,
    val reclaimDeadlineAt: Long? = null,
)

/** `frames` is set for blender and unreal tasks only. */
@Serializable
data class TaskPayload(val engine: String, val frames: List<Int>? = null)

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
data class ImproveState(val thread: ImproveThread? = null, val available: Boolean)

@Serializable
data class ImproveThread(
    val threadId: String,
    val link: String,
    val title: String,
    val status: String,
    val messages: List<ImproveMessage>,
)

@Serializable
data class ImproveMessage(val role: ImproveRole = ImproveRole.Unknown, val text: String, val createdAt: String? = null)

@Serializable
enum class ImproveRole {
    @SerialName("user") User,
    @SerialName("assistant") Assistant,
    @SerialName("system") System,
    Unknown,
}

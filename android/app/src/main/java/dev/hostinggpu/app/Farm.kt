package dev.hostinggpu.app

import java.util.Locale
import kotlin.math.abs
import kotlin.math.roundToInt

// Ports of web/src/lib/fleet.ts, workloads.ts, telemetry.ts and format.ts. FarmTest checks them against the web's output.

data class FleetStats(
    val hostsTotal: Int,
    val hostsOnline: Int,
    val hostsBusy: Int,
    val hostsPaused: Int,
    val gpusOnline: Int,
    val gpusInUse: Int,
    val vramTotal: Long,
    val vramUsed: Long,
    val jobsRunning: Int,
    val jobsQueued: Int,
    val sessionsRunning: Int,
)

private const val IN_USE_UTIL_PCT = 10

fun fleetStats(hosts: List<HostWithRecent>, jobs: List<Job>): FleetStats {
    val online = hosts.filter { it.host.status != HostStatus.Offline }
    val latest = online.mapNotNull { it.recent.lastOrNull() }
    return FleetStats(
        hostsTotal = hosts.size,
        hostsOnline = online.size,
        hostsBusy = online.count { it.host.status == HostStatus.Busy },
        hostsPaused = online.count { it.host.status == HostStatus.Paused },
        gpusOnline = online.sumOf { it.host.spec.gpus.size },
        gpusInUse = latest.sumOf { sample -> sample.gpus.count { it.utilPct >= IN_USE_UTIL_PCT } },
        vramTotal = online.sumOf { totalVram(it.host.spec) },
        vramUsed = latest.sumOf { usedVram(it) },
        jobsRunning = jobs.count { it.status == JobStatus.Running },
        jobsQueued = jobs.count { it.status == JobStatus.Queued },
        sessionsRunning = jobs.count { it.status == JobStatus.Running && it.spec.engine == "session" },
    )
}

data class Progress(val pct: Int, val label: String, val shortLabel: String)

private fun pct(fraction: Double) = (fraction * 100).roundToInt().coerceIn(0, 100)

/** `tasks` is null on the jobs list, which has no tasks, as on the web's jobs page before details load. */
fun jobProgress(job: Job, tasks: List<Task>? = null): Progress {
    if (job.framesTotal > 0) {
        val unit = if (job.framesTotal == 1) "frame" else "frames"
        return Progress(
            pct(job.framesDone.toDouble() / job.framesTotal),
            "${job.framesDone} / ${job.framesTotal} $unit",
            "${job.framesDone}/${job.framesTotal}",
        )
    }
    if (job.spec.engine == "session" && job.status == JobStatus.Running) {
        val session = tasks?.find { it.payload.engine == "session" }
        return when {
            session?.reclaimDeadlineAt != null -> Progress(100, "Reclaiming GPU", "Reclaiming")
            session?.endpointUrl != null -> Progress(100, "Session ready", "Ready")
            else -> Progress(35, "Starting container…", "Starting")
        }
    }
    val total = job.tasksTotal.coerceAtLeast(0)
    val succeeded = job.tasksSucceeded.coerceIn(0, total)
    val partial = tasks.orEmpty()
        .filter { it.status == TaskStatus.Running && it.frameProgress != null }
        .sumOf { it.frameProgress!!.coerceIn(0.0, 1.0) }
    val percent = when {
        job.status == JobStatus.Succeeded -> 100
        total > 0 -> pct((succeeded + partial) / total)
        else -> 0
    }
    val unit = when {
        job.spec.engine == "distributed" -> if (total == 1) "node" else "nodes"
        else -> if (total == 1) "task" else "tasks"
    }
    return Progress(percent, "$succeeded / $total $unit", "$succeeded/$total $unit")
}

private fun Task.runningFraction(): Double? = frameProgress?.takeIf { status == TaskStatus.Running }

fun taskProgressPct(task: Task): Int {
    if (task.status == TaskStatus.Succeeded) return 100
    val frames = task.payload.frames
    if (frames != null) {
        if (frames.isEmpty()) return 0
        return pct((task.framesDone + (task.runningFraction() ?: 0.0)) / frames.size)
    }
    return task.runningFraction()?.let(::pct) ?: 0
}

fun taskProgressText(task: Task): String {
    val frames = task.payload.frames
    if (frames != null) {
        val suffix = task.runningFraction()?.let { " (${(it * 100).roundToInt()}%)" } ?: ""
        return "${task.framesDone}/${frames.size}$suffix"
    }
    if (task.payload.engine == "session" && (task.status == TaskStatus.Running || task.status == TaskStatus.Assigned)) {
        return when {
            task.reclaimDeadlineAt != null -> "Reclaiming"
            task.endpointUrl != null -> "Ready"
            else -> "Starting…"
        }
    }
    return when (task.status) {
        TaskStatus.Succeeded -> "100%"
        TaskStatus.Running -> task.frameProgress?.let { "${(it * 100).roundToInt()}%" } ?: "Running"
        TaskStatus.Assigned -> "Starting"
        TaskStatus.Failed -> "Failed"
        TaskStatus.Cancelled -> "Cancelled"
        TaskStatus.Queued -> "Queued"
        TaskStatus.Unknown -> "Unknown"
    }
}

val ENGINE_LABELS = mapOf(
    "blender" to "Blender",
    "command" to "Script",
    "container" to "Container",
    "unreal" to "UE5",
    "unity" to "Unity",
    "session" to "Session",
    "distributed" to "Cluster",
)

fun engineLabel(engine: String) = ENGINE_LABELS[engine] ?: engine

fun sessionRuntimeLabel(runtime: String?): String = when (runtime) {
    "jupyter" -> "JupyterLab"
    "comfy_ui" -> "ComfyUI"
    "vllm" -> "vLLM"
    "custom" -> "Custom session"
    else -> "Session"
}

/** Returns `/swarms/{jobId}/` when a session job runs multiple replicas behind the coordinator swarm proxy. */
fun swarmPath(job: Job): String? =
    if (job.spec.engine == "session" && (job.spec.replicas ?: 1) > 1) "/swarms/${job.id}/" else null

fun isImageArtifact(relPath: String): Boolean {
    val lower = relPath.lowercase()
    return lower.endsWith(".png") || lower.endsWith(".jpg") || lower.endsWith(".jpeg") || lower.endsWith(".webp")
}

/** Matches `hostMatchesWorkload` on the web for live eligibility checks in the New Job form. */
fun hostMatchesEngine(host: Host, engine: String, useGpu: Boolean = true, minVramBytes: Long = 0L): Boolean {
    if (host.status == HostStatus.Offline || host.status == HostStatus.Paused) return false
    val spec = host.spec
    val caps = spec.capabilities
    val maxGpuVram = spec.gpus.maxOfOrNull { it.vramBytes } ?: 0L
    return when (engine) {
        "blender", "unreal", "unity" -> spec.engines.any { it.engine == engine }
        "command" -> minVramBytes <= 0L || maxGpuVram >= minVramBytes
        "container", "session", "distributed" -> {
            if (!caps.docker) return false
            if (useGpu && !caps.dockerGpu) return false
            if (useGpu && minVramBytes > 0L && maxGpuVram < minVramBytes) return false
            true
        }
        else -> true
    }
}

fun totalVram(spec: HostSpec) = spec.gpus.sumOf { it.vramBytes }

fun usedVram(sample: Telemetry) = sample.gpus.sumOf { it.vramUsedBytes }

fun meanGpuUtil(sample: Telemetry): Double? = sample.gpus.takeIf { it.isNotEmpty() }?.map { it.utilPct }?.average()

fun maxGpuTemp(sample: Telemetry): Double? = sample.gpus.maxOfOrNull { it.tempC }

fun totalGpuPower(sample: Telemetry): Double? =
    sample.gpus.mapNotNull { it.powerW }.takeIf { it.isNotEmpty() }?.sum()

fun gpuSummary(spec: HostSpec): String {
    if (spec.gpus.isEmpty()) return "No GPU"
    val names = spec.gpus.map { it.name.replace(Regex("^NVIDIA (GeForce )?"), "") }
    return if (names.size > 1 && names.all { it == names[0] }) "${names.size}× ${names[0]}" else names.joinToString(" + ")
}

private val BYTE_UNITS = listOf("B", "KiB", "MiB", "GiB", "TiB", "PiB")

fun formatBytes(bytes: Long, fractionDigits: Int = 1): String {
    var value = bytes.toDouble()
    var unit = 0
    while (abs(value) >= 1024 && unit < BYTE_UNITS.lastIndex) {
        value /= 1024
        unit += 1
    }
    val digits = if (unit == 0 || value >= 100) 0 else fractionDigits
    return String.format(Locale.US, "%.${digits}f %s", value, BYTE_UNITS[unit])
}

/** `17.9/24 GiB`, naming the unit once when both sides share it. */
fun formatUsage(used: Long, total: Long): String {
    val usedText = formatBytes(used)
    val totalText = formatBytes(total, 0)
    val unit = totalText.substringAfter(' ')
    return if (usedText.substringAfter(' ') == unit) "${usedText.substringBefore(' ')}/$totalText" else "$usedText/$totalText"
}

fun formatPct(pct: Double?) = pct?.let { "${it.roundToInt()}%" } ?: "—"

fun formatTemp(celsius: Double?) = celsius?.let { "${it.roundToInt()} °C" } ?: "—"

fun formatWatts(watts: Double?) = watts?.let { "${it.roundToInt()} W" } ?: "—"

fun formatAgo(unixMs: Long, now: Long): String {
    val seconds = (now - unixMs) / 1000
    return when {
        seconds < 60 -> "just now"
        seconds < 3600 -> "${seconds / 60}m ago"
        seconds < 86_400 -> "${seconds / 3600}h ago"
        else -> "${seconds / 86_400}d ago"
    }
}

/** The coordinator prefixes each user message with `[from <login>] `. */
fun improveSender(message: ImproveMessage): Pair<String, String> {
    if (message.role != ImproveRole.User) {
        return (if (message.role == ImproveRole.System) "System" else "T3 Code") to message.text
    }
    val match = Regex("""^\[from ([^\]\r\n]+)\]\s+""").find(message.text)
        ?: return "Unknown sender" to message.text
    return match.groupValues[1] to message.text.substring(match.range.last + 1)
}

/** Mirrors `threadStatus` in web/src/components/improve-page.tsx. */
fun improveStatus(status: String?): String = when (status) {
    null, "idle", "completed" -> "Idle"
    "waiting" -> "Waiting"
    "interrupted" -> "Interrupted"
    "failed" -> "Failed"
    "cancelled" -> "Cancelled"
    "rolled_back" -> "Rolled back"
    else -> "Working"
}

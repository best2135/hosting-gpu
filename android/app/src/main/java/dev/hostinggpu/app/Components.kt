package dev.hostinggpu.app

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.withTimeoutOrNull

/** The last good answer survives a failed refresh, as with the web's `useJson`. */
@Stable
class Polled<T> {
    var data by mutableStateOf<T?>(null)
    var error by mutableStateOf<String?>(null)

    /** True from [refresh] until a fetch that started after it ends. */
    var refreshing by mutableStateOf(false)
    var requests by mutableIntStateOf(0)
        private set

    fun refresh() {
        refreshing = true
        requests += 1
    }
}

private const val RETRY_MS = 3_000L
private const val MAX_RETRY_MS = 30_000L

/** Waits 3 s after the first failure in a row, doubling up to 30 s. */
fun retryDelayMs(failures: Int): Long = (RETRY_MS shl (failures - 1).coerceIn(0, 4)).coerceAtMost(MAX_RETRY_MS)

/**
 * Fetches now, then again every [intervalMs] or on [Polled.refresh], while the app is in the foreground.
 * After a failure it waits [retryDelayMs] instead, when that is longer.
 */
@Composable
fun <T> rememberPolled(key: Any?, intervalMs: (T?) -> Long = { 3_000 }, fetch: suspend () -> T): Polled<T> {
    val polled = remember(key) { Polled<T>() }
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    val currentFetch by rememberUpdatedState(fetch)
    val currentInterval by rememberUpdatedState(intervalMs)
    LaunchedEffect(polled, lifecycle) {
        lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) {
            var failures = 0
            while (true) {
                val answering = polled.requests
                try {
                    polled.data = currentFetch()
                    polled.error = null
                    failures = 0
                } catch (cancelled: CancellationException) {
                    throw cancelled
                } catch (failure: Exception) {
                    polled.error = failure.message ?: failure.toString()
                    failures += 1
                } finally {
                    if (polled.requests == answering) polled.refreshing = false
                }
                val wait = currentInterval(polled.data).let { if (failures == 0) it else maxOf(it, retryDelayMs(failures)) }
                withTimeoutOrNull(wait) { snapshotFlow { polled.requests }.first { it != answering } }
            }
        }
    }
    return polled
}

val CardShape = RoundedCornerShape(14.dp)

@Composable
fun FarmCard(modifier: Modifier = Modifier, onClick: (() -> Unit)? = null, content: @Composable ColumnScope.() -> Unit) {
    val border = BorderStroke(1.dp, farmColors.border)
    val color = MaterialTheme.colorScheme.surfaceContainer
    val body = @Composable { Column(Modifier.padding(16.dp), Arrangement.spacedBy(12.dp), content = content) }
    if (onClick == null) {
        Surface(modifier, CardShape, color, border = border) { body() }
    } else {
        Surface(onClick, modifier, shape = CardShape, color = color, border = border) { body() }
    }
}

@Composable
fun Muted(text: String, modifier: Modifier = Modifier, maxLines: Int = 1) {
    Text(
        text,
        modifier,
        color = farmColors.mutedForeground,
        style = MaterialTheme.typography.bodySmall,
        maxLines = maxLines,
        overflow = TextOverflow.Ellipsis,
    )
}

@Composable
fun Pill(label: String, dot: Color, foreground: Color) {
    Row(
        Modifier
            .clip(CircleShape)
            .background(dot.copy(alpha = 0.12f))
            .padding(horizontal = 10.dp, vertical = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Box(Modifier.size(6.dp).clip(CircleShape).background(dot))
        Text(label, color = foreground, fontSize = 12.sp, fontWeight = FontWeight.Medium, lineHeight = 14.sp)
    }
}

@Composable
fun HostStatusPill(status: HostStatus) {
    val c = farmColors
    when (status) {
        HostStatus.Idle -> Pill("Idle", c.idle, c.idleFg)
        HostStatus.Busy -> Pill("Busy", c.busy, c.busyFg)
        HostStatus.Paused -> Pill("Paused", c.paused, c.pausedFg)
        HostStatus.Offline -> Pill("Offline", c.offline, c.offlineFg)
        HostStatus.Unknown -> Pill("Unknown", c.offline, c.offlineFg)
    }
}

@Composable
fun JobStatusPill(status: JobStatus) {
    val c = farmColors
    when (status) {
        JobStatus.Queued -> Pill("Queued", c.paused, c.pausedFg)
        JobStatus.Running -> Pill("Running", c.busy, c.busyFg)
        JobStatus.Succeeded -> Pill("Succeeded", c.idle, c.idleFg)
        JobStatus.Failed -> Pill("Failed", c.failed, c.failed)
        JobStatus.Cancelled -> Pill("Cancelled", c.offline, c.offlineFg)
        JobStatus.Unknown -> Pill("Unknown", c.offline, c.offlineFg)
    }
}

@Composable
fun TaskStatusPill(status: TaskStatus) {
    when (status) {
        TaskStatus.Queued -> JobStatusPill(JobStatus.Queued)
        TaskStatus.Assigned -> Pill("Assigned", farmColors.busy, farmColors.busyFg)
        TaskStatus.Running -> JobStatusPill(JobStatus.Running)
        TaskStatus.Succeeded -> JobStatusPill(JobStatus.Succeeded)
        TaskStatus.Failed -> JobStatusPill(JobStatus.Failed)
        TaskStatus.Cancelled -> JobStatusPill(JobStatus.Cancelled)
        TaskStatus.Unknown -> JobStatusPill(JobStatus.Unknown)
    }
}

@Composable
fun EngineBadge(engine: String) {
    Text(
        engineLabel(engine),
        Modifier
            .clip(RoundedCornerShape(6.dp))
            .background(MaterialTheme.colorScheme.onSurface.copy(alpha = 0.08f))
            .padding(horizontal = 6.dp, vertical = 2.dp),
        fontSize = 11.sp,
        fontWeight = FontWeight.Medium,
        lineHeight = 14.sp,
    )
}

@Composable
fun Bar(fraction: Float, color: Color, modifier: Modifier = Modifier, height: Int = 6) {
    Box(
        modifier
            .fillMaxWidth()
            .height(height.dp)
            .clip(CircleShape)
            .background(farmColors.muted),
    ) {
        Box(
            Modifier
                .fillMaxWidth(fraction.coerceIn(0f, 1f))
                .height(height.dp)
                .clip(CircleShape)
                .background(color),
        )
    }
}

/** Running work uses the cyan accent, finished work its status color, waiting work the ink brand. */
@Composable
fun progressColor(running: Boolean, succeeded: Boolean, failed: Boolean, cancelled: Boolean): Color = when {
    succeeded -> farmColors.idle
    failed -> farmColors.failed
    cancelled -> farmColors.mutedForeground
    running -> farmColors.accent
    else -> MaterialTheme.colorScheme.primary
}

@Composable
fun jobProgressColor(status: JobStatus) = progressColor(
    running = status == JobStatus.Running,
    succeeded = status == JobStatus.Succeeded,
    failed = status == JobStatus.Failed,
    cancelled = status == JobStatus.Cancelled,
)

@Composable
fun taskProgressColor(status: TaskStatus) = progressColor(
    running = status == TaskStatus.Running || status == TaskStatus.Assigned,
    succeeded = status == TaskStatus.Succeeded,
    failed = status == TaskStatus.Failed,
    cancelled = status == TaskStatus.Cancelled,
)

@Composable
fun ErrorNote(message: String, modifier: Modifier = Modifier) {
    Text(
        message,
        modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(10.dp))
            .background(farmColors.failed.copy(alpha = 0.10f))
            .padding(12.dp),
        color = farmColors.failed,
        style = MaterialTheme.typography.bodySmall,
    )
}

@Composable
fun ScreenTitle(title: String, subtitle: String) {
    Column(Modifier.padding(bottom = 4.dp)) {
        Text(title, style = MaterialTheme.typography.headlineSmall)
        Muted(subtitle)
    }
}

package dev.hostinggpu.app

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.spring
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsPressedAsState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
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
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.em
import androidx.compose.ui.unit.sp
import androidx.core.net.toUri
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.delay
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
fun FarmCard(
    modifier: Modifier = Modifier,
    onClick: (() -> Unit)? = null,
    padding: PaddingValues = PaddingValues(14.dp),
    spacing: Dp = 12.dp,
    content: @Composable ColumnScope.() -> Unit,
) {
    val border = BorderStroke(1.dp, farmColors.border)
    val color = MaterialTheme.colorScheme.surfaceContainer
    val body = @Composable { Column(Modifier.padding(padding), Arrangement.spacedBy(spacing), content = content) }
    if (onClick == null) {
        Surface(modifier, CardShape, color, border = border) { body() }
    } else {
        val interaction = remember { MutableInteractionSource() }
        val pressed by interaction.collectIsPressedAsState()
        Surface(
            onClick = onClick,
            modifier = modifier.springPress(pressed, pressedScale = 0.98f),
            shape = CardShape,
            color = color,
            border = border,
            interactionSource = interaction,
        ) { body() }
    }
}

/** One card holding several rows split by hairlines, like a settings list. */
@Composable
fun <T> GroupCard(items: List<T>, row: @Composable (T) -> Unit) {
    FarmCard(padding = PaddingValues(0.dp), spacing = 0.dp) {
        items.forEachIndexed { i, item ->
            if (i > 0) HorizontalDivider(color = farmColors.border)
            row(item)
        }
    }
}

@Composable
fun Muted(text: String, modifier: Modifier = Modifier, maxLines: Int = 1, textAlign: TextAlign? = null) {
    Text(
        text,
        modifier,
        color = farmColors.mutedForeground,
        textAlign = textAlign,
        style = MaterialTheme.typography.bodySmall,
        maxLines = maxLines,
        overflow = TextOverflow.Ellipsis,
    )
}

/** A number in tabular monospace. */
@Composable
fun Num(
    text: String,
    modifier: Modifier = Modifier,
    fontSize: TextUnit = 12.sp,
    color: Color = Color.Unspecified,
    fontWeight: FontWeight = FontWeight.Normal,
    textAlign: TextAlign? = null,
) {
    Text(
        text,
        modifier,
        color = color,
        fontSize = fontSize,
        fontWeight = fontWeight,
        textAlign = textAlign,
        style = Mono,
        maxLines = 1,
        overflow = TextOverflow.Ellipsis,
    )
}

/** The one header row of a screen: a 24sp title, with [leading] before it and [actions] at the end. */
@Composable
fun TitleRow(
    title: String,
    modifier: Modifier = Modifier,
    leading: @Composable RowScope.() -> Unit = {},
    actions: @Composable RowScope.() -> Unit = {},
) {
    Row(
        modifier.fillMaxWidth().heightIn(min = 48.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        leading()
        Text(
            title,
            Modifier.weight(1f).semantics { heading() },
            fontSize = 24.sp,
            fontWeight = FontWeight.Bold,
            letterSpacing = (-0.02).em,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
        actions()
    }
}

/** A small uppercase label above a group, with an optional count at the end. */
@Composable
fun SectionLabel(text: String, trailing: String? = null) {
    Row(Modifier.fillMaxWidth().padding(top = 4.dp), verticalAlignment = Alignment.CenterVertically) {
        Text(
            text.uppercase(),
            Modifier.weight(1f).semantics { heading() },
            color = farmColors.mutedForeground,
            fontSize = 12.sp,
            fontWeight = FontWeight.SemiBold,
            letterSpacing = 0.06.em,
            maxLines = 1,
        )
        if (trailing != null) Num(trailing, color = farmColors.mutedForeground)
    }
}

/** A status as a word plus the dot and text colors that go with it. */
data class Tone(val label: String, val dot: Color, val fg: Color)

@Composable
fun hostTone(status: HostStatus): Tone {
    val c = farmColors
    return when (status) {
        HostStatus.Idle -> Tone("Idle", c.idle, c.idleFg)
        HostStatus.Busy -> Tone("Busy", c.busy, c.busyFg)
        HostStatus.Paused -> Tone("Paused", c.paused, c.pausedFg)
        HostStatus.Offline -> Tone("Offline", c.offline, c.offlineFg)
        HostStatus.Unknown -> Tone("Unknown", c.offline, c.offlineFg)
    }
}

@Composable
fun jobTone(status: JobStatus): Tone {
    val c = farmColors
    return when (status) {
        JobStatus.Queued -> Tone("Queued", c.paused, c.pausedFg)
        JobStatus.Running -> Tone("Running", c.busy, c.busyFg)
        JobStatus.Succeeded -> Tone("Succeeded", c.idle, c.idleFg)
        JobStatus.Failed -> Tone("Failed", c.failed, c.failed)
        JobStatus.Cancelled -> Tone("Cancelled", c.offline, c.offlineFg)
        JobStatus.Unknown -> Tone("Unknown", c.offline, c.offlineFg)
    }
}

@Composable
fun taskTone(status: TaskStatus): Tone = when (status) {
    TaskStatus.Queued -> jobTone(JobStatus.Queued)
    TaskStatus.Assigned -> Tone("Assigned", farmColors.busy, farmColors.busyFg)
    TaskStatus.Running -> jobTone(JobStatus.Running)
    TaskStatus.Succeeded -> jobTone(JobStatus.Succeeded)
    TaskStatus.Failed -> jobTone(JobStatus.Failed)
    TaskStatus.Cancelled -> jobTone(JobStatus.Cancelled)
    TaskStatus.Unknown -> jobTone(JobStatus.Unknown)
}

@Composable
fun StatusDot(color: Color, size: Dp = 8.dp) {
    Box(Modifier.size(size).clip(CircleShape).background(color))
}

@Composable
fun Pill(tone: Tone, shape: Shape = CircleShape, height: Dp = 28.dp) {
    Row(
        Modifier
            .height(height)
            .clip(shape)
            .background(tone.dot.copy(alpha = 0.14f))
            .padding(horizontal = if (shape == CircleShape) 10.dp else 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        StatusDot(tone.dot, 6.dp)
        Text(tone.label, color = tone.fg, fontSize = 12.sp, fontWeight = FontWeight.Medium, maxLines = 1)
    }
}

@Composable
fun EngineBadge(engine: String) {
    Box(
        Modifier.height(24.dp).clip(RoundedCornerShape(6.dp)).background(farmColors.track).padding(horizontal = 8.dp),
        contentAlignment = Alignment.Center,
    ) {
        Text(engineLabel(engine), fontSize = 12.sp, fontWeight = FontWeight.Medium, maxLines = 1)
    }
}

@Composable
fun Bar(fraction: Float, color: Color, modifier: Modifier = Modifier, height: Dp = 4.dp) {
    val animated by animateFloatAsState(
        targetValue = fraction.coerceIn(0f, 1f),
        animationSpec = spring(dampingRatio = 0.85f, stiffness = 220f),
        label = "barFill",
    )
    Box(
        modifier
            .fillMaxWidth()
            .height(height)
            .clip(CircleShape)
            .background(farmColors.track),
    ) {
        Box(
            Modifier
                .fillMaxWidth(animated)
                .height(height)
                .clip(CircleShape)
                .background(color),
        )
    }
}

/** Compact rounded back badge matching the app's header mark. */
@Composable
fun BackBadge(onBack: () -> Unit, description: String = "Back") {
    val interaction = remember { MutableInteractionSource() }
    val pressed by interaction.collectIsPressedAsState()
    val shape = RoundedCornerShape(8.dp)
    Box(
        Modifier
            .size(32.dp)
            .springPress(pressed, pressedScale = 0.88f)
            .clip(shape)
            .background(MaterialTheme.colorScheme.surfaceContainerHigh)
            .border(1.dp, farmColors.border, shape)
            .clickable(interactionSource = interaction, indication = null, role = Role.Button, onClick = onBack),
        contentAlignment = Alignment.Center,
    ) {
        Icon(painterResource(R.drawable.ic_arrow_left), description, Modifier.size(18.dp))
    }
}

/** One-tap copy pill with brief "Copied" confirmation. */
@Composable
fun CopyPill(value: String, label: String = "Copy") {
    val context = LocalContext.current
    var copied by remember(value) { mutableStateOf(false) }
    LaunchedEffect(copied) {
        if (copied) {
            delay(1_600)
            copied = false
        }
    }
    val interaction = remember { MutableInteractionSource() }
    val pressed by interaction.collectIsPressedAsState()
    Row(
        Modifier
            .springPress(pressed, pressedScale = 0.92f)
            .clip(RoundedCornerShape(8.dp))
            .background(if (copied) farmColors.idle.copy(alpha = 0.16f) else farmColors.selected)
            .clickable(interactionSource = interaction, indication = null, role = Role.Button) {
                val cm = context.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager
                cm?.setPrimaryClip(ClipData.newPlainText(label, value))
                copied = true
            }
            .padding(horizontal = 9.dp, vertical = 5.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(5.dp),
    ) {
        Icon(
            painterResource(R.drawable.ic_copy),
            contentDescription = null,
            modifier = Modifier.size(12.dp),
            tint = if (copied) farmColors.idleFg else MaterialTheme.colorScheme.onSurface,
        )
        Text(
            if (copied) "Copied" else label,
            fontSize = 11.sp,
            fontWeight = FontWeight.SemiBold,
            color = if (copied) farmColors.idleFg else MaterialTheme.colorScheme.onSurface,
        )
    }
}

/** Opens an http(s) URL in the phone's browser. */
fun openExternalUrl(context: Context, url: String) {
    try {
        val intent = Intent(Intent.ACTION_VIEW, url.toUri()).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        context.startActivity(intent)
    } catch (_: Exception) {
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

/**
 * Padding for a screen's scrolling list inside [AppFrame]. The list starts below the status bar, which the caller
 * pads outside the scroll so pull-to-refresh shows there, and ends above the floating nav it scrolls under.
 */
fun listPadding(frame: PaddingValues) =
    PaddingValues(start = 16.dp, end = 16.dp, top = 8.dp, bottom = frame.calculateBottomPadding() + 16.dp)

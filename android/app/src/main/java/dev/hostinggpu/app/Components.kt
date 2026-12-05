package dev.hostinggpu.app

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.spring
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Image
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
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.input.KeyboardActionHandler
import androidx.compose.foundation.text.input.TextFieldLineLimits
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.material3.AlertDialog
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
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.SolidColor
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

val CardShape = RoundedCornerShape(18.dp)

@Composable
fun FarmCard(
    modifier: Modifier = Modifier,
    onClick: (() -> Unit)? = null,
    padding: PaddingValues = PaddingValues(16.dp),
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

/** A number in Inter's tabular figures. */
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
        style = Tabular,
        maxLines = 1,
        overflow = TextOverflow.Ellipsis,
    )
}

/** A URL, path, filename or command in monospace. */
@Composable
fun Code(text: String, modifier: Modifier = Modifier, fontSize: TextUnit = 12.sp, color: Color = Color.Unspecified) {
    Text(text, modifier, color = color, fontSize = fontSize, style = Mono, maxLines = 1, overflow = TextOverflow.Ellipsis)
}

/** The one header row of a screen: a 26sp title, with [leading] before it and [actions] at the end. */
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
            fontSize = 26.sp,
            fontWeight = FontWeight.Bold,
            letterSpacing = (-0.025).em,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
        actions()
    }
}

/** A small uppercase label above a group, with an optional count or [action] at the end. */
@Composable
fun SectionLabel(text: String, trailing: String? = null, action: (@Composable () -> Unit)? = null) {
    Row(
        Modifier.fillMaxWidth().heightIn(min = 32.dp).padding(start = 4.dp, top = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            text.uppercase(),
            Modifier.weight(1f).semantics { heading() },
            color = farmColors.mutedForeground,
            fontSize = 11.5.sp,
            fontWeight = FontWeight.SemiBold,
            letterSpacing = 0.07.em,
            maxLines = 1,
        )
        if (trailing != null) Num(trailing, Modifier.padding(end = 4.dp), color = farmColors.mutedForeground)
        action?.invoke()
    }
}

/**
 * One selectable chip, used for every filter, engine, runtime, OS and host choice. The selected chip fills with the
 * ink color, so the choice reads at a glance in both themes.
 */
@Composable
fun ChoiceChip(
    label: String,
    selected: Boolean,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    role: Role = Role.Tab,
    count: String? = null,
    dot: Color? = null,
) {
    val scheme = MaterialTheme.colorScheme
    val bg by animateColorAsState(if (selected) scheme.primary else scheme.surfaceContainerHigh, spring(), label = "chipBg")
    val fg by animateColorAsState(if (selected) scheme.onPrimary else scheme.onSurface, spring(), label = "chipFg")
    val interaction = remember { MutableInteractionSource() }
    val pressed by interaction.collectIsPressedAsState()
    Row(
        modifier
            .springPress(pressed, pressedScale = 0.95f)
            .height(34.dp)
            .clip(CircleShape)
            .background(bg)
            .border(1.dp, if (selected) Color.Transparent else farmColors.border, CircleShape)
            .selectable(selected, interactionSource = interaction, indication = null, role = role, onClick = onClick)
            .padding(horizontal = 13.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        if (dot != null) StatusDot(dot, 6.dp)
        Text(label, color = fg, fontSize = 13.sp, fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Medium, maxLines = 1)
        if (count != null) Num(count, fontSize = 13.sp, color = fg.copy(alpha = 0.6f))
    }
}

/** A compact capsule button for secondary actions beside a label or inside a card. */
@Composable
fun SmallAction(
    label: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    icon: Int? = null,
    tint: Color? = null,
    enabled: Boolean = true,
) {
    val interaction = remember { MutableInteractionSource() }
    val pressed by interaction.collectIsPressedAsState()
    val fg = tint ?: MaterialTheme.colorScheme.onSurface
    Row(
        modifier
            .springPress(pressed, pressedScale = 0.93f)
            .height(30.dp)
            .clip(CircleShape)
            .background(tint?.copy(alpha = 0.14f) ?: farmColors.selected)
            .clickable(enabled = enabled, interactionSource = interaction, indication = null, role = Role.Button, onClick = onClick)
            .padding(horizontal = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(5.dp),
    ) {
        if (icon != null) Icon(painterResource(icon), null, Modifier.size(13.dp), tint = fg)
        Text(label, color = fg, fontSize = 12.sp, fontWeight = FontWeight.SemiBold, maxLines = 1)
    }
}

/** The app mark at the top left of the Hosts tab and first-run setup. */
@Composable
fun BrandMark() {
    val shape = RoundedCornerShape(11.dp)
    Box(
        Modifier
            .size(36.dp)
            .clip(shape)
            .background(MaterialTheme.colorScheme.surfaceContainerHigh)
            .border(1.dp, farmColors.border, shape),
        contentAlignment = Alignment.Center,
    ) { Image(painterResource(R.drawable.ic_logo), "hosting-gpu", Modifier.size(23.dp)) }
}

/**
 * A text field on a soft well that rings in the accent while focused and in red when [isError]. [code] sets it in
 * monospace for images, commands and paths; otherwise numbers use tabular figures.
 */
@Composable
fun FarmTextField(
    state: TextFieldState,
    modifier: Modifier = Modifier,
    placeholder: String = "",
    code: Boolean = false,
    multiline: Boolean = false,
    isError: Boolean = false,
    keyboardOptions: KeyboardOptions = KeyboardOptions.Default,
    onKeyboardAction: KeyboardActionHandler? = null,
    fontSize: TextUnit = 13.sp,
) {
    var focused by remember { mutableStateOf(false) }
    val shape = RoundedCornerShape(12.dp)
    val ring by animateColorAsState(
        when {
            isError -> farmColors.failed
            focused -> farmColors.accent
            else -> farmColors.border
        },
        spring(),
        label = "fieldRing",
    )
    val style = (if (code) Mono else Tabular).copy(
        fontSize = fontSize,
        lineHeight = fontSize * 1.4f,
        color = MaterialTheme.colorScheme.onSurface,
    )
    Box(
        modifier
            .fillMaxWidth()
            .heightIn(min = if (multiline) 96.dp else 44.dp)
            .clip(shape)
            .background(farmColors.muted)
            .border(if (focused) 1.5.dp else 1.dp, ring, shape)
            .padding(horizontal = 12.dp, vertical = 11.dp),
        contentAlignment = if (multiline) Alignment.TopStart else Alignment.CenterStart,
    ) {
        BasicTextField(
            state = state,
            modifier = Modifier.fillMaxWidth().onFocusChanged { focused = it.isFocused },
            lineLimits = if (multiline) TextFieldLineLimits.MultiLine(3, 8) else TextFieldLineLimits.SingleLine,
            textStyle = style,
            cursorBrush = SolidColor(farmColors.accent),
            keyboardOptions = keyboardOptions,
            onKeyboardAction = onKeyboardAction,
            decorator = { inner ->
                if (state.text.isEmpty() && placeholder.isNotEmpty()) {
                    Text(placeholder, style = style, color = farmColors.mutedForeground.copy(alpha = 0.7f), maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
                inner()
            },
        )
    }
}

/** A field with a small label above it. */
@Composable
fun LabeledField(label: String, modifier: Modifier = Modifier, field: @Composable () -> Unit) {
    Column(modifier, verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Text(label, color = farmColors.mutedForeground, fontSize = 12.sp, fontWeight = FontWeight.Medium, maxLines = 1)
        field()
    }
}

/** Material's alert dialog on the app's raised surface, with larger corners and the app's type. */
@Composable
fun FarmDialog(
    onDismiss: () -> Unit,
    title: String,
    confirm: @Composable () -> Unit,
    dismiss: (@Composable () -> Unit)? = null,
    body: @Composable () -> Unit,
) {
    AlertDialog(
        onDismissRequest = onDismiss,
        confirmButton = confirm,
        dismissButton = dismiss,
        title = { Text(title, fontSize = 19.sp, fontWeight = FontWeight.SemiBold, letterSpacing = (-0.01).em) },
        text = body,
        shape = RoundedCornerShape(24.dp),
        containerColor = MaterialTheme.colorScheme.surfaceContainerHigh,
        titleContentColor = MaterialTheme.colorScheme.onSurface,
        textContentColor = MaterialTheme.colorScheme.onSurface,
    )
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
            .background(tone.dot.copy(alpha = 0.13f))
            .padding(horizontal = if (shape == CircleShape) 11.dp else 8.dp),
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
        Modifier.height(24.dp).clip(RoundedCornerShape(7.dp)).background(farmColors.selected).padding(horizontal = 8.dp),
        contentAlignment = Alignment.Center,
    ) {
        Text(engineLabel(engine), fontSize = 12.sp, fontWeight = FontWeight.SemiBold, maxLines = 1)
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

/** A round back button sized to match the top glass capsule. */
@Composable
fun BackBadge(onBack: () -> Unit, description: String = "Back") {
    val interaction = remember { MutableInteractionSource() }
    val pressed by interaction.collectIsPressedAsState()
    val shape = CircleShape
    Box(
        Modifier
            .size(38.dp)
            .springPress(pressed, pressedScale = 0.88f)
            .clip(shape)
            .background(MaterialTheme.colorScheme.surfaceContainerHigh)
            .border(1.dp, farmColors.border, shape)
            .clickable(interactionSource = interaction, indication = null, role = Role.Button, onClick = onBack),
        contentAlignment = Alignment.Center,
    ) {
        Icon(painterResource(R.drawable.ic_arrow_left), description, Modifier.size(19.dp))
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
            .clip(CircleShape)
            .background(if (copied) farmColors.idle.copy(alpha = 0.16f) else farmColors.selected)
            .clickable(interactionSource = interaction, indication = null, role = Role.Button) {
                val cm = context.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager
                cm?.setPrimaryClip(ClipData.newPlainText(label, value))
                copied = true
            }
            .padding(horizontal = 10.dp, vertical = 6.dp),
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
            .clip(RoundedCornerShape(12.dp))
            .background(farmColors.failed.copy(alpha = 0.10f))
            .padding(horizontal = 14.dp, vertical = 12.dp),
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

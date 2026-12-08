package dev.hostinggpu.app

import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.spring
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.input.rememberTextFieldState
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import java.io.IOException
import kotlinx.coroutines.async
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.launch

enum class HistoryRange(val label: String, val minutes: Int) {
    M15("15m", 15),
    H1("1h", 60),
    H6("6h", 360),
    H24("24h", 1440),
}

data class HostDetailView(
    val entry: HostWithRecent,
    val history: List<TelemetryRollup>,
    val me: String?,
)

@Composable
fun HostDetailScreen(api: Api, hostId: String, contentPadding: PaddingValues, onBack: () -> Unit) {
    var rangeIndex by rememberSaveable { mutableIntStateOf(1) }
    val range = HistoryRange.entries[rangeIndex]
    val view = rememberPolled(Triple(api, hostId, range.minutes)) {
        coroutineScope {
            val hosts = async { api.hosts() }
            val history = async { runCatching { api.hostHistory(hostId, range.minutes) }.getOrDefault(emptyList()) }
            val me = async { runCatching { api.me().login }.getOrNull() }
            val entry = hosts.await().find { it.host.id == hostId }
                ?: throw IOException("Host not found.")
            HostDetailView(entry, history.await(), me.await())
        }
    }
    var actionBusy by remember { mutableStateOf(false) }
    var actionError by remember { mutableStateOf<String?>(null) }
    val scope = rememberCoroutineScope()

    HostDetailContent(
        view = view.data,
        error = actionError ?: view.error,
        refreshing = view.refreshing,
        onRefresh = view::refresh,
        range = range,
        onRange = { rangeIndex = it.ordinal },
        contentPadding = contentPadding,
        now = System.currentTimeMillis(),
        actionBusy = actionBusy,
        onBack = onBack,
        onTogglePause = { pause ->
            actionBusy = true
            actionError = null
            scope.launch {
                try {
                    api.setHostPaused(hostId, pause)
                    view.refresh()
                } catch (e: IOException) {
                    actionError = e.message ?: e.toString()
                } finally {
                    actionBusy = false
                }
            }
        },
        onAddEngine = { engine, path ->
            actionBusy = true
            actionError = null
            scope.launch {
                try {
                    api.addEngine(hostId, engine, path)
                    view.refresh()
                } catch (e: IOException) {
                    actionError = e.message ?: e.toString()
                } finally {
                    actionBusy = false
                }
            }
        },
        onRemoveEngine = { path ->
            actionBusy = true
            actionError = null
            scope.launch {
                try {
                    api.removeEngine(hostId, path)
                    view.refresh()
                } catch (e: IOException) {
                    actionError = e.message ?: e.toString()
                } finally {
                    actionBusy = false
                }
            }
        },
    )
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun HostDetailContent(
    view: HostDetailView?,
    error: String?,
    refreshing: Boolean,
    onRefresh: () -> Unit,
    range: HistoryRange,
    onRange: (HistoryRange) -> Unit,
    contentPadding: PaddingValues,
    now: Long,
    actionBusy: Boolean,
    onBack: () -> Unit,
    onTogglePause: (Boolean) -> Unit,
    onAddEngine: (String, String) -> Unit,
    onRemoveEngine: (String) -> Unit,
) {
    var showAddEngine by remember { mutableStateOf(false) }
    val host = view?.entry?.host
    val isOwner = host != null && view.me != null && host.owner == view.me

    PullToRefreshBox(refreshing, onRefresh, Modifier.fillMaxSize().padding(top = contentPadding.calculateTopPadding())) {
        LazyColumn(
            Modifier.fillMaxSize(),
            contentPadding = listPadding(contentPadding),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            item {
                TitleRow(
                    title = host?.spec?.hostname ?: "Host",
                    leading = { BackBadge(onBack, "Back to hosts") },
                    actions = { if (host != null) Pill(hostTone(host.status)) },
                )
                if (host != null) {
                    val sub = buildString {
                        append(host.owner)
                        if (host.spec.os.isNotEmpty()) append(" · ${host.spec.os}")
                    }
                    Muted(sub, Modifier.padding(start = 2.dp, top = 2.dp), maxLines = 2)
                }
            }

            if (error != null) item { ErrorNote(error) }
            if (view == null) {
                if (error == null) item { Muted("Loading host…") }
                return@LazyColumn
            }

            val entry = view.entry
            val latest = entry.recent.lastOrNull()
            val offline = entry.host.status == HostStatus.Offline

            if (isOwner && !offline) {
                item {
                    val paused = entry.host.status == HostStatus.Paused
                    Button(
                        onClick = { onTogglePause(!paused) },
                        enabled = !actionBusy,
                        modifier = Modifier.fillMaxWidth().height(48.dp),
                        shape = RoundedCornerShape(14.dp),
                        colors = ButtonDefaults.buttonColors(
                            containerColor = if (paused) farmColors.idle else MaterialTheme.colorScheme.surfaceContainerHigh,
                            contentColor = if (paused) Color.Black else MaterialTheme.colorScheme.onSurface,
                        ),
                        border = if (paused) null else BorderStroke(1.dp, farmColors.border),
                    ) {
                        Icon(
                            painterResource(if (paused) R.drawable.ic_play else R.drawable.ic_pause),
                            contentDescription = null,
                            modifier = Modifier.size(16.dp),
                        )
                        Spacer(Modifier.width(8.dp))
                        Text(
                            if (actionBusy) "Updating…" else if (paused) "Resume accepting jobs" else "Pause host",
                            fontSize = 15.sp,
                            fontWeight = FontWeight.SemiBold,
                        )
                    }
                }
            }

            // Per-GPU live telemetry cards
            if (entry.host.spec.gpus.isNotEmpty()) {
                item { SectionLabel("GPUs", "${entry.host.spec.gpus.size}") }
                item {
                    GroupCard(entry.host.spec.gpus) { gpu ->
                        val sample = latest?.gpus?.getOrNull(gpu.index) ?: latest?.gpus?.firstOrNull()
                        GpuDetailRow(gpu, sample, offline)
                    }
                }
            }

            // Telemetry history charts
            item { SectionLabel("Telemetry", action = { RangeControl(range, onRange) }) }

            item {
                val gpuSeries = if (view.history.size >= 2) {
                    view.history.map { rollup ->
                        rollup.gpus.takeIf { it.isNotEmpty() }?.map { it.utilAvg }?.average()?.toFloat() ?: 0f
                    }
                } else {
                    entry.recent.map { sample -> meanGpuUtil(sample)?.toFloat() ?: 0f }
                }
                val tempSeries = if (view.history.size >= 2) {
                    view.history.map { rollup ->
                        rollup.gpus.maxOfOrNull { it.tempMax }?.toFloat() ?: 0f
                    }
                } else {
                    entry.recent.map { sample -> maxGpuTemp(sample)?.toFloat() ?: 0f }
                }
                val cpuSeries = if (view.history.size >= 2) {
                    view.history.map { it.cpuUtilAvg.toFloat() }
                } else {
                    entry.recent.map { it.cpuUtilPct.toFloat() }
                }

                Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                    Row(Modifier.fillMaxWidth().height(IntrinsicSize.Min), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                        SparklineCard(
                            title = "GPU util",
                            current = formatPct(latest?.let(::meanGpuUtil)),
                            values = gpuSeries,
                            maxValue = 100f,
                            color = farmColors.accent,
                            modifier = Modifier.weight(1f),
                        )
                        SparklineCard(
                            title = "GPU temp",
                            current = formatTemp(latest?.let(::maxGpuTemp)),
                            values = tempSeries,
                            maxValue = 100f,
                            color = farmColors.paused,
                            modifier = Modifier.weight(1f),
                        )
                    }
                    SparklineCard(
                        title = "CPU util",
                        current = formatPct(latest?.cpuUtilPct),
                        values = cpuSeries,
                        maxValue = 100f,
                        color = farmColors.busy,
                        modifier = Modifier.fillMaxWidth(),
                    )
                }
            }

            // Engines
            item {
                SectionLabel(
                    "Engines",
                    action = if (isOwner && !offline) {
                        { SmallAction("Add engine", { showAddEngine = true }, icon = R.drawable.ic_plus) }
                    } else {
                        null
                    },
                )
            }
            item {
                val engines = entry.host.spec.engines
                if (engines.isEmpty()) {
                    FarmCard { Muted("No render engines detected on this host.") }
                } else {
                    GroupCard(engines) { eng ->
                        Row(
                            Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 13.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(12.dp),
                        ) {
                            EngineBadge(eng.engine)
                            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                                Row(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
                                    Num(eng.version, fontSize = 14.sp, fontWeight = FontWeight.SemiBold)
                                    Muted(eng.source)
                                }
                                Code(eng.path, fontSize = 11.sp, color = farmColors.mutedForeground)
                            }
                            if (isOwner && !offline && eng.source == "custom") {
                                Text(
                                    "Remove",
                                    modifier = Modifier
                                        .clip(RoundedCornerShape(6.dp))
                                        .clickable(enabled = !actionBusy, role = Role.Button) { onRemoveEngine(eng.path) }
                                        .padding(horizontal = 6.dp, vertical = 4.dp),
                                    color = farmColors.failed,
                                    fontSize = 12.sp,
                                    fontWeight = FontWeight.Medium,
                                )
                            }
                        }
                    }
                }
            }

            // Hardware & Capabilities
            item { SectionLabel("Hardware & capabilities") }
            item {
                val spec = entry.host.spec
                val caps = spec.capabilities
                val rows = buildList {
                    if (spec.cpu.model.isNotEmpty()) {
                        add("CPU" to "${spec.cpu.model} (${spec.cpu.physicalCores}c/${spec.cpu.threads}t)")
                    }
                    if (spec.ramBytes > 0) {
                        val ramText = latest?.let { "${formatUsage(it.ramUsedBytes, spec.ramBytes)}" } ?: formatBytes(spec.ramBytes, 0)
                        add("Memory" to ramText)
                    }
                    if (spec.disks.isNotEmpty()) {
                        val totalDisk = spec.disks.sumOf { it.totalBytes }
                        add("Storage" to "${formatBytes(totalDisk, 0)} (${spec.disks.size} ${if (spec.disks.size == 1) "disk" else "disks"})")
                    }
                    if (spec.kernel.isNotEmpty()) add("Kernel" to spec.kernel)
                    if (caps.tailscaleIp != null) add("Tailscale IP" to caps.tailscaleIp)
                    if (spec.agentVersion.isNotEmpty()) add("Agent" to "v${spec.agentVersion}")
                    add("Last seen" to formatAgo(entry.host.lastSeen, now))
                }
                Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    FlowRow(
                        Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                        verticalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        CapabilityChip("Docker", caps.docker)
                        CapabilityChip("Docker GPU", caps.dockerGpu)
                        CapabilityChip("FFmpeg", caps.ffmpeg)
                        if (caps.python != null) CapabilityChip("Py ${caps.python}", true)
                        if (!caps.shell) CapabilityChip("No sh: install Git for Windows", false)
                    }
                    GroupCard(rows) { (label, value) ->
                        Row(
                            Modifier.fillMaxWidth().heightIn(min = 46.dp).padding(horizontal = 16.dp, vertical = 10.dp),
                            horizontalArrangement = Arrangement.SpaceBetween,
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Text(label, color = farmColors.mutedForeground, fontSize = 13.sp)
                            Num(
                                value,
                                Modifier.padding(start = 16.dp),
                                fontSize = 13.sp,
                                fontWeight = FontWeight.Medium,
                                color = MaterialTheme.colorScheme.onSurface,
                            )
                        }
                    }
                }
            }
        }
    }

    if (showAddEngine) {
        AddEngineDialog(
            onDismiss = { showAddEngine = false },
            onAdd = { engine, path ->
                showAddEngine = false
                onAddEngine(engine, path)
            },
        )
    }
}

@Composable
private fun GpuDetailRow(gpu: GpuSpec, sample: GpuTelemetry?, offline: Boolean) {
    Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween, verticalAlignment = Alignment.CenterVertically) {
            Text(
                gpu.name.replace(Regex("^NVIDIA (GeForce )?"), ""),
                Modifier.weight(1f),
                fontSize = 16.sp,
                fontWeight = FontWeight.SemiBold,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            val meta = listOfNotNull(
                gpu.cudaVersion?.let { "CUDA $it" },
                gpu.driverVersion.takeIf { it.isNotEmpty() },
            ).joinToString(" · ")
            if (meta.isNotEmpty()) Muted(meta)
        }
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(16.dp)) {
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(7.dp)) {
                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                    Muted("GPU")
                    Num(if (offline) "—" else formatPct(sample?.utilPct), fontSize = 13.sp, fontWeight = FontWeight.Medium)
                }
                Bar(if (offline) 0f else ((sample?.utilPct ?: 0.0) / 100.0).toFloat(), farmColors.busy, height = 5.dp)
            }
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(7.dp)) {
                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                    Muted("VRAM")
                    Num(
                        if (offline || sample == null) formatBytes(gpu.vramBytes, 0)
                        else formatUsage(sample.vramUsedBytes, gpu.vramBytes),
                        fontSize = 13.sp,
                        fontWeight = FontWeight.Medium,
                    )
                }
                val vramFrac = if (offline || sample == null || gpu.vramBytes <= 0) 0f
                else (sample.vramUsedBytes.toDouble() / gpu.vramBytes).toFloat()
                Bar(vramFrac, farmColors.accent, height = 5.dp)
            }
        }
        if (!offline && sample != null) {
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                Readout(null, formatTemp(sample.tempC))
                Readout(null, formatWatts(sample.powerW))
                sample.fanPct?.let { Readout("Fan", formatPct(it)) }
                sample.smClockMhz?.let { Readout(null, "$it MHz") }
            }
        }
    }
}

/** The telemetry window as an iOS-style segmented control. */
@Composable
private fun RangeControl(range: HistoryRange, onRange: (HistoryRange) -> Unit) {
    Row(
        Modifier
            .height(30.dp)
            .clip(CircleShape)
            .background(farmColors.track)
            .padding(2.dp)
            .selectableGroup(),
    ) {
        HistoryRange.entries.forEach { item ->
            val selected = item == range
            val bg by animateColorAsState(
                if (selected) MaterialTheme.colorScheme.surfaceContainerHigh else Color.Transparent,
                spring(),
                label = "rangeBg",
            )
            Box(
                Modifier
                    .fillMaxHeight()
                    .shadow(if (selected) 1.dp else 0.dp, CircleShape)
                    .clip(CircleShape)
                    .background(bg)
                    .selectable(selected, role = Role.Tab) { onRange(item) }
                    .padding(horizontal = 11.dp),
                contentAlignment = Alignment.Center,
            ) {
                Num(
                    item.label,
                    fontSize = 12.sp,
                    fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Medium,
                    color = if (selected) MaterialTheme.colorScheme.onSurface else farmColors.mutedForeground,
                )
            }
        }
    }
}

@Composable
private fun SparklineCard(
    title: String,
    current: String,
    values: List<Float>,
    maxValue: Float,
    color: Color,
    modifier: Modifier = Modifier,
) {
    val grid = farmColors.border
    FarmCard(modifier.fillMaxHeight(), padding = PaddingValues(horizontal = 14.dp, vertical = 14.dp), spacing = 10.dp) {
        Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                StatusDot(color, 6.dp)
                Muted(title)
            }
            Num(current, fontSize = 20.sp, fontWeight = FontWeight.SemiBold)
        }
        Canvas(Modifier.fillMaxWidth().height(56.dp)) {
            // Quarter gridlines give the line a scale without axis labels.
            val inset = 4.dp.toPx()
            val plot = size.height - inset * 2
            for (q in 0..4) {
                val y = inset + plot * q / 4f
                drawLine(grid, Offset(0f, y), Offset(size.width, y), strokeWidth = 1.dp.toPx() * if (q == 4) 1f else 0.6f)
            }
            if (values.size < 2) return@Canvas
            val top = maxOf(maxValue, values.maxOrNull() ?: 1f, 1f)
            val stepX = size.width / (values.size - 1)
            val line = Path()
            val fill = Path()
            var last = Offset.Zero
            values.forEachIndexed { idx, v ->
                val x = idx * stepX
                val y = inset + plot - (v.coerceIn(0f, top) / top) * plot
                last = Offset(x, y)
                if (idx == 0) {
                    line.moveTo(x, y)
                    fill.moveTo(x, size.height)
                    fill.lineTo(x, y)
                } else {
                    line.lineTo(x, y)
                    fill.lineTo(x, y)
                }
            }
            fill.lineTo(size.width, size.height)
            fill.close()

            drawPath(
                path = fill,
                brush = Brush.verticalGradient(0f to color.copy(alpha = 0.22f), 1f to color.copy(alpha = 0.0f)),
            )
            drawPath(
                path = line,
                color = color,
                style = Stroke(width = 2.dp.toPx(), cap = StrokeCap.Round, join = StrokeJoin.Round),
            )
            // The live end of the series, haloed so it reads as "now".
            drawCircle(color.copy(alpha = 0.22f), radius = 6.dp.toPx(), center = last.copy(x = last.x - 1.dp.toPx()))
            drawCircle(color, radius = 3.dp.toPx(), center = last.copy(x = last.x - 1.dp.toPx()))
        }
    }
}

@Composable
private fun CapabilityChip(label: String, enabled: Boolean) {
    Row(
        Modifier
            .height(28.dp)
            .clip(CircleShape)
            .background(if (enabled) farmColors.idle.copy(alpha = 0.13f) else MaterialTheme.colorScheme.surfaceContainerHigh)
            .border(1.dp, if (enabled) Color.Transparent else farmColors.border, CircleShape)
            .padding(horizontal = 11.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        StatusDot(if (enabled) farmColors.idle else farmColors.offline, 6.dp)
        Text(
            label,
            fontSize = 12.sp,
            fontWeight = FontWeight.Medium,
            color = if (enabled) farmColors.idleFg else farmColors.mutedForeground,
        )
    }
}

@Composable
private fun AddEngineDialog(onDismiss: () -> Unit, onAdd: (String, String) -> Unit) {
    val engines = listOf("blender", "unity", "unreal")
    var selected by remember { mutableStateOf("blender") }
    val pathState = rememberTextFieldState()

    FarmDialog(
        onDismiss = onDismiss,
        title = "Add custom engine",
        confirm = {
            TextButton(
                onClick = { onAdd(selected, pathState.text.toString().trim()) },
                enabled = pathState.text.isNotBlank(),
            ) { Text("Add", fontWeight = FontWeight.SemiBold) }
        },
        dismiss = { TextButton(onDismiss) { Text("Cancel") } },
    ) {
        Column(verticalArrangement = Arrangement.spacedBy(14.dp)) {
            Row(Modifier.selectableGroup(), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                engines.forEach { eng ->
                    ChoiceChip(engineLabel(eng), eng == selected, { selected = eng }, role = Role.RadioButton)
                }
            }
            LabeledField("Executable path") {
                FarmTextField(pathState, placeholder = "/opt/blender-4.5/blender", code = true, fontSize = 12.sp)
            }
        }
    }
}

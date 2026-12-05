package dev.hostinggpu.app

import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.spring
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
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
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.input.TextFieldLineLimits
import androidx.compose.foundation.text.input.rememberTextFieldState
import androidx.compose.material3.AlertDialog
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
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.SolidColor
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
                    Muted(sub, maxLines = 2)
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
                        modifier = Modifier.fillMaxWidth().height(44.dp),
                        shape = RoundedCornerShape(12.dp),
                        colors = ButtonDefaults.buttonColors(
                            containerColor = if (paused) farmColors.idle else farmColors.selected,
                            contentColor = if (paused) Color.Black else MaterialTheme.colorScheme.onSurface,
                        ),
                    ) {
                        Icon(
                            painterResource(if (paused) R.drawable.ic_play else R.drawable.ic_pause),
                            contentDescription = null,
                            modifier = Modifier.size(16.dp),
                        )
                        Text(
                            if (actionBusy) "Updating…" else if (paused) "  Resume accepting jobs" else "  Pause host",
                            fontSize = 14.sp,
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
            item {
                Row(
                    Modifier.fillMaxWidth().padding(top = 4.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween,
                ) {
                    Text(
                        "TELEMETRY",
                        color = farmColors.mutedForeground,
                        fontSize = 12.sp,
                        fontWeight = FontWeight.SemiBold,
                    )
                    Row(Modifier.selectableGroup(), horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                        HistoryRange.entries.forEach { item ->
                            val selected = item == range
                            val bg by animateColorAsState(
                                if (selected) farmColors.selected else Color.Transparent,
                                spring(),
                                label = "rangeBg",
                            )
                            Box(
                                Modifier
                                    .clip(CircleShape)
                                    .background(bg)
                                    .border(1.dp, if (selected) farmColors.border else Color.Transparent, CircleShape)
                                    .selectable(selected, role = Role.Tab) { onRange(item) }
                                    .padding(horizontal = 9.dp, vertical = 4.dp),
                            ) {
                                Num(
                                    item.label,
                                    fontSize = 11.sp,
                                    fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Normal,
                                    color = if (selected) MaterialTheme.colorScheme.onSurface else farmColors.mutedForeground,
                                )
                            }
                        }
                    }
                }
            }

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
                    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                        SparklineCard(
                            title = "GPU Util",
                            current = formatPct(latest?.let(::meanGpuUtil)),
                            values = gpuSeries,
                            maxValue = 100f,
                            color = farmColors.accent,
                            modifier = Modifier.weight(1f),
                        )
                        SparklineCard(
                            title = "GPU Temp",
                            current = formatTemp(latest?.let(::maxGpuTemp)),
                            values = tempSeries,
                            maxValue = 100f,
                            color = farmColors.paused,
                            modifier = Modifier.weight(1f),
                        )
                    }
                    SparklineCard(
                        title = "CPU Utilization",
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
                Row(
                    Modifier.fillMaxWidth().padding(top = 4.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween,
                ) {
                    Text(
                        "ENGINES",
                        color = farmColors.mutedForeground,
                        fontSize = 12.sp,
                        fontWeight = FontWeight.SemiBold,
                    )
                    if (isOwner && !offline) {
                        Box(
                            Modifier
                                .clip(RoundedCornerShape(7.dp))
                                .background(farmColors.selected)
                                .clickable(role = Role.Button) { showAddEngine = true }
                                .padding(horizontal = 10.dp, vertical = 4.dp),
                        ) {
                            Text("+ Add engine", fontSize = 11.sp, fontWeight = FontWeight.SemiBold)
                        }
                    }
                }
            }
            item {
                val engines = entry.host.spec.engines
                if (engines.isEmpty()) {
                    FarmCard { Muted("No render engines detected on this host.") }
                } else {
                    GroupCard(engines) { eng ->
                        Row(
                            Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = 11.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(10.dp),
                        ) {
                            EngineBadge(eng.engine)
                            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                                Row(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
                                    Num(eng.version, fontSize = 12.sp, fontWeight = FontWeight.Medium)
                                    Muted("· ${eng.source}")
                                }
                                Muted(eng.path, maxLines = 1)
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
                Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        CapabilityChip("Docker", caps.docker)
                        CapabilityChip("Docker GPU", caps.dockerGpu)
                        CapabilityChip("FFmpeg", caps.ffmpeg)
                        if (caps.python != null) CapabilityChip("Py ${caps.python}", true)
                    }
                    GroupCard(rows) { (label, value) ->
                        Row(
                            Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = 10.dp),
                            horizontalArrangement = Arrangement.SpaceBetween,
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Muted(label)
                            Num(
                                value,
                                Modifier.padding(start = 12.dp),
                                fontSize = 12.sp,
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
    Column(Modifier.fillMaxWidth().padding(14.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween, verticalAlignment = Alignment.CenterVertically) {
            Text(
                gpu.name.replace(Regex("^NVIDIA (GeForce )?"), ""),
                Modifier.weight(1f),
                fontSize = 14.sp,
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
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(14.dp)) {
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                    Muted("GPU")
                    Num(if (offline) "—" else formatPct(sample?.utilPct))
                }
                Bar(if (offline) 0f else ((sample?.utilPct ?: 0.0) / 100.0).toFloat(), farmColors.accent)
            }
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                    Muted("VRAM")
                    Num(
                        if (offline || sample == null) formatBytes(gpu.vramBytes, 0)
                        else formatUsage(sample.vramUsedBytes, gpu.vramBytes),
                    )
                }
                val vramFrac = if (offline || sample == null || gpu.vramBytes <= 0) 0f
                else (sample.vramUsedBytes.toDouble() / gpu.vramBytes).toFloat()
                Bar(vramFrac, farmColors.accent)
            }
        }
        if (!offline && sample != null) {
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                Num(formatTemp(sample.tempC), color = farmColors.mutedForeground)
                Num(formatWatts(sample.powerW), color = farmColors.mutedForeground)
                sample.fanPct?.let { Num("Fan ${formatPct(it)}", color = farmColors.mutedForeground) }
                sample.smClockMhz?.let { Num("$it MHz", color = farmColors.mutedForeground) }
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
    FarmCard(modifier, padding = PaddingValues(12.dp), spacing = 8.dp) {
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween, verticalAlignment = Alignment.CenterVertically) {
            Muted(title)
            Num(current, fontSize = 13.sp, fontWeight = FontWeight.SemiBold)
        }
        Canvas(Modifier.fillMaxWidth().height(54.dp)) {
            if (values.size < 2) {
                drawLine(
                    color = color.copy(alpha = 0.25f),
                    start = Offset(0f, size.height * 0.75f),
                    end = Offset(size.width, size.height * 0.75f),
                    strokeWidth = 2f,
                )
                return@Canvas
            }
            val top = maxOf(maxValue, values.maxOrNull() ?: 1f, 1f)
            val stepX = size.width / (values.size - 1)
            val line = Path()
            val fill = Path()
            values.forEachIndexed { idx, v ->
                val x = idx * stepX
                val y = size.height - (v.coerceIn(0f, top) / top) * (size.height - 6f) - 3f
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
                brush = Brush.verticalGradient(0f to color.copy(alpha = 0.26f), 1f to color.copy(alpha = 0.0f)),
            )
            drawPath(
                path = line,
                color = color,
                style = Stroke(width = 2.2.dp.toPx(), cap = StrokeCap.Round, join = StrokeJoin.Round),
            )
        }
    }
}

@Composable
private fun CapabilityChip(label: String, enabled: Boolean) {
    Row(
        Modifier
            .clip(CircleShape)
            .background(if (enabled) farmColors.idle.copy(alpha = 0.14f) else farmColors.muted)
            .border(1.dp, farmColors.border, CircleShape)
            .padding(horizontal = 9.dp, vertical = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(5.dp),
    ) {
        StatusDot(if (enabled) farmColors.idle else farmColors.offline, 5.dp)
        Text(
            label,
            fontSize = 11.sp,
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

    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text("Add custom engine") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    engines.forEach { eng ->
                        val on = eng == selected
                        Box(
                            Modifier
                                .clip(RoundedCornerShape(8.dp))
                                .background(if (on) farmColors.selected else farmColors.muted)
                                .border(1.dp, if (on) farmColors.accent else farmColors.border, RoundedCornerShape(8.dp))
                                .clickable(role = Role.RadioButton) { selected = eng }
                                .padding(horizontal = 10.dp, vertical = 6.dp),
                        ) {
                            Text(engineLabel(eng), fontSize = 12.sp, fontWeight = FontWeight.Medium)
                        }
                    }
                }
                val shape = RoundedCornerShape(10.dp)
                val style = Mono.copy(fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurface)
                Box(
                    Modifier
                        .fillMaxWidth()
                        .heightIn(min = 42.dp)
                        .clip(shape)
                        .background(farmColors.muted)
                        .border(1.dp, MaterialTheme.colorScheme.outline, shape)
                        .padding(horizontal = 10.dp, vertical = 10.dp),
                ) {
                    BasicTextField(
                        state = pathState,
                        modifier = Modifier.fillMaxWidth(),
                        lineLimits = TextFieldLineLimits.SingleLine,
                        textStyle = style,
                        cursorBrush = SolidColor(farmColors.accent),
                        decorator = { inner ->
                            if (pathState.text.isEmpty()) {
                                Text("/opt/blender-4.5/blender", style = style, color = farmColors.mutedForeground)
                            }
                            inner()
                        },
                    )
                }
            }
        },
        confirmButton = {
            TextButton(
                onClick = { onAdd(selected, pathState.text.toString().trim()) },
                enabled = pathState.text.isNotBlank(),
            ) { Text("Add") }
        },
        dismissButton = { TextButton(onDismiss) { Text("Cancel") } },
    )
}

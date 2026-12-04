package dev.hostinggpu.app

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.VerticalDivider
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.async
import kotlinx.coroutines.coroutineScope

data class Fleet(val hosts: List<HostWithRecent>, val jobs: List<Job>)

@Composable
fun HostsScreen(api: Api, contentPadding: PaddingValues) {
    val fleet = rememberPolled(api) {
        coroutineScope {
            val hosts = async { api.hosts() }
            val jobs = async { api.jobs() }
            Fleet(hosts.await(), jobs.await())
        }
    }
    HostsContent(fleet.data, fleet.error, fleet.refreshing, fleet::refresh, contentPadding, System.currentTimeMillis())
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun HostsContent(
    fleet: Fleet?,
    error: String?,
    refreshing: Boolean,
    onRefresh: () -> Unit,
    contentPadding: PaddingValues,
    now: Long,
) {
    PullToRefreshBox(refreshing, onRefresh, Modifier.fillMaxSize().padding(contentPadding)) {
        LazyColumn(
            Modifier.fillMaxSize(),
            contentPadding = PaddingValues(16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            item { ScreenTitle("Hosts", "GPUs shared on the tailnet") }
            if (error != null) item { ErrorNote("Couldn't reach the coordinator. $error") }
            if (fleet != null) {
                item { FleetSummary(fleetStats(fleet.hosts, fleet.jobs)) }
                items(fleet.hosts, key = { it.host.id }) { HostCard(it, now) }
            } else if (error == null) {
                item { Muted("Loading hosts…") }
            }
        }
    }
}

@Composable
private fun FleetSummary(stats: FleetStats) {
    val gpuPct = if (stats.gpusOnline > 0) stats.gpusInUse * 100.0 / stats.gpusOnline else 0.0
    val vramPct = if (stats.vramTotal > 0) stats.vramUsed * 100.0 / stats.vramTotal else 0.0
    val batch = (stats.jobsRunning - stats.sessionsRunning).coerceAtLeast(0)
    val work = listOfNotNull(
        "$batch ${if (batch == 1) "job" else "jobs"}",
        "${stats.sessionsRunning} ${if (stats.sessionsRunning == 1) "session" else "sessions"}",
        "${stats.jobsQueued} queued".takeIf { stats.jobsQueued > 0 },
    ).joinToString(" · ")
    FarmCard {
        Row {
            Kpi("Hosts online", "${stats.hostsOnline}", "/${stats.hostsTotal}",
                listOfNotNull("${stats.hostsBusy} busy", "${stats.hostsPaused} paused".takeIf { stats.hostsPaused > 0 })
                    .joinToString(" · "), null, Modifier.weight(1f))
            VerticalDivider(Modifier.height(72.dp), color = farmColors.border)
            Kpi("GPUs in use", "${stats.gpusInUse}", "/${stats.gpusOnline}",
                "${formatPct(gpuPct)} of online GPUs busy", gpuPct, Modifier.weight(1f).padding(start = 12.dp))
        }
        HorizontalDivider(color = farmColors.border)
        Row {
            Kpi("VRAM pool", formatBytes(stats.vramTotal, 0), null,
                "${formatBytes(stats.vramUsed)} in use · ${formatPct(vramPct)}", vramPct, Modifier.weight(1f))
            VerticalDivider(Modifier.height(72.dp), color = farmColors.border)
            Kpi("Active work", "${stats.jobsRunning}", null, work, null, Modifier.weight(1f).padding(start = 12.dp))
        }
    }
}

@Composable
private fun Kpi(label: String, value: String, suffix: String?, detail: String, meter: Double?, modifier: Modifier) {
    Column(modifier.padding(end = 8.dp), verticalArrangement = Arrangement.spacedBy(2.dp)) {
        Muted(label)
        Row(verticalAlignment = Alignment.Bottom) {
            Text(value, fontSize = 24.sp, fontWeight = FontWeight.SemiBold, letterSpacing = (-0.3).sp)
            if (suffix != null) {
                Text(suffix, Modifier.padding(bottom = 3.dp), color = farmColors.mutedForeground, fontSize = 15.sp)
            }
        }
        Muted(detail)
        if (meter != null) Bar((meter / 100).toFloat(), MaterialTheme.colorScheme.primary, Modifier.padding(top = 4.dp), 4)
    }
}

@Composable
private fun HostCard(entry: HostWithRecent, now: Long) {
    val host = entry.host
    val offline = host.status == HostStatus.Offline
    val latest = if (offline) null else entry.recent.lastOrNull()
    val vramTotal = totalVram(host.spec)
    val vramUsed = latest?.let(::usedVram) ?: 0
    val dim = if (offline) 0.6f else 1f
    FarmCard {
        Row(verticalAlignment = Alignment.Top) {
            Column(Modifier.weight(1f).alpha(dim)) {
                Text(host.spec.hostname, style = MaterialTheme.typography.titleMedium, maxLines = 1)
                Muted("${host.owner} · ${gpuSummary(host.spec)}")
            }
            HostStatusPill(host.status)
        }
        Column(
            Modifier
                .fillMaxWidth()
                .clip(RoundedCornerShape(10.dp))
                .background(farmColors.muted)
                .padding(top = 8.dp),
        ) {
            Row(Modifier.padding(horizontal = 10.dp), verticalAlignment = Alignment.CenterVertically) {
                Muted("GPU", Modifier.weight(1f))
                Text(formatPct(latest?.let(::meanGpuUtil)), fontSize = 12.sp, fontWeight = FontWeight.SemiBold)
            }
            UtilSparkline(if (offline) emptyList() else entry.recent, Modifier.fillMaxWidth().height(40.dp))
        }
        Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Muted("VRAM", Modifier.weight(1f))
                Text(
                    "${latest?.let { formatBytes(vramUsed) } ?: "—"} / ${formatBytes(vramTotal)}",
                    fontSize = 12.sp,
                    fontWeight = FontWeight.Medium,
                )
            }
            Bar(if (vramTotal > 0) vramUsed.toFloat() / vramTotal else 0f, MaterialTheme.colorScheme.primary)
        }
        Row(Modifier.alpha(dim)) {
            Stat("Temp", latest?.let { formatTemp(maxGpuTemp(it)) } ?: "—", Modifier.weight(1f))
            Stat("Power", latest?.let { formatWatts(totalGpuPower(it)) } ?: "—", Modifier.weight(1f))
            Stat("CPU", latest?.let { formatPct(it.cpuUtilPct) } ?: "—", Modifier.weight(1f))
            Stat("RAM", latest?.let { formatBytes(it.ramUsedBytes, 0) } ?: "—", Modifier.weight(1f))
        }
        if (offline) Muted("Last seen ${formatAgo(host.lastSeen, now)}")
    }
}

@Composable
private fun Stat(label: String, value: String, modifier: Modifier) {
    Column(modifier) {
        Muted(label)
        Text(value, fontSize = 13.sp, fontWeight = FontWeight.Medium, maxLines = 1)
    }
}

@Composable
private fun UtilSparkline(samples: List<Telemetry>, modifier: Modifier) {
    val line = MaterialTheme.colorScheme.primary
    val points = samples.map { meanGpuUtil(it) ?: 0.0 }
    Canvas(modifier) {
        if (points.size < 2) return@Canvas
        val step = size.width / (points.size - 1)
        val top = 6.dp.toPx()
        fun at(i: Int) = Offset(i * step, top + (size.height - top) * (1 - points[i].toFloat() / 100f))
        val path = Path().apply {
            moveTo(at(0).x, at(0).y)
            for (i in 1 until points.size) lineTo(at(i).x, at(i).y)
        }
        val fill = Path().apply {
            addPath(path)
            lineTo(size.width, size.height)
            lineTo(0f, size.height)
            close()
        }
        drawPath(fill, line.copy(alpha = 0.08f))
        drawPath(path, line, style = Stroke(1.5.dp.toPx(), join = StrokeJoin.Round))
    }
}

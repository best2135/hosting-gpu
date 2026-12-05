package dev.hostinggpu.app

import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.async
import kotlinx.coroutines.coroutineScope

data class Fleet(val hosts: List<HostWithRecent>, val jobs: List<Job>)

@Composable
fun HostsScreen(api: Api, contentPadding: PaddingValues, onSettings: () -> Unit) {
    val fleet = rememberPolled(api) {
        coroutineScope {
            val hosts = async { api.hosts() }
            val jobs = async { api.jobs() }
            Fleet(hosts.await(), jobs.await())
        }
    }
    HostsContent(fleet.data, fleet.error, fleet.refreshing, fleet::refresh, contentPadding, System.currentTimeMillis(), onSettings)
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
    onSettings: () -> Unit,
) {
    PullToRefreshBox(refreshing, onRefresh, Modifier.fillMaxSize().padding(top = contentPadding.calculateTopPadding())) {
        LazyColumn(
            Modifier.fillMaxSize(),
            contentPadding = listPadding(contentPadding),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            item {
                TitleRow(
                    "Hosts",
                    leading = {
                        Box(
                            Modifier
                                .size(28.dp)
                                .clip(RoundedCornerShape(8.dp))
                                .background(MaterialTheme.colorScheme.surfaceContainerHigh)
                                .border(1.dp, farmColors.border, RoundedCornerShape(8.dp)),
                            contentAlignment = Alignment.Center,
                        ) { Image(painterResource(R.drawable.ic_logo), null, Modifier.size(20.dp)) }
                    },
                    actions = {
                        IconButton(onSettings) {
                            Icon(painterResource(R.drawable.ic_settings), "Settings", Modifier.size(20.dp), tint = farmColors.mutedForeground)
                        }
                    },
                )
            }
            if (error != null) item { ErrorNote("Couldn't reach the coordinator. $error") }
            if (fleet != null) {
                item { FleetSummary(fleetStats(fleet.hosts, fleet.jobs)) }
                item { SectionLabel("${fleet.hosts.size} ${if (fleet.hosts.size == 1) "host" else "hosts"}") }
                items(fleet.hosts, key = { it.host.id }) { HostCard(it, now) }
            } else if (error == null) {
                item { Muted("Loading hosts…") }
            }
        }
    }
}

@Composable
private fun FleetSummary(stats: FleetStats) {
    val gpuShare = if (stats.gpusOnline > 0) stats.gpusInUse.toFloat() / stats.gpusOnline else 0f
    val vramShare = if (stats.vramTotal > 0) stats.vramUsed.toFloat() / stats.vramTotal else 0f
    val batch = (stats.jobsRunning - stats.sessionsRunning).coerceAtLeast(0)
    val work = listOfNotNull(
        "$batch ${if (batch == 1) "job" else "jobs"}",
        "${stats.sessionsRunning} ${if (stats.sessionsRunning == 1) "session" else "sessions"}",
        "${stats.jobsQueued} queued".takeIf { stats.jobsQueued > 0 },
    ).joinToString(" · ")
    val hosts = listOfNotNull("${stats.hostsBusy} busy", "${stats.hostsPaused} paused".takeIf { stats.hostsPaused > 0 })
        .joinToString(" · ")
    val (vram, vramUnit) = formatBytes(stats.vramTotal, 0).split(' ', limit = 2)
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Row(Modifier.height(IntrinsicSize.Min), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            StatTile("Hosts online", "${stats.hostsOnline}", "/${stats.hostsTotal}", Modifier.weight(1f)) { Muted(hosts) }
            StatTile("GPUs in use", "${stats.gpusInUse}", "/${stats.gpusOnline}", Modifier.weight(1f)) {
                Bar(gpuShare, farmColors.busy, Modifier.padding(top = 6.dp))
            }
        }
        Row(Modifier.height(IntrinsicSize.Min), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            StatTile("VRAM pool", vram, " $vramUnit", Modifier.weight(1f)) {
                Bar(vramShare, farmColors.accent, Modifier.padding(top = 6.dp))
            }
            StatTile("Active work", "${stats.jobsRunning}", null, Modifier.weight(1f)) { Muted(work) }
        }
    }
}

/** A small tile: label, a big number with an optional muted [suffix], then a meter or one line of detail. */
@Composable
private fun StatTile(label: String, value: String, suffix: String?, modifier: Modifier, footer: @Composable () -> Unit) {
    FarmCard(modifier.fillMaxHeight(), padding = PaddingValues(12.dp), spacing = 2.dp) {
        Muted(label)
        Row(Modifier.padding(top = 2.dp)) {
            Num(value, Modifier.alignByBaseline(), fontSize = 22.sp, fontWeight = FontWeight.Medium)
            if (suffix != null) {
                Text(suffix, Modifier.alignByBaseline(), fontSize = 14.sp, color = farmColors.mutedForeground, maxLines = 1)
            }
        }
        footer()
    }
}

@Composable
private fun HostCard(entry: HostWithRecent, now: Long) {
    val host = entry.host
    val offline = host.status == HostStatus.Offline
    val latest = if (offline) null else entry.recent.lastOrNull()
    val vramTotal = totalVram(host.spec)
    val vramUsed = latest?.let(::usedVram) ?: 0
    val tone = hostTone(host.status)
    FarmCard(padding = PaddingValues(horizontal = 14.dp, vertical = 12.dp), spacing = 10.dp) {
        Row(
            Modifier.alpha(if (offline) 0.6f else 1f),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            StatusDot(tone.dot)
            Text(
                host.spec.hostname,
                Modifier.widthIn(max = 160.dp),
                fontSize = 15.sp,
                fontWeight = FontWeight.SemiBold,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            Text(
                "${host.owner} · ${gpuSummary(host.spec)}",
                Modifier.weight(1f),
                color = farmColors.mutedForeground,
                fontSize = 13.sp,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            Text(tone.label, color = tone.fg, fontSize = 12.sp, fontWeight = FontWeight.Medium, maxLines = 1)
        }
        Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            Meter("GPU", formatPct(latest?.let(::meanGpuUtil)), (latest?.let(::meanGpuUtil) ?: 0.0).toFloat() / 100f,
                farmColors.busy, Modifier.weight(1f))
            Meter("VRAM", if (latest != null) formatUsage(vramUsed, vramTotal) else "—/${formatBytes(vramTotal, 0)}",
                if (vramTotal > 0) vramUsed.toFloat() / vramTotal else 0f, farmColors.accent, Modifier.weight(1f))
        }
        if (offline) {
            Muted("Last seen ${formatAgo(host.lastSeen, now)}")
        } else {
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                val muted = farmColors.mutedForeground
                Num(latest?.let { formatTemp(maxGpuTemp(it)) } ?: "—", color = muted)
                Num(latest?.let { formatWatts(totalGpuPower(it)) } ?: "—", color = muted)
                Num("CPU ${latest?.let { formatPct(it.cpuUtilPct) } ?: "—"}", color = muted)
                Num("RAM ${latest?.let { formatBytes(it.ramUsedBytes, 0) } ?: "—"}", color = muted)
            }
        }
    }
}

@Composable
private fun Meter(label: String, value: String, fraction: Float, color: Color, modifier: Modifier) {
    Column(modifier, verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Muted(label, Modifier.weight(1f))
            Num(value)
        }
        Bar(fraction, color)
    }
}

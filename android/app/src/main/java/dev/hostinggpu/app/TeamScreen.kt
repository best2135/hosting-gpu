package dev.hostinggpu.app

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
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.async
import kotlinx.coroutines.coroutineScope

data class TeamView(
    val members: List<Member>,
    val hosts: List<Host>,
    val jobs: List<Job>,
    val me: String?,
    val shareUrl: String,
    val agentBuilds: List<AgentBuild>,
)

@Composable
fun TeamScreen(
    api: Api,
    contentPadding: PaddingValues,
    onOpenHost: (String) -> Unit,
    onConnectors: () -> Unit,
    onSettings: () -> Unit,
) {
    val view = rememberPolled(api, intervalMs = { 20_000 }) {
        coroutineScope {
            val members = async { api.members() }
            val hosts = async { api.hosts().map { it.host } }
            val jobs = async { api.jobs() }
            val me = async { runCatching { api.me().login }.getOrNull() }
            val info = async { runCatching { api.coordinatorInfo() }.getOrNull() }
            val builds = async { runCatching { api.agentBuilds() }.getOrDefault(emptyList()) }
            val shareUrl = shareableCoordinatorUrl(api.baseUrl, info.await())
            TeamView(members.await(), hosts.await(), jobs.await(), me.await(), shareUrl, builds.await())
        }
    }
    TeamContent(
        view = view.data,
        error = view.error,
        refreshing = view.refreshing,
        onRefresh = view::refresh,
        contentPadding = contentPadding,
        now = System.currentTimeMillis(),
        onOpenHost = onOpenHost,
        onConnectors = onConnectors,
        onSettings = onSettings,
    )
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun TeamContent(
    view: TeamView?,
    error: String?,
    refreshing: Boolean,
    onRefresh: () -> Unit,
    contentPadding: PaddingValues,
    now: Long,
    onOpenHost: (String) -> Unit = {},
    onConnectors: () -> Unit = {},
    onSettings: () -> Unit = {},
) {
    var osTab by rememberSaveable { mutableStateOf("linux") }
    var showInvite by remember { mutableStateOf(false) }

    PullToRefreshBox(refreshing, onRefresh, Modifier.fillMaxSize().padding(top = contentPadding.calculateTopPadding())) {
        LazyColumn(
            Modifier.fillMaxSize(),
            contentPadding = listPadding(contentPadding),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            item {
                Row(
                    Modifier.fillMaxWidth().padding(vertical = 2.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween,
                ) {
                    LiquidGlassSurface(
                        modifier = Modifier.clickable { showInvite = true },
                        shape = CircleShape,
                        elevated = false,
                    ) {
                        Text(
                            "+ Invite",
                            Modifier.padding(horizontal = 14.dp, vertical = 9.dp),
                            fontSize = 13.sp,
                            fontWeight = FontWeight.SemiBold,
                        )
                    }
                    TopGlassActions(onConnectors = onConnectors, onSettings = onSettings)
                }
            }

            if (error != null) item { ErrorNote("Couldn't load team. $error") }
            if (view == null) {
                if (error == null) item { Muted("Loading team…") }
                return@LazyColumn
            }

            // Members right at the top
            item { SectionLabel("Members", "${view.members.size}") }
            val sorted = view.members.sortedWith(
                compareByDescending<Member> { it.login == view.me }.thenByDescending { it.lastSeenMs },
            )
            items(sorted, key = { it.login }) { member ->
                val hosts = view.hosts.filter { it.owner == member.login }
                val jobs = view.jobs.filter { it.submitter == member.login }
                MemberCard(
                    member = member,
                    isMe = member.login == view.me,
                    hosts = hosts,
                    totalJobs = jobs.size,
                    activeJobs = jobs.count { it.status.active },
                    now = now,
                    onOpenHost = onOpenHost,
                )
            }
        }
    }

    if (showInvite && view != null) {
        val cmd = if (osTab == "windows") {
            "irm ${view.shareUrl}/install.ps1 | iex"
        } else {
            "curl -fsSL ${view.shareUrl}/install.sh | sh"
        }
        AlertDialog(
            onDismissRequest = { showInvite = false },
            title = { Text("Invite & share a GPU") },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    CopyRow("Dashboard URL", view.shareUrl)
                    Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        listOf("linux" to "Linux", "macos" to "macOS", "windows" to "Windows").forEach { (id, label) ->
                            val on = osTab == id
                            Box(
                                Modifier
                                    .clip(CircleShape)
                                    .background(if (on) farmColors.selected else farmColors.muted)
                                    .border(1.dp, if (on) farmColors.accent else farmColors.border, CircleShape)
                                    .clickable { osTab = id }
                                    .padding(horizontal = 10.dp, vertical = 5.dp),
                            ) {
                                Text(label, fontSize = 11.sp, fontWeight = if (on) FontWeight.SemiBold else FontWeight.Medium)
                            }
                        }
                    }
                    CopyRow("Install agent", cmd)
                }
            },
            confirmButton = { TextButton({ showInvite = false }) { Text("Done") } },
        )
    }
}

@Composable
private fun MemberCard(
    member: Member,
    isMe: Boolean,
    hosts: List<Host>,
    totalJobs: Int,
    activeJobs: Int,
    now: Long,
    onOpenHost: (String) -> Unit,
) {
    val activeNow = now - member.lastSeenMs < 2 * 60_000L
    val initials = (member.displayName.ifBlank { member.login })
        .split(' ', '@', '.')
        .filter { it.isNotEmpty() }
        .take(2)
        .joinToString("") { it.take(1).uppercase() }
    val onlineHosts = hosts.count { it.status != HostStatus.Offline }
    val gpuCount = hosts.sumOf { it.spec.gpus.size }

    FarmCard(spacing = 10.dp) {
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            Box(
                Modifier
                    .size(36.dp)
                    .clip(CircleShape)
                    .background(if (isMe) farmColors.accent.copy(alpha = 0.16f) else farmColors.selected)
                    .border(1.dp, if (isMe) farmColors.accent.copy(alpha = 0.35f) else farmColors.border, CircleShape),
                contentAlignment = Alignment.Center,
            ) {
                Text(
                    initials,
                    fontSize = 12.sp,
                    fontWeight = FontWeight.SemiBold,
                    color = if (isMe) farmColors.accent else MaterialTheme.colorScheme.onSurface,
                )
            }
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(1.dp)) {
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    Text(
                        member.displayName.ifBlank { member.login },
                        fontSize = 14.sp,
                        fontWeight = FontWeight.SemiBold,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    if (isMe) {
                        Box(
                            Modifier
                                .clip(CircleShape)
                                .background(farmColors.accent.copy(alpha = 0.14f))
                                .padding(horizontal = 6.dp, vertical = 1.dp),
                        ) {
                            Text("You", fontSize = 10.sp, fontWeight = FontWeight.SemiBold, color = farmColors.accent)
                        }
                    }
                }
                Muted(member.login)
            }
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(5.dp)) {
                if (activeNow) StatusDot(farmColors.idle, 6.dp)
                Muted(if (activeNow) "Active now" else formatAgo(member.lastSeenMs, now))
            }
        }

        HorizontalDivider(color = farmColors.border)

        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
            StatColumn("Hosts", "${hosts.size}", if (hosts.isNotEmpty()) "$onlineHosts online" else null)
            StatColumn("GPUs", "$gpuCount", null)
            StatColumn("Jobs", "$totalJobs", if (activeJobs > 0) "$activeJobs active" else null)
        }

        if (hosts.isNotEmpty()) {
            HorizontalDivider(color = farmColors.border)
            Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                hosts.forEach { host ->
                    val tone = hostTone(host.status)
                    Row(
                        Modifier
                            .fillMaxWidth()
                            .clip(RoundedCornerShape(8.dp))
                            .clickable { onOpenHost(host.id) }
                            .padding(vertical = 5.dp, horizontal = 4.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        StatusDot(tone.dot, 6.dp)
                        Text(host.spec.hostname, fontSize = 13.sp, fontWeight = FontWeight.Medium)
                        Muted(gpuSummary(host.spec), Modifier.weight(1f), maxLines = 1)
                        Text(tone.label, color = tone.fg, fontSize = 11.sp, fontWeight = FontWeight.Medium)
                    }
                }
            }
        }
    }
}

@Composable
private fun StatColumn(label: String, value: String, suffix: String?) {
    Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
        Muted(label)
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp)) {
            Num(value, fontSize = 14.sp, fontWeight = FontWeight.SemiBold)
            if (suffix != null) Muted(suffix)
        }
    }
}

@Composable
fun CopyRow(label: String, value: String) {
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Muted(label)
        Row(
            Modifier
                .fillMaxWidth()
                .clip(RoundedCornerShape(10.dp))
                .background(farmColors.muted)
                .border(1.dp, farmColors.border, RoundedCornerShape(10.dp))
                .padding(start = 10.dp, end = 6.dp, top = 6.dp, bottom = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Num(value, Modifier.weight(1f), fontSize = 11.sp)
            CopyPill(value)
        }
    }
}

fun shareableCoordinatorUrl(fallbackBaseUrl: String, info: CoordinatorInfo?): String {
    val host = info?.dnsName ?: info?.tailscaleIpv4 ?: return fallbackBaseUrl
    val scheme = if (fallbackBaseUrl.startsWith("https://")) "https" else "http"
    val port = Regex(":(\\d+)$").find(fallbackBaseUrl)?.groupValues?.get(1)
    return if (port != null) "$scheme://$host:$port" else "$scheme://$host"
}

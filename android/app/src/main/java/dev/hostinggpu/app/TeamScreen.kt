package dev.hostinggpu.app

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsPressedAsState
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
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
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.Role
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
                    val inviteInteraction = remember { MutableInteractionSource() }
                    val invitePressed by inviteInteraction.collectIsPressedAsState()
                    LiquidGlassSurface(
                        modifier = Modifier
                            .height(40.dp)
                            .springPress(invitePressed, pressedScale = 0.93f)
                            .clickable(inviteInteraction, indication = null, role = Role.Button) { showInvite = true },
                        shape = CircleShape,
                        elevated = false,
                    ) {
                        Row(
                            Modifier.fillMaxHeight().padding(start = 12.dp, end = 15.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(6.dp),
                        ) {
                            Icon(painterResource(R.drawable.ic_plus), null, Modifier.size(16.dp))
                            Text("Invite", fontSize = 14.sp, fontWeight = FontWeight.SemiBold)
                        }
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
        FarmDialog(
            onDismiss = { showInvite = false },
            title = "Invite and share a GPU",
            confirm = { TextButton({ showInvite = false }) { Text("Done", fontWeight = FontWeight.SemiBold) } },
        ) {
            Column(verticalArrangement = Arrangement.spacedBy(14.dp)) {
                CopyRow("Dashboard URL", view.shareUrl)
                OsChips(osTab) { osTab = it }
                CopyRow("Install agent", cmd)
            }
        }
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

    FarmCard(spacing = 14.dp) {
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            Box(
                Modifier
                    .size(42.dp)
                    .clip(CircleShape)
                    .background(if (isMe) farmColors.busy.copy(alpha = 0.14f) else farmColors.selected),
                contentAlignment = Alignment.Center,
            ) {
                Text(
                    initials,
                    fontSize = 14.sp,
                    fontWeight = FontWeight.SemiBold,
                    color = if (isMe) farmColors.busyFg else MaterialTheme.colorScheme.onSurface,
                )
            }
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    Text(
                        member.displayName.ifBlank { member.login },
                        fontSize = 16.sp,
                        fontWeight = FontWeight.SemiBold,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    if (isMe) {
                        Box(
                            Modifier
                                .clip(CircleShape)
                                .background(farmColors.busy.copy(alpha = 0.14f))
                                .padding(horizontal = 7.dp, vertical = 2.dp),
                        ) {
                            Text("You", fontSize = 10.sp, fontWeight = FontWeight.SemiBold, color = farmColors.busyFg)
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

        // Three equal stat wells, so the numbers line up across members.
        Row(Modifier.fillMaxWidth().height(IntrinsicSize.Min), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            StatColumn("Hosts", "${hosts.size}", if (hosts.isNotEmpty()) "$onlineHosts online" else null, Modifier.weight(1f))
            StatColumn("GPUs", "$gpuCount", null, Modifier.weight(1f))
            StatColumn("Jobs", "$totalJobs", if (activeJobs > 0) "$activeJobs active" else null, Modifier.weight(1f))
        }

        if (hosts.isNotEmpty()) {
            Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                hosts.forEach { host ->
                    val tone = hostTone(host.status)
                    Row(
                        Modifier
                            .fillMaxWidth()
                            .clip(RoundedCornerShape(8.dp))
                            .clickable { onOpenHost(host.id) }
                            .heightIn(min = 40.dp)
                            .padding(vertical = 6.dp, horizontal = 2.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(10.dp),
                    ) {
                        StatusDot(tone.dot, 7.dp)
                        Text(host.spec.hostname, fontSize = 14.sp, fontWeight = FontWeight.Medium)
                        Muted(gpuSummary(host.spec), Modifier.weight(1f), maxLines = 1)
                        Text(tone.label, color = tone.fg, fontSize = 12.sp, fontWeight = FontWeight.Medium)
                    }
                }
            }
        }
    }
}

@Composable
private fun StatColumn(label: String, value: String, footnote: String?, modifier: Modifier) {
    Column(
        modifier
            .fillMaxHeight()
            .clip(RoundedCornerShape(12.dp))
            .background(farmColors.muted)
            .padding(horizontal = 12.dp, vertical = 10.dp),
        verticalArrangement = Arrangement.spacedBy(1.dp),
    ) {
        Muted(label)
        Num(value, fontSize = 20.sp, fontWeight = FontWeight.SemiBold)
        if (footnote != null) Muted(footnote)
    }
}

/** Linux, macOS and Windows, for picking which install command to show. */
@Composable
fun OsChips(selected: String, onSelect: (String) -> Unit) {
    Row(Modifier.selectableGroup(), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
        listOf("linux" to "Linux", "macos" to "macOS", "windows" to "Windows").forEach { (id, label) ->
            ChoiceChip(label, selected == id, { onSelect(id) })
        }
    }
}

@Composable
fun CopyRow(label: String, value: String) {
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Text(label, color = farmColors.mutedForeground, fontSize = 12.sp, fontWeight = FontWeight.Medium)
        Row(
            Modifier
                .fillMaxWidth()
                .heightIn(min = 44.dp)
                .clip(RoundedCornerShape(12.dp))
                .background(farmColors.muted)
                .border(1.dp, farmColors.border, RoundedCornerShape(12.dp))
                .padding(start = 12.dp, end = 6.dp, top = 6.dp, bottom = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Code(value, Modifier.weight(1f), fontSize = 11.sp)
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

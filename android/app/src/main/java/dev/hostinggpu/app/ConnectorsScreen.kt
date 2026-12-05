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
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import java.text.DateFormat
import java.util.Date
import kotlinx.coroutines.async
import kotlinx.coroutines.coroutineScope

data class ConnectorsView(
    val coordinatorUrl: String,
    val cliBuilds: List<AgentBuild>,
    val androidBuild: AndroidBuild?,
)

private data class EngineConnector(
    val title: String,
    val compat: String,
    val filename: String,
    val path: String,
    val summary: String,
)

private val ENGINE_CONNECTORS = listOf(
    EngineConnector(
        "Blender Add-on",
        "Blender 4.x & 5.x",
        "hosting_gpu_addon.py",
        "/downloads/hosting_gpu_addon.py",
        "Submit directly from Render Properties with SHA-256 asset deduplication.",
    ),
    EngineConnector(
        "Unity Editor Submitter",
        "Unity 2022.3+ / Unity 6",
        "HostingGpuSubmitter.cs",
        "/downloads/HostingGpuSubmitter.cs",
        "Drop into Assets/Editor/ and submit headless -batchmode builds from Tools -> hosting-gpu.",
    ),
    EngineConnector(
        "Unreal Engine 5 MRQ",
        "UE 5.3 – 5.5+",
        "hosting_gpu_ue5.py",
        "/downloads/hosting_gpu_ue5.py",
        "Dispatch distributed Movie Render Queue chunks from Content/Python/.",
    ),
)

@Composable
fun ConnectorsScreen(api: Api, contentPadding: PaddingValues, onBack: () -> Unit) {
    val view = rememberPolled(api, intervalMs = { 30_000 }) {
        coroutineScope {
            val info = async { runCatching { api.coordinatorInfo() }.getOrNull() }
            val cli = async { runCatching { api.cliBuilds() }.getOrDefault(emptyList()) }
            val apk = async { runCatching { api.androidBuild() }.getOrNull() }
            ConnectorsView(
                coordinatorUrl = shareableCoordinatorUrl(api.baseUrl, info.await()),
                cliBuilds = cli.await(),
                androidBuild = apk.await(),
            )
        }
    }
    ConnectorsContent(
        view = view.data,
        error = view.error,
        refreshing = view.refreshing,
        onRefresh = view::refresh,
        contentPadding = contentPadding,
        onBack = onBack,
    )
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ConnectorsContent(
    view: ConnectorsView?,
    error: String?,
    refreshing: Boolean,
    onRefresh: () -> Unit,
    contentPadding: PaddingValues,
    onBack: () -> Unit,
) {
    var mcpOs by rememberSaveable { mutableStateOf("linux") }
    val context = LocalContext.current

    PullToRefreshBox(refreshing, onRefresh, Modifier.fillMaxSize().padding(top = contentPadding.calculateTopPadding())) {
        LazyColumn(
            Modifier.fillMaxSize(),
            contentPadding = listPadding(contentPadding),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            item {
                TitleRow("Connectors", leading = { BackBadge(onBack) })
                Muted("Submitters for Blender, Unity, UE5, AI agents (MCP), and the Android APK.", maxLines = 2)
            }
            if (error != null) item { ErrorNote(error) }
            if (view == null) {
                if (error == null) item { Muted("Loading connectors…") }
                return@LazyColumn
            }

            item {
                FarmCard(spacing = 8.dp) {
                    CopyRow("Coordinator URL (paste into any connector)", view.coordinatorUrl)
                }
            }

            // Phone app APK card
            item { SectionLabel("Phone app") }
            item {
                val apk = view.androidBuild
                val apkUrl = "${view.coordinatorUrl}/download/android/hosting-gpu.apk"
                FarmCard(spacing = 10.dp) {
                    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.SpaceBetween) {
                        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                            Text("Android APK", fontSize = 14.sp, fontWeight = FontWeight.SemiBold)
                            if (apk != null) {
                                val date = if (apk.modifiedAt > 0) {
                                    " · ${DateFormat.getDateInstance(DateFormat.MEDIUM).format(Date(apk.modifiedAt))}"
                                } else ""
                                Muted("${formatBytes(apk.sizeBytes)}$date")
                            } else {
                                Muted("Not published yet — run fetch-agent-builds.sh --android")
                            }
                        }
                        if (apk != null) {
                            Row(
                                Modifier
                                    .clip(RoundedCornerShape(8.dp))
                                    .background(farmColors.accent.copy(alpha = 0.16f))
                                    .clickable(role = Role.Button) { openExternalUrl(context, apkUrl) }
                                    .padding(horizontal = 10.dp, vertical = 6.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(5.dp),
                            ) {
                                Icon(painterResource(R.drawable.ic_download), null, Modifier.size(13.dp), tint = farmColors.accent)
                                Text("APK", fontSize = 12.sp, fontWeight = FontWeight.SemiBold, color = farmColors.accent)
                            }
                        }
                    }
                    if (apk != null) {
                        CopyRow("Share APK link with friends", apkUrl)
                    }
                }
            }

            // AI Agents (MCP)
            item { SectionLabel("AI agents (MCP)") }
            item {
                val cmd = if (mcpOs == "windows") {
                    "irm ${view.coordinatorUrl}/install-mcp.ps1 | iex"
                } else {
                    "curl -fsSL ${view.coordinatorUrl}/install-mcp.sh | sh"
                }
                FarmCard(spacing = 10.dp) {
                    Muted("Installs hosting-gpu CLI & registers MCP with Claude Code, Codex, and Antigravity.", maxLines = 2)
                    Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        listOf("linux" to "Linux", "macos" to "macOS", "windows" to "Windows").forEach { (id, label) ->
                            val on = mcpOs == id
                            Box(
                                Modifier
                                    .clip(CircleShape)
                                    .background(if (on) farmColors.selected else farmColors.muted)
                                    .border(1.dp, if (on) farmColors.accent else farmColors.border, CircleShape)
                                    .clickable { mcpOs = id }
                                    .padding(horizontal = 11.dp, vertical = 5.dp),
                            ) {
                                Text(label, fontSize = 11.sp, fontWeight = if (on) FontWeight.SemiBold else FontWeight.Medium)
                            }
                        }
                    }
                    CopyRow("One-line install", cmd)
                }
            }

            // Engine submitters
            item { SectionLabel("Engine submitters") }
            item {
                GroupCard(ENGINE_CONNECTORS) { conn ->
                    val dlUrl = "${view.coordinatorUrl}${conn.path}"
                    Row(
                        Modifier
                            .fillMaxWidth()
                            .clickable { openExternalUrl(context, dlUrl) }
                            .padding(horizontal = 14.dp, vertical = 12.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(10.dp),
                    ) {
                        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                            Row(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
                                Text(conn.title, fontSize = 14.sp, fontWeight = FontWeight.SemiBold)
                                Muted("· ${conn.compat}")
                            }
                            Muted(conn.summary, maxLines = 2)
                            Num(conn.filename, fontSize = 11.sp, color = farmColors.mutedForeground)
                        }
                        Icon(painterResource(R.drawable.ic_download), "Download ${conn.filename}", Modifier.size(16.dp), tint = farmColors.mutedForeground)
                    }
                }
            }
        }
    }
}

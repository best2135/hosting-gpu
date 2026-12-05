package dev.hostinggpu.app

import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.input.rememberTextFieldState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import java.io.IOException
import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import kotlinx.coroutines.async
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.launch

/** The services plus each host's name, so rows can say where they run. */
data class ServicesView(val services: List<Service>, val hostnames: Map<String, String>)

private suspend fun loadServices(api: Api): ServicesView = coroutineScope {
    val services = async { api.services() }
    val hosts = async { api.hosts() }
    ServicesView(services.await(), hosts.await().associate { it.host.id to it.host.spec.hostname })
}

@Composable
fun serviceTone(state: ServiceState): Tone {
    val c = farmColors
    return when (state) {
        ServiceState.Starting -> Tone("Starting", c.busy, c.busyFg)
        ServiceState.Running -> Tone("Running", c.idle, c.idleFg)
        ServiceState.Restarting -> Tone("Restarting", c.failed, c.failed)
        ServiceState.Stopped -> Tone("Stopped", c.offline, c.offlineFg)
        ServiceState.HostPaused -> Tone("Host paused", c.paused, c.pausedFg)
        ServiceState.HostOffline -> Tone("Host offline", c.offline, c.offlineFg)
        ServiceState.Unknown -> Tone("Unknown", c.offline, c.offlineFg)
    }
}

/** `Up 3h`, from when the container last started. */
fun formatUptime(startedAt: Long, now: Long): String {
    val seconds = ((now - startedAt) / 1000).coerceAtLeast(0)
    return when {
        seconds < 60 -> "Up ${seconds}s"
        seconds < 3600 -> "Up ${seconds / 60}m"
        seconds < 86_400 -> "Up ${seconds / 3600}h"
        else -> "Up ${seconds / 86_400}d"
    }
}

@Composable
fun ServicesScreen(
    api: Api,
    contentPadding: PaddingValues,
    onOpen: (String) -> Unit,
    onNew: () -> Unit,
    topBar: TopBarState,
) {
    val view = rememberPolled(api) { loadServices(api) }
    ServicesContent(
        view = view.data,
        error = view.error,
        refreshing = view.refreshing,
        onRefresh = view::refresh,
        contentPadding = contentPadding,
        now = System.currentTimeMillis(),
        onOpen = onOpen,
        onNew = onNew,
        topBar = topBar,
    )
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ServicesContent(
    view: ServicesView?,
    error: String?,
    refreshing: Boolean,
    onRefresh: () -> Unit,
    contentPadding: PaddingValues,
    now: Long,
    onOpen: (String) -> Unit,
    onNew: () -> Unit,
    topBar: TopBarState,
) {
    PullToRefreshBox(refreshing, onRefresh, Modifier.fillMaxSize().padding(top = contentPadding.calculateTopPadding())) {
        LazyColumn(
            Modifier.fillMaxSize(),
            contentPadding = listPadding(contentPadding),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            item {
                TopBar(topBar) {
                    Spacer(Modifier.weight(1f))
                    SmallAction("New service", onNew, icon = R.drawable.ic_plus)
                }
            }
            if (error != null) item { ErrorNote("Couldn't load services. $error") }
            val services = view?.services?.sortedWith(compareBy({ it.name.lowercase() }, { it.id }))
            when {
                services == null -> if (error == null) item { Muted("Loading services…") }
                services.isEmpty() -> item { EmptyServices(onNew) }
                else -> {
                    val running = services.count { it.state == ServiceState.Running }
                    val down = services.count { it.running && it.state != ServiceState.Running }
                    item { SectionLabel("Services", listOfNotNull("$running running", "$down not running".takeIf { down > 0 }).joinToString(" · ")) }
                    item { GroupCard(services) { ServiceRow(it, view.hostnames[it.host], now) { onOpen(it.id) } } }
                }
            }
        }
    }
}

@Composable
private fun EmptyServices(onNew: () -> Unit) {
    FarmCard(spacing = 10.dp) {
        Text("No services yet", fontSize = 16.sp, fontWeight = FontWeight.SemiBold)
        Muted(
            "A service is a Docker container pinned to one host, like a Discord bot or a small API. " +
                "It restarts when it crashes and comes back after reboots until you stop it.",
            maxLines = 4,
        )
        SmallAction("New service", onNew, icon = R.drawable.ic_plus)
    }
}

@Composable
private fun ServiceRow(service: Service, hostname: String?, now: Long, onClick: () -> Unit) {
    val tone = serviceTone(service.state)
    Row(
        Modifier
            .fillMaxWidth()
            .heightIn(min = 64.dp)
            .clickable(onClickLabel = "Open service", onClick = onClick)
            .padding(horizontal = 16.dp, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        StatusDot(tone.dot)
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(service.name, fontSize = 15.sp, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis)
            Muted("${hostname ?: service.host.take(8)} · ${service.spec.image}")
        }
        Column(horizontalAlignment = Alignment.End, verticalArrangement = Arrangement.spacedBy(2.dp)) {
            val startedAt = service.startedAt
            if (service.state == ServiceState.Running && startedAt != null) {
                Num(formatUptime(startedAt, now), fontSize = 13.sp, fontWeight = FontWeight.Medium)
            } else {
                Text(tone.label, color = tone.fg, fontSize = 13.sp, fontWeight = FontWeight.Medium, maxLines = 1)
            }
            if (service.restartCount > 0) {
                Num("${service.restartCount} restarts", fontSize = 12.sp, color = farmColors.mutedForeground)
            }
        }
    }
}

/** One service and its host's name. */
data class ServiceDetailView(val service: Service, val hostname: String?)

@Composable
fun ServiceDetailScreen(
    api: Api,
    id: String,
    contentPadding: PaddingValues,
    onBack: () -> Unit,
    onEdit: () -> Unit,
    onOpenHost: (String) -> Unit,
) {
    val view = rememberPolled(api to id) {
        coroutineScope {
            val service = async { api.service(id) }
            val hosts = async { api.hosts() }
            val loaded = service.await()
            ServiceDetailView(loaded, hosts.await().firstOrNull { it.host.id == loaded.host }?.host?.spec?.hostname)
        }
    }
    val live = view.data?.service?.state.let { it != null && it != ServiceState.HostOffline }
    val logs = rememberPolled(Triple(api, id, live), intervalMs = { if (live) 3_000 else 60_000 }) {
        if (live) api.serviceLogs(id) else null
    }
    val scope = rememberCoroutineScope()
    var busy by remember { mutableStateOf<String?>(null) }
    var actionError by remember { mutableStateOf<String?>(null) }

    fun act(action: String) {
        if (busy != null) return
        busy = action
        actionError = null
        scope.launch {
            try {
                if (action == "delete") {
                    api.deleteService(id)
                    onBack()
                } else {
                    api.serviceAction(id, action)
                }
            } catch (failure: IOException) {
                actionError = failure.message ?: failure.toString()
            } finally {
                busy = null
                view.refresh()
                logs.refresh()
            }
        }
    }

    ServiceDetailContent(
        view = view.data,
        logs = logs.data,
        logsError = logs.error,
        error = actionError ?: view.error,
        refreshing = view.refreshing,
        onRefresh = {
            actionError = null
            view.refresh()
            logs.refresh()
        },
        contentPadding = contentPadding,
        now = System.currentTimeMillis(),
        busy = busy,
        onAction = ::act,
        onBack = onBack,
        onEdit = onEdit,
        onOpenHost = onOpenHost,
    )
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ServiceDetailContent(
    view: ServiceDetailView?,
    logs: String?,
    logsError: String?,
    error: String?,
    refreshing: Boolean,
    onRefresh: () -> Unit,
    contentPadding: PaddingValues,
    now: Long,
    busy: String?,
    onAction: (String) -> Unit,
    onBack: () -> Unit,
    onEdit: () -> Unit,
    onOpenHost: (String) -> Unit = {},
    zone: ZoneId = ZoneId.systemDefault(),
) {
    var confirmingDelete by remember { mutableStateOf(false) }
    PullToRefreshBox(refreshing, onRefresh, Modifier.fillMaxSize().padding(top = contentPadding.calculateTopPadding())) {
        LazyColumn(
            Modifier.fillMaxSize(),
            contentPadding = listPadding(contentPadding),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            item { TitleRow(view?.service?.name ?: "Service", leading = { BackBadge(onBack, "Back to services") }) }
            if (error != null) item { ErrorNote(error) }
            if (view == null) {
                if (error == null) item { Muted("Loading service…") }
                return@LazyColumn
            }
            item { ServiceSummary(view, now, busy, onAction, onEdit, { confirmingDelete = true }, onOpenHost) }
            item {
                SectionLabel("Logs", action = logs?.takeIf { it.isNotBlank() }?.let { text -> { CopyPill(text) } })
            }
            item { ServiceLogPanel(view.service, logs, logsError, zone) }
        }
    }
    if (confirmingDelete && view != null) {
        FarmDialog(
            onDismiss = { confirmingDelete = false },
            title = "Delete ${view.service.name}?",
            confirm = {
                TextButton({ confirmingDelete = false; onAction("delete") }) {
                    Text("Delete", color = farmColors.failed, fontWeight = FontWeight.SemiBold)
                }
            },
            dismiss = { TextButton({ confirmingDelete = false }) { Text("Keep it") } },
        ) {
            val volume = if (view.service.spec.persistData) " Its /data volume stays on the host." else ""
            Text("The container stops and is removed.$volume", color = farmColors.mutedForeground, fontSize = 14.sp)
        }
    }
}

@Composable
private fun ServiceSummary(
    view: ServiceDetailView,
    now: Long,
    busy: String?,
    onAction: (String) -> Unit,
    onEdit: () -> Unit,
    onDelete: () -> Unit,
    onOpenHost: (String) -> Unit,
) {
    val service = view.service
    val spec = service.spec
    FarmCard(spacing = 14.dp) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            Pill(serviceTone(service.state), RoundedCornerShape(7.dp), height = 24.dp)
            Muted("${service.owner} · ${formatAgo(service.createdAt, now)}", Modifier.weight(1f), textAlign = TextAlign.End)
        }
        Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Code(spec.image, fontSize = 13.sp)
            Code(
                spec.command.joinToString(" ").ifEmpty { "image default command" },
                fontSize = 12.sp,
                color = farmColors.mutedForeground,
            )
        }
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            Fact("Host", view.hostname ?: service.host.take(8), Modifier.weight(1f)) { onOpenHost(service.host) }
            val startedAt = service.startedAt
            Fact(
                "Started",
                if (startedAt != null && service.state == ServiceState.Running) formatAgo(startedAt, now) else "—",
                Modifier.weight(1f),
            )
        }
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            Fact("Restarts", "${service.restartCount}", Modifier.weight(1f))
            Fact("Last exit", service.exitCode?.toString() ?: "—", Modifier.weight(1f))
        }
        FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Tag(if (spec.useGpu) "GPU" else "CPU only")
            if (spec.persistData) Tag("/data volume")
            if (spec.inputs.isNotEmpty()) Tag("${spec.inputs.size} files in /work")
            spec.env.forEach { Tag(it.key) }
        }
        when (service.state) {
            ServiceState.HostPaused -> Muted("The host's owner paused it. The service starts again when the host resumes.", maxLines = 3)
            ServiceState.HostOffline -> Muted("The host is offline. Its agent starts the service again when it reconnects.", maxLines = 3)
            else -> {}
        }
        service.error?.let { ErrorNote(it) }
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            if (service.running) {
                ActionButton(if (busy == "stop") "Stopping…" else "Stop", busy == null, farmColors.failed) { onAction("stop") }
            } else {
                ActionButton(if (busy == "start") "Starting…" else "Start", busy == null, farmColors.idle) { onAction("start") }
            }
            ActionButton(if (busy == "restart") "Restarting…" else "Restart", busy == null, farmColors.busy) { onAction("restart") }
        }
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            SmallAction("Edit and redeploy", onEdit, icon = R.drawable.ic_settings, enabled = busy == null)
            SmallAction(if (busy == "delete") "Deleting…" else "Delete", onDelete, tint = farmColors.failed, enabled = busy == null)
        }
    }
}

@Composable
private fun Fact(label: String, value: String, modifier: Modifier = Modifier, onClick: (() -> Unit)? = null) {
    Column(
        modifier.then(if (onClick != null) Modifier.clickable(onClickLabel = "Open $label", onClick = onClick) else Modifier),
        verticalArrangement = Arrangement.spacedBy(2.dp),
    ) {
        Text(label, color = farmColors.mutedForeground, fontSize = 12.sp, fontWeight = FontWeight.Medium)
        Num(value, fontSize = 15.sp, fontWeight = FontWeight.Medium, color = if (onClick != null) farmColors.busyFg else Color.Unspecified)
    }
}

@Composable
private fun Tag(text: String) {
    Text(
        text,
        Modifier
            .clip(RoundedCornerShape(6.dp))
            .background(farmColors.muted)
            .padding(horizontal = 7.dp, vertical = 3.dp),
        color = farmColors.mutedForeground,
        style = Mono.copy(fontSize = 11.sp),
        maxLines = 1,
    )
}

@Composable
private fun RowScope.ActionButton(label: String, enabled: Boolean, color: Color, onClick: () -> Unit) {
    Button(
        onClick,
        Modifier.weight(1f).height(44.dp),
        enabled = enabled,
        shape = RoundedCornerShape(14.dp),
        colors = ButtonDefaults.buttonColors(
            containerColor = color.copy(alpha = 0.12f),
            contentColor = color,
            disabledContainerColor = color.copy(alpha = 0.06f),
            disabledContentColor = color.copy(alpha = 0.5f),
        ),
        elevation = null,
    ) { Text(label, fontSize = 15.sp, fontWeight = FontWeight.SemiBold) }
}

private val LOG_TIME = DateTimeFormatter.ofPattern("HH:mm:ss")
private val LOG_LINE = Regex("""^(\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(?:\.\d+)?Z)\s?(.*)$""")
private val ERROR_WORDS = Regex("""\b(error|exception|failed|fatal|panic)\b""", RegexOption.IGNORE_CASE)
private val WARN_WORDS = Regex("""\bwarn(ing)?\b""", RegexOption.IGNORE_CASE)

/** Splits Docker's RFC 3339 timestamp off a log line, as a local `HH:mm:ss`. */
fun splitLogTime(line: String, zone: ZoneId): Pair<String?, String> {
    val match = LOG_LINE.matchEntire(line) ?: return null to line
    val at = runCatching { Instant.parse(match.groupValues[1]) }.getOrNull() ?: return null to line
    return LOG_TIME.format(at.atZone(zone)) to match.groupValues[2]
}

@Composable
private fun ServiceLogPanel(service: Service, logs: String?, error: String?, zone: ZoneId) {
    Column(
        Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(14.dp))
            .background(Color(0xFF0B0C10))
            .border(1.dp, Color(0x1AFFFFFF), RoundedCornerShape(14.dp))
            .padding(12.dp),
        verticalArrangement = Arrangement.spacedBy(3.dp),
    ) {
        val quiet = Mono.copy(fontSize = 11.sp, color = Color(0xFF7B808A))
        val lines = logs?.lines()?.filter { it.isNotEmpty() }?.takeLast(200)
        when {
            service.state == ServiceState.HostOffline -> Text("The host is offline, so its logs can't be read.", style = quiet)
            error != null && lines == null -> Text(error, style = Mono.copy(fontSize = 11.sp, color = farmColors.failed))
            lines == null -> Text("Reading logs from the host…", style = quiet)
            lines.isEmpty() -> Text("No output yet.", style = quiet)
            else -> lines.forEach { line ->
                val (at, text) = splitLogTime(line, zone)
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(at ?: "", Modifier.width(52.dp), style = Mono.copy(fontSize = 10.5.sp, lineHeight = 15.sp, color = Color(0xFF5C616B)))
                    val color = when {
                        ERROR_WORDS.containsMatchIn(text) -> Color(0xFFF87171)
                        WARN_WORDS.containsMatchIn(text) -> Color(0xFFFCD34D)
                        else -> Color(0xFFE5E8EC)
                    }
                    Text(text, Modifier.weight(1f), style = Mono.copy(fontSize = 11.sp, lineHeight = 15.sp, color = color))
                }
            }
        }
    }
}

/** The service a form saves: its request, plus newly picked files that replace the current inputs. */
data class ServiceDraft(val request: CreateService, val files: List<PickedFile>)

@Composable
fun ServiceFormScreen(
    api: Api,
    editId: String?,
    contentPadding: PaddingValues,
    onBack: () -> Unit,
    onSaved: (String) -> Unit,
) {
    val hosts = rememberPolled(api, intervalMs = { 15_000 }) { api.hosts() }
    val existing = if (editId == null) null else rememberPolled(api to editId, intervalMs = { 600_000 }) { api.service(editId) }
    val context = LocalContext.current
    if (existing != null && existing.data == null) {
        Column(Modifier.fillMaxSize().padding(top = contentPadding.calculateTopPadding()).padding(16.dp)) {
            TitleRow("Edit service", leading = { BackBadge(onBack, "Close") })
            existing.error?.let { ErrorNote(it) } ?: Muted("Loading service…")
        }
        return
    }
    ServiceFormContent(
        hosts = hosts.data.orEmpty().map { it.host },
        existing = existing?.data,
        contentPadding = contentPadding,
        onBack = onBack,
        submit = { draft, status ->
            val inputs = if (draft.files.isEmpty()) draft.request.spec.inputs else uploadPicked(api, context, draft.files, status)
            status(if (editId == null) "Creating…" else "Redeploying…")
            val request = draft.request.copy(spec = draft.request.spec.copy(inputs = inputs))
            api.saveService(editId, request).id
        },
        onSaved = onSaved,
    )
}

/** Parses `KEY=value` lines. Returns the 1-based number of the first line with no key, or the variables. */
fun parseEnvLines(text: String): Result<List<EnvVar>> {
    val vars = mutableListOf<EnvVar>()
    text.lines().forEachIndexed { index, raw ->
        val line = raw.trim()
        if (line.isEmpty() || line.startsWith("#")) return@forEachIndexed
        val key = line.substringBefore('=').trim()
        if ('=' !in line || key.isEmpty() || key.any { it.isWhitespace() }) {
            return Result.failure(IllegalArgumentException("Environment line ${index + 1} needs the form KEY=value."))
        }
        vars.add(EnvVar(key, line.substringAfter('=')))
    }
    return Result.success(vars)
}

/** Creates a service, or with [existing] redeploys it. [submit] saves the draft and returns the service id. */
@Composable
fun ServiceFormContent(
    hosts: List<Host>,
    existing: Service?,
    contentPadding: PaddingValues,
    onBack: () -> Unit,
    submit: suspend (ServiceDraft, (String) -> Unit) -> String,
    onSaved: (String) -> Unit,
) = key(existing?.id) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val spec = existing?.spec
    val nameState = rememberTextFieldState(existing?.name ?: "")
    val imageState = rememberTextFieldState(spec?.image ?: "")
    val commandState = rememberTextFieldState(spec?.command?.joinToString(" ") { if (it.any(Char::isWhitespace)) "\"$it\"" else it } ?: "")
    val envState = rememberTextFieldState(spec?.env?.joinToString("\n") { "${it.key}=${it.value}" } ?: "")
    var hostId by rememberSaveable { mutableStateOf(existing?.host) }
    var persistData by rememberSaveable { mutableStateOf(spec?.persistData ?: true) }
    var useGpu by rememberSaveable { mutableStateOf(spec?.useGpu ?: false) }
    val pickedFiles = remember { mutableStateListOf<PickedFile>() }
    var submitting by remember { mutableStateOf(false) }
    var submitStatus by remember { mutableStateOf<String?>(null) }
    var error by remember { mutableStateOf<String?>(null) }

    val picker = rememberLauncherForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) { uris ->
        uris.forEach { uri ->
            val info = queryFile(context, uri)
            if (pickedFiles.none { it.name == info.name }) pickedFiles.add(info)
        }
    }

    val dockerHosts = hosts.filter { it.spec.capabilities.docker }.sortedBy { it.spec.hostname }
    val eligible = dockerHosts.filter { !useGpu || it.spec.capabilities.dockerGpu }

    fun send() {
        val name = nameState.text.toString().trim()
        val image = imageState.text.toString().trim()
        val host = hostId
        val env = parseEnvLines(envState.text.toString())
        error = when {
            name.isEmpty() -> "Enter a name."
            host == null -> "Choose a host."
            image.isEmpty() -> "Enter a Docker image."
            env.isFailure -> env.exceptionOrNull()?.message
            else -> null
        }
        if (error != null || host == null) return
        val request = CreateService(
            name = name,
            host = host,
            spec = ServiceSpec(
                image = image,
                command = splitShellWords(commandState.text.toString()),
                env = env.getOrThrow(),
                inputs = spec?.inputs.orEmpty(),
                useGpu = useGpu,
                persistData = persistData,
            ),
        )
        submitting = true
        scope.launch {
            try {
                onSaved(submit(ServiceDraft(request, pickedFiles.toList())) { submitStatus = it })
            } catch (failure: IOException) {
                error = failure.message ?: failure.toString()
            } finally {
                submitting = false
                submitStatus = null
            }
        }
    }

    Column(
        Modifier
            .fillMaxSize()
            .padding(top = contentPadding.calculateTopPadding())
            .imePadding()
            .verticalScroll(rememberScrollState())
            .padding(start = 16.dp, end = 16.dp, top = 8.dp, bottom = contentPadding.calculateBottomPadding() + 28.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
            TitleRow(if (existing == null) "New service" else "Edit service", leading = { BackBadge(onBack, "Close") })
            Muted(
                if (existing == null) {
                    "A Docker container pinned to one host. It restarts when it crashes and comes back after reboots until you stop it."
                } else {
                    "Saving replaces the container with one built from these settings. Its /data volume is kept."
                },
                Modifier.padding(start = 2.dp),
                maxLines = 3,
            )
        }

        if (error != null) ErrorNote(error!!)

        SectionLabel("Service")
        FarmCard(spacing = 14.dp) {
            FormInput("Name", nameState, placeholder = "Jinx", code = false)
            FormInput("Docker image", imageState, placeholder = "node:22-alpine")
            FormInput("Command (optional)", commandState, placeholder = "node bot.js")
            ToggleRow("Keep /data between restarts", persistData) { persistData = it }
            ToggleRow("Use NVIDIA GPU", useGpu) { useGpu = it }
        }

        SectionLabel("Host", "${eligible.size} with Docker${if (useGpu) " GPU" else ""}")
        FarmCard(spacing = 10.dp) {
            if (eligible.isEmpty()) {
                Muted(if (useGpu) "No host has the Docker GPU runtime." else "No host has Docker.", maxLines = 2)
            } else {
                FlowRow(
                    Modifier.fillMaxWidth().selectableGroup(),
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    eligible.forEach { host ->
                        ChoiceChip(
                            host.spec.hostname,
                            host.id == hostId,
                            { hostId = host.id },
                            role = Role.RadioButton,
                            dot = hostTone(host.status).dot,
                        )
                    }
                }
            }
            Muted("A host with no GPU is fine. Pausing the host stops its services until it resumes.", maxLines = 3)
        }

        SectionLabel("Environment")
        FarmCard(spacing = 10.dp) {
            FormInput("One KEY=value per line", envState, placeholder = "DISCORD_TOKEN=…", multiline = true)
            Muted("Plain values, visible to anyone on the dashboard. SERVICE_NAME is always set.", maxLines = 2)
        }

        val kept = spec?.inputs?.size ?: 0
        SectionLabel("Code and files", if (pickedFiles.isEmpty()) (if (kept > 0) "$kept kept" else "Optional") else "${pickedFiles.size}")
        FarmCard(spacing = 12.dp) {
            if (pickedFiles.isEmpty()) {
                Muted(
                    if (kept > 0) "Keeps the $kept files from the last deploy unless you add new ones." else "Mounted at /work, the working directory.",
                    maxLines = 2,
                )
            } else {
                pickedFiles.forEach { file ->
                    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                            Code(file.name, fontSize = 13.sp)
                            Muted(formatBytes(file.sizeBytes))
                        }
                        SmallAction("Remove", { pickedFiles.remove(file) }, tint = farmColors.failed)
                    }
                }
            }
            SmallAction("Add files", { picker.launch(arrayOf("*/*")) }, icon = R.drawable.ic_plus)
        }

        Button(
            onClick = ::send,
            enabled = !submitting,
            modifier = Modifier.fillMaxWidth().padding(top = 4.dp).height(52.dp),
            shape = RoundedCornerShape(16.dp),
            colors = ButtonDefaults.buttonColors(
                containerColor = MaterialTheme.colorScheme.primary,
                contentColor = MaterialTheme.colorScheme.onPrimary,
            ),
        ) {
            Text(submitStatus ?: if (existing == null) "Create service" else "Redeploy", fontSize = 15.sp, fontWeight = FontWeight.SemiBold)
        }
    }
}

package dev.hostinggpu.app

import android.graphics.BitmapFactory
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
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
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.em
import androidx.compose.ui.unit.sp
import java.io.IOException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.async
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

@Composable
fun JobsScreen(
    api: Api,
    contentPadding: PaddingValues,
    onOpen: (String) -> Unit,
    onConnectors: () -> Unit = {},
    onSettings: () -> Unit = {},
) {
    val jobs = rememberPolled(api) { api.jobs() }
    JobsContent(
        jobs = jobs.data,
        error = jobs.error,
        refreshing = jobs.refreshing,
        onRefresh = jobs::refresh,
        contentPadding = contentPadding,
        now = System.currentTimeMillis(),
        onOpen = onOpen,
        onConnectors = onConnectors,
        onSettings = onSettings,
    )
}

enum class JobFilter(val label: String, val matches: (Job) -> Boolean) {
    All("All", { true }),
    Active("Active", { it.status.active }),
    Failed("Failed", { it.status == JobStatus.Failed }),
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun JobsContent(
    jobs: List<Job>?,
    error: String?,
    refreshing: Boolean,
    onRefresh: () -> Unit,
    contentPadding: PaddingValues,
    now: Long,
    onOpen: (String) -> Unit,
    onConnectors: () -> Unit = {},
    onSettings: () -> Unit = {},
) {
    var filter by rememberSaveable { mutableStateOf(JobFilter.All) }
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
                    if (jobs != null && jobs.isNotEmpty()) {
                        FilterChips(jobs, filter) { filter = it }
                    } else {
                        Box(Modifier.size(1.dp))
                    }
                    TopGlassActions(onConnectors = onConnectors, onSettings = onSettings)
                }
            }
            if (error != null) item { ErrorNote("Couldn't load jobs. $error") }
            when {
                jobs == null -> if (error == null) item { Muted("Loading jobs…") }
                jobs.isEmpty() -> item { Muted("No jobs yet.") }
                else -> {
                    val (active, finished) = jobs.filter(filter.matches).sortedByDescending { it.createdAt }
                        .partition { it.status.active }
                    if (active.isEmpty() && finished.isEmpty()) item { Muted("No ${filter.label.lowercase()} jobs.") }
                    if (active.isNotEmpty()) {
                        item { SectionLabel("Active") }
                        item { GroupCard(active) { ActiveJobRow(it, now) { onOpen(it.id) } } }
                    }
                    if (finished.isNotEmpty()) {
                        item { SectionLabel("Finished") }
                        item { GroupCard(finished) { FinishedJobRow(it, now) { onOpen(it.id) } } }
                    }
                }
            }
        }
    }
}

@Composable
private fun FilterChips(jobs: List<Job>, selected: JobFilter, onSelect: (JobFilter) -> Unit) {
    Row(Modifier.selectableGroup(), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
        JobFilter.entries.forEach { entry ->
            ChoiceChip(entry.label, entry == selected, { onSelect(entry) }, count = "${jobs.count(entry.matches)}")
        }
    }
}

private fun jobMeta(job: Job, now: Long) =
    "${engineLabel(job.spec.engine)} · ${job.submitter} · ${formatAgo(job.createdAt, now)}"

@Composable
private fun ActiveJobRow(job: Job, now: Long, onClick: () -> Unit) {
    val progress = jobProgress(job)
    Column(
        Modifier
            .fillMaxWidth()
            .clickable(onClickLabel = "Open job", onClick = onClick)
            .padding(horizontal = 16.dp, vertical = 14.dp),
        verticalArrangement = Arrangement.spacedBy(9.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(
                job.name,
                Modifier.weight(1f),
                fontSize = 15.sp,
                fontWeight = FontWeight.SemiBold,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            Num(progress.shortLabel, fontSize = 13.sp, fontWeight = FontWeight.Medium)
        }
        Bar(progress.pct / 100f, jobProgressColor(job.status), height = 5.dp)
        val queued = if (job.status == JobStatus.Queued) "Queued · " else ""
        Muted(queued + jobMeta(job, now))
    }
}

@Composable
private fun FinishedJobRow(job: Job, now: Long, onClick: () -> Unit) {
    Row(
        Modifier
            .fillMaxWidth()
            .heightIn(min = 60.dp)
            .clickable(onClickLabel = "Open job", onClick = onClick)
            .padding(horizontal = 16.dp, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        val tone = jobTone(job.status)
        StatusDot(tone.dot)
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(job.name, fontSize = 15.sp, fontWeight = FontWeight.Medium, maxLines = 1, overflow = TextOverflow.Ellipsis)
            val status = if (job.status == JobStatus.Succeeded) "" else "${tone.label} · "
            Muted(status + jobMeta(job, now) + (job.error?.let { " · $it" } ?: ""))
        }
        Num(jobProgress(job).shortLabel, fontSize = 13.sp, color = farmColors.mutedForeground)
    }
}

data class JobView(val detail: JobDetail, val hostnames: Map<String, String>)

@Composable
fun JobDetailScreen(
    api: Api,
    id: String,
    contentPadding: PaddingValues,
    onBack: () -> Unit,
    onOpenHost: (String) -> Unit = {},
) {
    val view = rememberPolled(api to id) {
        coroutineScope {
            val hosts = async { api.hosts() }
            val detail = async { api.job(id) }
            JobView(detail.await(), hosts.await().associate { it.host.id to it.host.spec.hostname })
        }
    }
    val scope = rememberCoroutineScope()
    var cancelling by remember { mutableStateOf(false) }
    var cancelError by remember { mutableStateOf<String?>(null) }
    val active = view.data?.detail?.job?.status?.active != false
    JobDetailContent(
        view = view.data,
        error = view.error ?: cancelError?.takeIf { active },
        refreshing = view.refreshing,
        onRefresh = {
            cancelError = null
            view.refresh()
        },
        contentPadding = contentPadding,
        now = System.currentTimeMillis(),
        onBack = onBack,
        cancelling = cancelling,
        onCancel = cancel@{
            if (cancelling) return@cancel
            cancelling = true
            cancelError = null
            scope.launch {
                try {
                    api.cancelJob(id)
                } catch (failure: IOException) {
                    cancelError = failure.message ?: failure.toString()
                } finally {
                    cancelling = false
                    view.refresh()
                }
            }
        },
        coordinatorBaseUrl = api.baseUrl,
        onOpenHost = onOpenHost,
        fetchTaskLog = { taskId -> api.taskLog(taskId) },
        fetchArtifactPreview = { art -> api.blobBytes(art.hash, art.relPath) },
    )
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun JobDetailContent(
    view: JobView?,
    error: String?,
    refreshing: Boolean,
    onRefresh: () -> Unit,
    contentPadding: PaddingValues,
    now: Long,
    onBack: () -> Unit,
    cancelling: Boolean,
    onCancel: () -> Unit,
    coordinatorBaseUrl: String = "",
    onOpenHost: (String) -> Unit = {},
    fetchTaskLog: (suspend (String) -> String)? = null,
    fetchArtifactPreview: (suspend (Artifact) -> ByteArray)? = null,
) {
    var confirming by remember { mutableStateOf(false) }
    var expandedTaskId by rememberSaveable { mutableStateOf<String?>(null) }
    val context = LocalContext.current

    PullToRefreshBox(refreshing, onRefresh, Modifier.fillMaxSize().padding(top = contentPadding.calculateTopPadding())) {
        LazyColumn(
            Modifier.fillMaxSize(),
            contentPadding = listPadding(contentPadding),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            item {
                TitleRow(
                    title = view?.detail?.job?.name ?: "Job",
                    leading = { BackBadge(onBack, "Back to jobs") },
                )
            }
            if (error != null) item { ErrorNote(error) }
            if (view == null) {
                if (error == null) item { Muted("Loading job…") }
                return@LazyColumn
            }
            val (job, tasks, artifacts) = view.detail
            if (job.spec.engine == "session") {
                item {
                    SessionDetailPanel(
                        job = job,
                        tasks = tasks,
                        hostnames = view.hostnames,
                        baseUrl = coordinatorBaseUrl,
                        now = now,
                        onOpenHost = onOpenHost,
                    )
                }
            }
            item { JobSummary(job, tasks, now, cancelling) { confirming = true } }
            item { SectionLabel("Tasks", taskCounts(tasks)) }
            if (tasks.isNotEmpty()) {
                item {
                    GroupCard(tasks.sortedBy { it.index }) { task ->
                        val expanded = expandedTaskId == task.id
                        TaskRow(
                            task = task,
                            hostnames = view.hostnames,
                            expanded = expanded,
                            onToggleLog = { expandedTaskId = if (expanded) null else task.id },
                            fetchTaskLog = fetchTaskLog,
                        )
                    }
                }
            }
            if (artifacts.isNotEmpty()) {
                item {
                    SectionLabel(
                        "Outputs · ${artifacts.size}",
                        action = if (coordinatorBaseUrl.isNotEmpty()) {
                            {
                                SmallAction("Download zip", {
                                    openExternalUrl(context, "$coordinatorBaseUrl/api/jobs/${job.id}/outputs.zip")
                                }, icon = R.drawable.ic_download)
                            }
                        } else {
                            null
                        },
                    )
                }
                val images = artifacts.filter { isImageArtifact(it.relPath) }.take(8)
                if (images.isNotEmpty() && fetchArtifactPreview != null) {
                    item {
                        Row(
                            Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()),
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            images.forEach { art ->
                                ArtifactThumbnail(art, coordinatorBaseUrl, fetchArtifactPreview)
                            }
                        }
                    }
                }
                item {
                    GroupCard(artifacts) { art ->
                        Row(
                            Modifier
                                .fillMaxWidth()
                                .clickable(enabled = coordinatorBaseUrl.isNotEmpty()) {
                                    openExternalUrl(context, "$coordinatorBaseUrl/api/blobs/${art.hash}?name=${art.relPath}")
                                }
                                .padding(horizontal = 16.dp, vertical = 12.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(12.dp),
                        ) {
                            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                                Code(art.relPath, fontSize = 13.sp)
                                val meta = listOfNotNull(
                                    art.frame?.let { "Frame $it" },
                                    formatBytes(art.sizeBytes),
                                ).joinToString(" · ")
                                Muted(meta)
                            }
                            if (coordinatorBaseUrl.isNotEmpty()) {
                                Icon(painterResource(R.drawable.ic_download), "Download", Modifier.size(16.dp), tint = farmColors.mutedForeground)
                            }
                        }
                    }
                }
            }
        }
    }
    if (confirming) {
        FarmDialog(
            onDismiss = { confirming = false },
            title = "Cancel this job?",
            confirm = {
                TextButton({ confirming = false; onCancel() }) {
                    Text("Cancel job", color = farmColors.failed, fontWeight = FontWeight.SemiBold)
                }
            },
            dismiss = { TextButton({ confirming = false }) { Text("Keep running") } },
        ) {
            Text("Running tasks stop and queued tasks never start.", color = farmColors.mutedForeground, fontSize = 14.sp)
        }
    }
}

@Composable
private fun SessionDetailPanel(
    job: Job,
    tasks: List<Task>,
    hostnames: Map<String, String>,
    baseUrl: String,
    now: Long,
    onOpenHost: (String) -> Unit,
) {
    val context = LocalContext.current
    val active = job.status.active
    val readyCount = tasks.count { it.endpointUrl != null }
    val ready = readyCount > 0
    val primaryTask = tasks.find { it.reclaimDeadlineAt != null }
        ?: tasks.find { it.endpointUrl != null }
        ?: tasks.firstOrNull()
    val swarm = swarmPath(job)
    val openPath = if (swarm != null) (if (ready) swarm else null) else primaryTask?.endpointUrl

    FarmCard(spacing = 12.dp) {
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.SpaceBetween) {
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(sessionRuntimeLabel(job.spec.runtime), fontSize = 16.sp, fontWeight = FontWeight.SemiBold)
                val meta = listOfNotNull(
                    job.spec.image?.let { img -> job.spec.port?.let { "$img:$it" } ?: img },
                    if (swarm != null) "$readyCount/${tasks.size} replicas ready" else null,
                    if (job.spec.persistWorkspace) "/workspace persists" else null,
                ).joinToString(" · ")
                if (meta.isNotEmpty()) Muted(meta, maxLines = 2)
            }
            if (active && openPath != null && baseUrl.isNotEmpty()) {
                Button(
                    onClick = { openExternalUrl(context, "$baseUrl$openPath") },
                    modifier = Modifier.height(38.dp),
                    shape = CircleShape,
                    contentPadding = PaddingValues(horizontal = 16.dp),
                    colors = ButtonDefaults.buttonColors(
                        containerColor = farmColors.accent,
                        contentColor = Color.Black,
                    ),
                ) {
                    Text("Open", fontSize = 13.sp, fontWeight = FontWeight.SemiBold)
                    Icon(painterResource(R.drawable.ic_external), null, Modifier.padding(start = 5.dp).size(14.dp))
                }
            }
        }

        primaryTask?.host?.let { hostId ->
            Row(
                Modifier
                    .clip(RoundedCornerShape(8.dp))
                    .clickable { onOpenHost(hostId) }
                    .padding(vertical = 2.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                StatusDot(if (ready) farmColors.idle else farmColors.busy, 6.dp)
                Muted("Host: ${hostnames[hostId] ?: hostId.take(8)}")
            }
        }

        if (swarm != null && active && baseUrl.isNotEmpty()) {
            val fullUrl = "$baseUrl$swarm"
            Row(
                Modifier
                    .fillMaxWidth()
                    .clip(RoundedCornerShape(12.dp))
                    .background(farmColors.muted)
                    .border(1.dp, farmColors.border, RoundedCornerShape(12.dp))
                    .padding(start = 12.dp, end = 6.dp, top = 6.dp, bottom = 6.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Code(fullUrl, Modifier.weight(1f), fontSize = 11.sp)
                CopyPill(fullUrl)
            }
        }

        primaryTask?.reclaimDeadlineAt?.let { deadline ->
            val secs = ((deadline - now) / 1000L).coerceAtLeast(0L)
            Box(
                Modifier
                    .fillMaxWidth()
                    .clip(RoundedCornerShape(12.dp))
                    .background(farmColors.paused.copy(alpha = 0.14f))
                    .padding(horizontal = 12.dp, vertical = 10.dp),
            ) {
                Text(
                    "Host owner is reclaiming this GPU (${secs}s left). Save your work.",
                    color = farmColors.pausedFg,
                    fontSize = 12.sp,
                    fontWeight = FontWeight.Medium,
                )
            }
        }
    }
}

@Composable
private fun ArtifactThumbnail(
    artifact: Artifact,
    baseUrl: String,
    fetchBytes: suspend (Artifact) -> ByteArray,
) {
    val context = LocalContext.current
    var bitmap by remember(artifact.hash) { mutableStateOf<ImageBitmap?>(null) }
    LaunchedEffect(artifact.hash) {
        runCatching {
            val bytes = fetchBytes(artifact)
            withContext(Dispatchers.Default) {
                BitmapFactory.decodeByteArray(bytes, 0, bytes.size)?.asImageBitmap()
            }
        }.onSuccess { bitmap = it }
    }
    Box(
        Modifier
            .size(120.dp, 80.dp)
            .clip(RoundedCornerShape(12.dp))
            .background(farmColors.muted)
            .border(1.dp, farmColors.border, RoundedCornerShape(12.dp))
            .clickable(enabled = baseUrl.isNotEmpty()) {
                openExternalUrl(context, "$baseUrl/api/blobs/${artifact.hash}?inline=1&name=${artifact.relPath}")
            },
        contentAlignment = Alignment.Center,
    ) {
        val img = bitmap
        if (img != null) {
            Image(img, artifact.relPath, Modifier.fillMaxSize(), contentScale = ContentScale.Crop)
        } else {
            Muted(artifact.frame?.let { "#$it" } ?: "Image")
        }
    }
}

@Composable
private fun JobSummary(job: Job, tasks: List<Task>, now: Long, cancelling: Boolean, onCancel: () -> Unit) {
    val progress = jobProgress(job, tasks)
    FarmCard(spacing = 14.dp) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            EngineBadge(job.spec.engine)
            Pill(jobTone(job.status), RoundedCornerShape(7.dp), height = 24.dp)
            Muted("${job.submitter} · ${formatAgo(job.createdAt, now)}", Modifier.weight(1f), textAlign = TextAlign.End)
        }
        Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Row(verticalAlignment = Alignment.Bottom, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(
                    "${progress.pct}%",
                    Modifier.weight(1f),
                    fontSize = 40.sp,
                    lineHeight = 44.sp,
                    fontWeight = FontWeight.SemiBold,
                    letterSpacing = (-0.035).em,
                    style = Tabular,
                    maxLines = 1,
                )
                Num(progress.label, Modifier.padding(bottom = 6.dp), fontSize = 14.sp, fontWeight = FontWeight.Medium, color = farmColors.mutedForeground)
            }
            Bar(progress.pct / 100f, jobProgressColor(job.status), height = 6.dp)
        }
        job.error?.let { ErrorNote(it) }
        if (job.status.active) {
            Button(
                onCancel,
                Modifier.fillMaxWidth().height(46.dp),
                enabled = !cancelling,
                shape = RoundedCornerShape(14.dp),
                colors = ButtonDefaults.buttonColors(
                    containerColor = farmColors.failed.copy(alpha = 0.12f),
                    contentColor = farmColors.failed,
                    disabledContainerColor = farmColors.failed.copy(alpha = 0.06f),
                    disabledContentColor = farmColors.failed.copy(alpha = 0.5f),
                ),
                elevation = null,
            ) { Text(if (cancelling) "Cancelling…" else "Cancel job", fontSize = 15.sp, fontWeight = FontWeight.SemiBold) }
        }
    }
}

/** `1 done · 3 running`, leaving out states no task is in. */
private fun taskCounts(tasks: List<Task>): String = listOf(
    "done" to tasks.count { it.status == TaskStatus.Succeeded },
    "running" to tasks.count { it.status == TaskStatus.Running || it.status == TaskStatus.Assigned },
    "queued" to tasks.count { it.status == TaskStatus.Queued },
    "failed" to tasks.count { it.status == TaskStatus.Failed },
).filter { it.second > 0 }.joinToString(" · ") { "${it.second} ${it.first}" }

@Composable
private fun TaskRow(
    task: Task,
    hostnames: Map<String, String>,
    expanded: Boolean = false,
    onToggleLog: () -> Unit = {},
    fetchTaskLog: (suspend (String) -> String)? = null,
) {
    val tone = taskTone(task.status)
    val frames = task.payload.frames?.takeIf { it.isNotEmpty() }
        ?.let { if (it.size == 1) "frame ${it.first()}" else "frames ${it.first()}–${it.last()}" }
    val meta = listOfNotNull(frames, "attempt ${task.attempt}".takeIf { task.attempt > 1 }, tone.label).joinToString(" · ")
    val countColor = when (task.status) {
        TaskStatus.Succeeded -> farmColors.idleFg
        TaskStatus.Failed -> farmColors.failed
        TaskStatus.Running, TaskStatus.Assigned -> MaterialTheme.colorScheme.onSurface
        else -> farmColors.mutedForeground
    }
    Column(
        Modifier
            .fillMaxWidth()
            .clickable(enabled = fetchTaskLog != null, onClick = onToggleLog)
            .padding(horizontal = 16.dp),
    ) {
        Row(
            Modifier.heightIn(min = 58.dp).padding(vertical = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Num("${task.index + 1}", Modifier.width(18.dp), fontSize = 13.sp, fontWeight = FontWeight.Medium, color = farmColors.mutedForeground)
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(
                    task.host?.let { hostnames[it] ?: it.take(8) } ?: "Unassigned",
                    fontSize = 15.sp,
                    fontWeight = FontWeight.Medium,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                Muted(meta)
            }
            Bar(taskProgressPct(task) / 100f, taskProgressColor(task.status), Modifier.width(48.dp), height = 5.dp)
            Num(taskProgressText(task), Modifier.widthIn(min = 42.dp), fontSize = 13.sp, fontWeight = FontWeight.Medium, color = countColor, textAlign = TextAlign.End)
            if (fetchTaskLog != null) {
                Icon(
                    painterResource(R.drawable.ic_terminal),
                    contentDescription = "Task log",
                    modifier = Modifier.size(14.dp),
                    tint = if (expanded) farmColors.accent else farmColors.mutedForeground,
                )
            }
        }
        task.error?.let {
            Text(it, Modifier.padding(start = 28.dp, bottom = 10.dp), color = farmColors.failed,
                style = MaterialTheme.typography.bodySmall, maxLines = 3, overflow = TextOverflow.Ellipsis)
        }
        AnimatedVisibility(visible = expanded && fetchTaskLog != null) {
            if (fetchTaskLog != null) {
                TaskLogPanel(task, fetchTaskLog)
            }
        }
    }
}

@Composable
private fun TaskLogPanel(task: Task, fetchTaskLog: suspend (String) -> String) {
    val active = task.status == TaskStatus.Running || task.status == TaskStatus.Assigned
    val polled = rememberPolled(task.id to active, intervalMs = { if (active) 2_500 else 30_000 }) {
        fetchTaskLog(task.id)
    }
    val logText = polled.data
    Column(
        Modifier
            .fillMaxWidth()
            .padding(bottom = 14.dp)
            .clip(RoundedCornerShape(12.dp))
            .background(Color(0xFF0B0C10))
            .border(1.dp, Color(0x1AFFFFFF), RoundedCornerShape(12.dp))
            .padding(12.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.SpaceBetween) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                Icon(painterResource(R.drawable.ic_terminal), null, Modifier.size(12.dp), tint = farmColors.accent)
                Text("Task #${task.index + 1} log", fontSize = 11.sp, fontWeight = FontWeight.Medium, color = Color(0xFFA0A4AB))
            }
            if (!logText.isNullOrEmpty()) CopyPill(logText)
        }
        when {
            polled.error != null -> Text(polled.error!!, color = farmColors.failed, style = Mono.copy(fontSize = 11.sp))
            logText == null -> Text("Loading log…", color = Color(0xFF7B808A), style = Mono.copy(fontSize = 11.sp))
            logText.isBlank() -> Text("No log output yet.", color = Color(0xFF7B808A), style = Mono.copy(fontSize = 11.sp))
            else -> Text(
                logText.lines().takeLast(60).joinToString("\n"),
                color = Color(0xFFE5E8EC),
                style = Mono.copy(fontSize = 11.sp, lineHeight = 15.sp),
                modifier = Modifier.horizontalScroll(rememberScrollState()),
            )
        }
    }
}

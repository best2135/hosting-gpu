package dev.hostinggpu.app

import androidx.compose.foundation.BorderStroke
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
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.Composable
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
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import java.io.IOException
import kotlinx.coroutines.async
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.launch

@Composable
fun JobsScreen(api: Api, contentPadding: PaddingValues, onOpen: (String) -> Unit) {
    val jobs = rememberPolled(api) { api.jobs() }
    JobsContent(jobs.data, jobs.error, jobs.refreshing, jobs::refresh, contentPadding, System.currentTimeMillis(), onOpen)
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
) {
    var filter by rememberSaveable { mutableStateOf(JobFilter.All) }
    PullToRefreshBox(refreshing, onRefresh, Modifier.fillMaxSize().padding(top = contentPadding.calculateTopPadding())) {
        LazyColumn(
            Modifier.fillMaxSize(),
            contentPadding = listPadding(contentPadding),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            item { TitleRow("Jobs") }
            if (error != null) item { ErrorNote("Couldn't load jobs. $error") }
            when {
                jobs == null -> if (error == null) item { Muted("Loading jobs…") }
                jobs.isEmpty() -> item { Muted("No jobs yet.") }
                else -> {
                    item { FilterChips(jobs, filter) { filter = it } }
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
            val on = entry == selected
            // The chip draws 32dp tall inside a 44dp touch target.
            Box(
                Modifier.height(44.dp).selectable(on, role = Role.Tab, indication = null, interactionSource = null) {
                    onSelect(entry)
                },
                contentAlignment = Alignment.Center,
            ) {
                val shape = RoundedCornerShape(10.dp)
                Row(
                    Modifier
                        .height(32.dp)
                        .clip(shape)
                        .background(if (on) farmColors.selected else Color.Transparent)
                        .border(1.dp, if (on) Color.Transparent else farmColors.border, shape)
                        .padding(horizontal = 12.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    val color = if (on) MaterialTheme.colorScheme.onSurface else farmColors.mutedForeground
                    Text(entry.label, color = color, fontSize = 13.sp, fontWeight = FontWeight.Medium)
                    Num("${jobs.count(entry.matches)}", fontSize = 13.sp, color = farmColors.mutedForeground)
                }
            }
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
            .padding(horizontal = 14.dp, vertical = 12.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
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
            Num(progress.shortLabel)
        }
        Bar(progress.pct / 100f, jobProgressColor(job.status))
        val queued = if (job.status == JobStatus.Queued) "Queued · " else ""
        Muted(queued + jobMeta(job, now))
    }
}

@Composable
private fun FinishedJobRow(job: Job, now: Long, onClick: () -> Unit) {
    Row(
        Modifier
            .fillMaxWidth()
            .heightIn(min = 56.dp)
            .clickable(onClickLabel = "Open job", onClick = onClick)
            .padding(horizontal = 14.dp, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        val tone = jobTone(job.status)
        StatusDot(tone.dot)
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(job.name, fontSize = 14.sp, fontWeight = FontWeight.Medium, maxLines = 1, overflow = TextOverflow.Ellipsis)
            val status = if (job.status == JobStatus.Succeeded) "" else "${tone.label} · "
            Muted(status + jobMeta(job, now) + (job.error?.let { " · $it" } ?: ""))
        }
        Num(jobProgress(job).shortLabel, color = farmColors.mutedForeground)
    }
}

data class JobView(val detail: JobDetail, val hostnames: Map<String, String>)

@Composable
fun JobDetailScreen(api: Api, id: String, contentPadding: PaddingValues, onBack: () -> Unit) {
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
        view.data,
        view.error ?: cancelError?.takeIf { active },
        view.refreshing,
        onRefresh = {
            cancelError = null
            view.refresh()
        },
        contentPadding,
        System.currentTimeMillis(),
        onBack,
        cancelling,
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
) {
    var confirming by remember { mutableStateOf(false) }
    PullToRefreshBox(refreshing, onRefresh, Modifier.fillMaxSize().padding(top = contentPadding.calculateTopPadding())) {
        LazyColumn(
            Modifier.fillMaxSize(),
            contentPadding = listPadding(contentPadding),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            item {
                Row(
                    Modifier.offset(x = (-12).dp).heightIn(min = 48.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    IconButton(onBack) {
                        Icon(painterResource(R.drawable.ic_arrow_left), "Back to jobs", Modifier.size(22.dp))
                    }
                    Text(
                        view?.detail?.job?.name ?: "Job",
                        Modifier.semantics { heading() },
                        fontSize = 18.sp,
                        fontWeight = FontWeight.SemiBold,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
            if (error != null) item { ErrorNote(error) }
            if (view == null) {
                if (error == null) item { Muted("Loading job…") }
                return@LazyColumn
            }
            val (job, tasks) = view.detail
            item { JobSummary(job, tasks, now, cancelling) { confirming = true } }
            item { SectionLabel("Tasks", taskCounts(tasks)) }
            if (tasks.isNotEmpty()) item { GroupCard(tasks.sortedBy { it.index }) { TaskRow(it, view.hostnames) } }
        }
    }
    if (confirming) {
        AlertDialog(
            onDismissRequest = { confirming = false },
            title = { Text("Cancel this job?") },
            text = { Text("Running tasks stop and queued tasks never start.") },
            confirmButton = {
                TextButton({ confirming = false; onCancel() }) { Text("Cancel job", color = farmColors.failed) }
            },
            dismissButton = { TextButton({ confirming = false }) { Text("Keep running") } },
        )
    }
}

@Composable
private fun JobSummary(job: Job, tasks: List<Task>, now: Long, cancelling: Boolean, onCancel: () -> Unit) {
    val progress = jobProgress(job, tasks)
    FarmCard {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            EngineBadge(job.spec.engine)
            Pill(jobTone(job.status), RoundedCornerShape(6.dp), height = 24.dp)
            Muted("${job.submitter} · ${formatAgo(job.createdAt, now)}", Modifier.weight(1f), textAlign = TextAlign.End)
        }
        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Row(verticalAlignment = Alignment.Bottom, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Num("${progress.pct}%", Modifier.weight(1f), fontSize = 28.sp, fontWeight = FontWeight.Medium)
                Num(progress.label, Modifier.padding(bottom = 4.dp), fontSize = 13.sp, color = farmColors.mutedForeground)
            }
            Bar(progress.pct / 100f, jobProgressColor(job.status), height = 6.dp)
        }
        job.error?.let { ErrorNote(it) }
        if (job.status.active) {
            OutlinedButton(
                onCancel,
                Modifier.fillMaxWidth().height(44.dp),
                enabled = !cancelling,
                shape = RoundedCornerShape(12.dp),
                colors = ButtonDefaults.outlinedButtonColors(contentColor = farmColors.failed),
                border = BorderStroke(1.dp, farmColors.failed.copy(alpha = if (cancelling) 0.2f else 0.35f)),
            ) { Text(if (cancelling) "Cancelling…" else "Cancel job") }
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
private fun TaskRow(task: Task, hostnames: Map<String, String>) {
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
    Column(Modifier.padding(horizontal = 14.dp)) {
        Row(
            Modifier.heightIn(min = 52.dp).padding(vertical = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Num("#${task.index + 1}", Modifier.width(28.dp), color = farmColors.mutedForeground)
            Column(Modifier.weight(1f)) {
                Text(
                    task.host?.let { hostnames[it] ?: it.take(8) } ?: "Unassigned",
                    fontSize = 14.sp,
                    fontWeight = FontWeight.Medium,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                Muted(meta)
            }
            Bar(taskProgressPct(task) / 100f, taskProgressColor(task.status), Modifier.width(64.dp))
            Num(taskProgressText(task), Modifier.widthIn(min = 44.dp), color = countColor, textAlign = TextAlign.End)
        }
        // An error is content to read, so it keeps up to three lines under its row.
        task.error?.let {
            Text(it, Modifier.padding(start = 38.dp, bottom = 10.dp), color = farmColors.failed,
                style = MaterialTheme.typography.bodySmall, maxLines = 3, overflow = TextOverflow.Ellipsis)
        }
    }
}

package dev.hostinggpu.app

import android.content.Context
import android.net.Uri
import android.provider.OpenableColumns
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.foundation.text.input.rememberTextFieldState
import androidx.compose.foundation.text.input.setTextAndPlaceCursorAtEnd
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import java.io.IOException
import java.security.MessageDigest
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonArray
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put

enum class NewJobEngine(val wire: String, val label: String) {
    Session("session", "Session"),
    Command("command", "Script"),
    Container("container", "Container"),
    Distributed("distributed", "Cluster"),
    Blender("blender", "Blender"),
    Unity("unity", "Unity"),
    Unreal("unreal", "UE5"),
}

data class PickedFile(val uri: Uri, val name: String, val sizeBytes: Long)

/** A job the form built: its `spec` for `POST /api/jobs`, plus the files to upload and list as its inputs. */
data class JobDraft(val name: String, val spec: JsonObject, val files: List<PickedFile>, val targetHosts: List<String>)

private data class JobPreset(
    val label: String,
    val name: String,
    val runtime: String = "jupyter",
    val image: String = "",
    val port: String = "8888",
    val command: String = "",
    val script: String = "",
    val tasks: String = "1",
    val replicas: String = "1",
    val nodes: String = "2",
    val useGpu: Boolean = true,
    val minVramGb: String = "",
    val wholeHost: Boolean = false,
)

private val MOBILE_SESSION_PRESETS = listOf(
    JobPreset(
        label = "JupyterLab GPU",
        name = "JupyterLab PyTorch GPU",
        runtime = "jupyter",
        image = "quay.io/jupyter/pytorch-notebook:cuda12-latest",
        port = "8888",
        useGpu = true,
        minVramGb = "8",
    ),
    JobPreset(
        label = "ComfyUI",
        name = "ComfyUI Studio",
        runtime = "comfy_ui",
        image = "comfyanonymous/comfyui:latest",
        port = "8188",
        useGpu = true,
        minVramGb = "12",
    ),
    JobPreset(
        label = "vLLM Swarm",
        name = "vLLM OpenAI Server",
        runtime = "vllm",
        image = "vllm/vllm-openai:latest",
        port = "8000",
        command = "--model meta-llama/Llama-3.1-8B-Instruct --port 8000",
        replicas = "2",
        useGpu = true,
        minVramGb = "16",
    ),
)

private val MOBILE_SCRIPT_PRESETS = listOf(
    JobPreset(
        label = "GPU Check",
        name = "GPU & CUDA Diagnostics",
        script = "set -euo pipefail\nhostname\nnvidia-smi || echo 'no nvidia-smi'\necho 'PROGRESS: 100'",
        tasks = "1",
    ),
    JobPreset(
        label = "4× Python Shards",
        name = "Distributed Python Shards",
        script = "python3 -c \"import os, socket; print('Shard', os.environ['TASK_INDEX'], 'on', socket.gethostname()); print('PROGRESS: 100')\"",
        tasks = "4",
    ),
)

private val MOBILE_CONTAINER_PRESETS = listOf(
    JobPreset(
        label = "PyTorch CUDA",
        name = "PyTorch CUDA Batch",
        image = "pytorch/pytorch:2.5.1-cuda12.4-cudnn9-runtime",
        command = "python3 -c \"import torch; print('CUDA:', torch.cuda.is_available()); print('PROGRESS: 100')\"",
        tasks = "2",
        useGpu = true,
        minVramGb = "8",
    ),
    JobPreset(
        label = "Alpine Test",
        name = "Alpine Smoke Test",
        image = "alpine:3.20",
        command = "sh -c \"echo Hello task \$TASK_INDEX; echo PROGRESS: 100\"",
        tasks = "2",
        useGpu = false,
    ),
)

private val MOBILE_CLUSTER_PRESETS = listOf(
    JobPreset(
        label = "PyTorch DDP",
        name = "PyTorch DDP Training",
        image = "pytorch/pytorch:2.5.1-cuda12.4-cudnn9-runtime",
        command = "sh -c \"torchrun --nnodes=\$WORLD_SIZE --node_rank=\$NODE_RANK --master_addr=\$MASTER_ADDR --master_port=\$MASTER_PORT /work/train.py\"",
        nodes = "2",
        useGpu = true,
        minVramGb = "12",
        wholeHost = true,
    ),
    JobPreset(
        label = "NCCL Bench",
        name = "NCCL All-Reduce Benchmark",
        image = "pytorch/pytorch:2.5.1-cuda12.4-cudnn9-runtime",
        command = "python3 -c \"import torch, torch.distributed as d; d.init_process_group('nccl'); print('PROGRESS: 100')\"",
        nodes = "2",
        useGpu = true,
        minVramGb = "8",
        wholeHost = true,
    ),
)

@Composable
fun NewJobScreen(
    api: Api,
    contentPadding: PaddingValues,
    onBack: () -> Unit,
    onSubmitted: (String) -> Unit,
) {
    val hostsPolled = rememberPolled(api, intervalMs = { 15_000 }) { api.hosts() }
    val context = LocalContext.current
    NewJobContent(
        hosts = hostsPolled.data.orEmpty().map { it.host },
        contentPadding = contentPadding,
        onBack = onBack,
        submit = { draft, status -> submitDraft(api, context, draft, status) },
        onSubmitted = onSubmitted,
    )
}

/** Uploads the files the coordinator lacks, by SHA-256, and returns them as inputs. */
suspend fun uploadPicked(api: Api, context: Context, files: List<PickedFile>, status: (String) -> Unit): List<InputFile> {
    if (files.isEmpty()) return emptyList()
    status("Hashing ${files.size} file(s)…")
    val hashed = withContext(Dispatchers.IO) {
        files.map { f ->
            val bytes = context.contentResolver.openInputStream(f.uri)?.use { it.readBytes() }
                ?: throw IOException("Couldn't read ${f.name}")
            Triple(f.name, sha256Hex(bytes), bytes)
        }
    }
    val missing = api.missingBlobs(hashed.map { it.second }).toSet()
    return hashed.mapIndexed { idx, (name, hash, bytes) ->
        if (hash in missing) {
            status("Uploading $name (${idx + 1}/${hashed.size})…")
            api.uploadBlob(hash, bytes)
        }
        InputFile(name, hash, bytes.size.toLong())
    }
}

/** Uploads the draft's files, then creates the job and returns its id. */
private suspend fun submitDraft(api: Api, context: Context, draft: JobDraft, status: (String) -> Unit): String {
    val inputs = uploadPicked(api, context, draft.files, status)

    status("Submitting job…")
    val payload = buildJsonObject {
        put("name", draft.name)
        put("spec", draft.spec)
        put("inputs", buildJsonArray {
            inputs.forEach { input ->
                add(buildJsonObject {
                    put("rel_path", input.relPath)
                    put("hash", input.hash)
                    put("size_bytes", input.sizeBytes)
                })
            }
        })
        put("target_hosts", JsonArray(draft.targetHosts.map { JsonPrimitive(it) }))
    }.toString()
    return api.createJob(payload).id
}

/** The New Job form. [submit] sends a draft, reporting progress through its callback, and returns the job id. */
@Composable
fun NewJobContent(
    hosts: List<Host>,
    contentPadding: PaddingValues,
    onBack: () -> Unit,
    submit: suspend (JobDraft, (String) -> Unit) -> String,
    onSubmitted: (String) -> Unit,
) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()

    var engineName by rememberSaveable { mutableStateOf(NewJobEngine.Session.name) }
    val engine = NewJobEngine.valueOf(engineName)

    val nameState = rememberTextFieldState(MOBILE_SESSION_PRESETS[0].name)
    val scriptState = rememberTextFieldState(MOBILE_SCRIPT_PRESETS[0].script)
    val imageState = rememberTextFieldState(MOBILE_SESSION_PRESETS[0].image)
    val commandState = rememberTextFieldState("")
    val portState = rememberTextFieldState("8888")
    val tasksState = rememberTextFieldState("1")
    val replicasState = rememberTextFieldState("1")
    val nodesState = rememberTextFieldState("2")
    val masterPortState = rememberTextFieldState("29500")
    val minVramState = rememberTextFieldState("8")
    val blendFileState = rememberTextFieldState("")
    val framesState = rememberTextFieldState("1-100")
    val chunkState = rememberTextFieldState("10")
    val unityMethodState = rememberTextFieldState("BuildScript.PerformBuild")
    val unityTargetState = rememberTextFieldState("StandaloneLinux64")
    val ueProjectState = rememberTextFieldState("")
    val ueMapState = rememberTextFieldState("/Game/Maps/MainLevel")
    val ueSeqState = rememberTextFieldState("/Game/Cinematics/Shot01")
    val ueConfigState = rememberTextFieldState("/Game/Cinematics/MRQ_HighQuality")

    var sessionRuntime by rememberSaveable { mutableStateOf("jupyter") }
    var useGpu by rememberSaveable { mutableStateOf(true) }
    var wholeHost by rememberSaveable { mutableStateOf(false) }
    var persistWorkspace by rememberSaveable { mutableStateOf(true) }
    var encodeVideo by rememberSaveable { mutableStateOf(false) }
    var unityNoGraphics by rememberSaveable { mutableStateOf(false) }
    val selectedHosts = remember { mutableStateListOf<String>() }
    val pickedFiles = remember { mutableStateListOf<PickedFile>() }

    var submitting by remember { mutableStateOf(false) }
    var submitStatus by remember { mutableStateOf<String?>(null) }
    var error by remember { mutableStateOf<String?>(null) }

    val picker = rememberLauncherForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) { uris ->
        uris.forEach { uri ->
            val info = queryFile(context, uri)
            if (pickedFiles.none { it.name == info.name }) {
                pickedFiles.add(info)
                if (info.name.endsWith(".blend", ignoreCase = true) && blendFileState.text.isBlank()) {
                    blendFileState.setTextAndPlaceCursorAtEnd(info.name)
                }
            }
        }
    }

    fun applyPreset(preset: JobPreset) {
        nameState.setTextAndPlaceCursorAtEnd(preset.name)
        if (preset.image.isNotEmpty()) imageState.setTextAndPlaceCursorAtEnd(preset.image)
        commandState.setTextAndPlaceCursorAtEnd(preset.command)
        if (preset.script.isNotEmpty()) scriptState.setTextAndPlaceCursorAtEnd(preset.script)
        portState.setTextAndPlaceCursorAtEnd(preset.port)
        tasksState.setTextAndPlaceCursorAtEnd(preset.tasks)
        replicasState.setTextAndPlaceCursorAtEnd(preset.replicas)
        nodesState.setTextAndPlaceCursorAtEnd(preset.nodes)
        minVramState.setTextAndPlaceCursorAtEnd(preset.minVramGb)
        sessionRuntime = preset.runtime
        useGpu = preset.useGpu
        wholeHost = preset.wholeHost
        error = null
    }

    fun send() {
        val jobName = nameState.text.toString().trim()
        if (jobName.isEmpty()) {
            error = "Enter a job name."
            return
        }
        val minVramBytes = (minVramState.text.toString().trim().toDoubleOrNull() ?: 0.0).coerceAtLeast(0.0)
            .let { (it * 1024 * 1024 * 1024).toLong() }

        submitting = true
        error = null
        scope.launch {
            try {
                val cmdArgs = splitShellWords(commandState.text.toString())
                val specJson = when (engine) {
                    NewJobEngine.Session -> buildJsonObject {
                        put("engine", "session")
                        put("runtime", sessionRuntime)
                        put("image", imageState.text.toString().trim())
                        put("command", JsonArray(cmdArgs.map { JsonPrimitive(it) }))
                        put("env", JsonArray(emptyList()))
                        put("port", portState.text.toString().trim().toIntOrNull() ?: 8888)
                        put("persist_workspace", persistWorkspace)
                        put("use_gpu", useGpu)
                        put("min_vram_bytes", minVramBytes)
                        put("min_cuda", JsonNull)
                        put("whole_host", wholeHost)
                        val reps = replicasState.text.toString().trim().toIntOrNull() ?: 1
                        if (reps > 1) put("replicas", reps)
                    }
                    NewJobEngine.Command -> buildJsonObject {
                        put("engine", "command")
                        put("script", scriptState.text.toString())
                        put("env", JsonArray(emptyList()))
                        put("tasks", tasksState.text.toString().trim().toIntOrNull() ?: 1)
                        put("min_vram_bytes", minVramBytes)
                        put("min_cuda", JsonNull)
                        put("whole_host", wholeHost)
                    }
                    NewJobEngine.Container -> buildJsonObject {
                        put("engine", "container")
                        put("image", imageState.text.toString().trim())
                        put("command", JsonArray(cmdArgs.map { JsonPrimitive(it) }))
                        put("env", JsonArray(emptyList()))
                        put("tasks", tasksState.text.toString().trim().toIntOrNull() ?: 1)
                        put("use_gpu", useGpu)
                        put("min_vram_bytes", minVramBytes)
                        put("min_cuda", JsonNull)
                        put("whole_host", wholeHost)
                    }
                    NewJobEngine.Distributed -> buildJsonObject {
                        put("engine", "distributed")
                        put("image", imageState.text.toString().trim())
                        put("command", JsonArray(cmdArgs.map { JsonPrimitive(it) }))
                        put("env", JsonArray(emptyList()))
                        put("nodes", nodesState.text.toString().trim().toIntOrNull() ?: 2)
                        put("master_port", masterPortState.text.toString().trim().toIntOrNull() ?: 29500)
                        put("use_gpu", useGpu)
                        put("min_vram_bytes", minVramBytes)
                        put("min_cuda", JsonNull)
                        put("whole_host", wholeHost)
                    }
                    NewJobEngine.Blender -> buildJsonObject {
                        put("engine", "blender")
                        put("blend_file", blendFileState.text.toString().trim())
                        put("scene", JsonNull)
                        put("frames", framesState.text.toString().trim().ifEmpty { "1-100" })
                        put("chunk_size", chunkState.text.toString().trim().toIntOrNull() ?: 10)
                        put("format", "PNG")
                        put("device", "auto")
                        put("render_engine", JsonNull)
                        put("samples", JsonNull)
                        put("resolution", JsonNull)
                        put("python_script", JsonNull)
                        put("encode_video", encodeVideo)
                        put("video_fps", if (encodeVideo) JsonPrimitive(24) else JsonNull)
                        put("video_crf", if (encodeVideo) JsonPrimitive(18) else JsonNull)
                    }
                    NewJobEngine.Unity -> buildJsonObject {
                        put("engine", "unity")
                        put("task_count", tasksState.text.toString().trim().toIntOrNull() ?: 1)
                        put("project_dir", ".")
                        put("execute_method", unityMethodState.text.toString().trim())
                        val tgt = unityTargetState.text.toString().trim()
                        put("build_target", if (tgt.isEmpty()) JsonNull else JsonPrimitive(tgt))
                        put("engine_version", JsonNull)
                        put("extra_args", JsonArray(emptyList()))
                        put("no_graphics", unityNoGraphics)
                    }
                    NewJobEngine.Unreal -> buildJsonObject {
                        put("engine", "unreal")
                        put("project_file", ueProjectState.text.toString().trim())
                        put("map", ueMapState.text.toString().trim())
                        put("sequence", ueSeqState.text.toString().trim())
                        put("config", ueConfigState.text.toString().trim())
                        put("engine_version", JsonNull)
                        put("frames", framesState.text.toString().trim().ifEmpty { "1-120" })
                        put("chunk_size", chunkState.text.toString().trim().toIntOrNull() ?: 10)
                        put("encode_video", encodeVideo)
                        put("video_fps", if (encodeVideo) JsonPrimitive(24) else JsonNull)
                        put("video_crf", if (encodeVideo) JsonPrimitive(18) else JsonNull)
                    }
                }

                val draft = JobDraft(jobName, specJson, pickedFiles.toList(), selectedHosts.toList())
                onSubmitted(submit(draft) { submitStatus = it })
            } catch (e: IOException) {
                error = e.message ?: e.toString()
            } finally {
                submitting = false
                submitStatus = null
            }
        }
    }

    val minVramBytes = ((minVramState.text.toString().trim().toDoubleOrNull() ?: 0.0) * 1024 * 1024 * 1024).toLong()
    val eligibleHosts = hosts.filter { hostMatchesEngine(it, engine.wire, useGpu, minVramBytes, unityNoGraphics) }

    Column(
        Modifier
            .fillMaxSize()
            .padding(top = contentPadding.calculateTopPadding())
            .imePadding()
            .verticalScroll(rememberScrollState())
            .padding(
                start = 16.dp,
                end = 16.dp,
                top = 8.dp,
                bottom = contentPadding.calculateBottomPadding() + 28.dp,
            ),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        TitleRow("New job", leading = { BackBadge(onBack, "Close") })

        if (error != null) ErrorNote(error!!)

        // Every workload stays visible, wrapping instead of scrolling off the edge.
        SectionLabel("Workload")
        FlowRow(
            Modifier.fillMaxWidth().selectableGroup(),
            horizontalArrangement = Arrangement.spacedBy(6.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            NewJobEngine.entries.forEach { entry ->
                ChoiceChip(entry.label, entry == engine, {
                    engineName = entry.name
                    when (entry) {
                        NewJobEngine.Session -> applyPreset(MOBILE_SESSION_PRESETS[0])
                        NewJobEngine.Command -> applyPreset(MOBILE_SCRIPT_PRESETS[0])
                        NewJobEngine.Container -> applyPreset(MOBILE_CONTAINER_PRESETS[0])
                        NewJobEngine.Distributed -> applyPreset(MOBILE_CLUSTER_PRESETS[0])
                        NewJobEngine.Blender -> nameState.setTextAndPlaceCursorAtEnd("Blender Render")
                        NewJobEngine.Unity -> nameState.setTextAndPlaceCursorAtEnd("Unity Build")
                        NewJobEngine.Unreal -> nameState.setTextAndPlaceCursorAtEnd("UE5 MRQ Render")
                    }
                })
            }
        }

        // Presets strip where available
        val presets = when (engine) {
            NewJobEngine.Session -> MOBILE_SESSION_PRESETS
            NewJobEngine.Command -> MOBILE_SCRIPT_PRESETS
            NewJobEngine.Container -> MOBILE_CONTAINER_PRESETS
            NewJobEngine.Distributed -> MOBILE_CLUSTER_PRESETS
            else -> emptyList()
        }
        if (presets.isNotEmpty()) {
            Row(
                Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Muted("Presets", Modifier.padding(start = 4.dp, end = 4.dp))
                presets.forEach { preset ->
                    SmallAction(preset.label, { applyPreset(preset) }, tint = farmColors.busyFg)
                }
            }
        }

        SectionLabel("Configuration")
        FarmCard(spacing = 14.dp) {
            FormInput("Job name", nameState, placeholder = "My GPU job", code = false)

            when (engine) {
                NewJobEngine.Session -> {
                    LabeledField("Runtime") {
                        Row(Modifier.fillMaxWidth().selectableGroup(), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                            listOf("jupyter" to "Jupyter", "comfy_ui" to "ComfyUI", "vllm" to "vLLM", "custom" to "Custom").forEach { (id, lbl) ->
                                ChoiceChip(lbl, sessionRuntime == id, { sessionRuntime = id }, role = Role.RadioButton)
                            }
                        }
                    }
                    FormInput("Docker image", imageState, placeholder = "vllm/vllm-openai:latest")
                    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                        FormInput("Port", portState, Modifier.weight(1f), numeric = true)
                        if (sessionRuntime == "vllm" || sessionRuntime == "custom") {
                            FormInput("Swarm replicas", replicasState, Modifier.weight(1f), numeric = true)
                        }
                    }
                    FormInput("Command / args (optional)", commandState, placeholder = "--model ...")
                    ToggleRow("Persist /workspace", persistWorkspace) { persistWorkspace = it }
                    ToggleRow("Request GPU", useGpu) { useGpu = it }
                    if (useGpu) {
                        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                            FormInput("Min VRAM (GiB)", minVramState, Modifier.weight(1f), numeric = true)
                        }
                        ToggleRow("Whole host (all GPUs)", wholeHost) { wholeHost = it }
                    }
                }
                NewJobEngine.Command -> {
                    FormInput("Shell script", scriptState, multiline = true, placeholder = "nvidia-smi")
                    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                        FormInput("Tasks", tasksState, Modifier.weight(1f), numeric = true)
                        FormInput("Min VRAM (GiB)", minVramState, Modifier.weight(1f), numeric = true)
                    }
                    ToggleRow("Whole host (all GPUs)", wholeHost) { wholeHost = it }
                }
                NewJobEngine.Container -> {
                    FormInput("Docker image", imageState, placeholder = "pytorch/pytorch:latest")
                    FormInput("Command", commandState, placeholder = "python3 train.py")
                    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                        FormInput("Tasks", tasksState, Modifier.weight(1f), numeric = true)
                        FormInput("Min VRAM (GiB)", minVramState, Modifier.weight(1f), numeric = true)
                    }
                    ToggleRow("Request GPU", useGpu) { useGpu = it }
                    if (useGpu) ToggleRow("Whole host (all GPUs)", wholeHost) { wholeHost = it }
                }
                NewJobEngine.Distributed -> {
                    FormInput("Docker image", imageState, placeholder = "pytorch/pytorch:latest")
                    FormInput("Command", commandState, placeholder = "torchrun ...")
                    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                        FormInput("Nodes", nodesState, Modifier.weight(1f), numeric = true)
                        FormInput("Master port", masterPortState, Modifier.weight(1f), numeric = true)
                    }
                    FormInput("Min VRAM (GiB)", minVramState, numeric = true)
                    ToggleRow("Request GPU", useGpu) { useGpu = it }
                    ToggleRow("Whole host per rank", wholeHost) { wholeHost = it }
                }
                NewJobEngine.Blender -> {
                    FormInput(".blend filename (pick below)", blendFileState, placeholder = "scene.blend")
                    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                        FormInput("Frames", framesState, Modifier.weight(1f), placeholder = "1-100")
                        FormInput("Chunk size", chunkState, Modifier.weight(1f), numeric = true)
                    }
                    ToggleRow("Encode output.mp4", encodeVideo) { encodeVideo = it }
                }
                NewJobEngine.Unity -> {
                    FormInput("Execute method", unityMethodState, placeholder = "BuildScript.PerformBuild")
                    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                        FormInput("Build target", unityTargetState, Modifier.weight(1f), placeholder = "StandaloneLinux64")
                        FormInput("Tasks", tasksState, Modifier.weight(1f), numeric = true)
                    }
                    ToggleRow("Disable GPU (-nographics)", unityNoGraphics) { unityNoGraphics = it }
                }
                NewJobEngine.Unreal -> {
                    FormInput(".uproject path", ueProjectState, placeholder = "MyGame.uproject")
                    FormInput("Map", ueMapState)
                    FormInput("Sequence", ueSeqState)
                    FormInput("MRQ Config", ueConfigState)
                    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                        FormInput("Frames", framesState, Modifier.weight(1f), placeholder = "1-120")
                        FormInput("Chunk size", chunkState, Modifier.weight(1f), numeric = true)
                    }
                    ToggleRow("Encode output.mp4", encodeVideo) { encodeVideo = it }
                }
            }
        }

        SectionLabel("Input files", if (pickedFiles.isEmpty()) "Optional" else "${pickedFiles.size}")
        FarmCard(spacing = 12.dp) {
            if (pickedFiles.isEmpty()) {
                Muted("Attach scripts, .blend scenes, or datasets to stage on the worker.", maxLines = 2)
            } else {
                pickedFiles.forEach { file ->
                    Row(
                        Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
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

        SectionLabel("Target hosts", "${eligibleHosts.size} eligible")
        FarmCard(spacing = 10.dp) {
            if (hosts.isEmpty()) {
                Muted("No hosts online right now.")
            } else {
                FlowRow(
                    Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    ChoiceChip("Any eligible", selectedHosts.isEmpty(), { selectedHosts.clear() }, role = Role.Checkbox)
                    hosts.forEach { host ->
                        val picked = host.id in selectedHosts
                        ChoiceChip(
                            host.spec.hostname,
                            picked,
                            { if (picked) selectedHosts.remove(host.id) else selectedHosts.add(host.id) },
                            role = Role.Checkbox,
                            dot = if (host in eligibleHosts) farmColors.idle else farmColors.offline,
                        )
                    }
                }
            }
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
            Text(
                submitStatus ?: "Submit ${engine.label.lowercase()} job",
                fontSize = 15.sp,
                fontWeight = FontWeight.SemiBold,
            )
        }
    }
}

/** A labeled form field. Numbers use tabular figures; everything else but the job name is code, in monospace. */
@Composable
internal fun FormInput(
    label: String,
    state: TextFieldState,
    modifier: Modifier = Modifier,
    placeholder: String = "",
    multiline: Boolean = false,
    numeric: Boolean = false,
    code: Boolean = !numeric,
) {
    LabeledField(label, modifier) {
        FarmTextField(
            state,
            placeholder = placeholder,
            code = code,
            multiline = multiline,
            keyboardOptions = KeyboardOptions(keyboardType = if (numeric) KeyboardType.Number else KeyboardType.Text),
            fontSize = if (code) 12.5.sp else 14.sp,
        )
    }
}

/** A switch row in the iOS manner: label at the start, a green track when on. */
@Composable
internal fun ToggleRow(label: String, checked: Boolean, onCheckedChange: (Boolean) -> Unit) {
    Row(
        Modifier.fillMaxWidth().heightIn(min = 40.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.SpaceBetween,
    ) {
        Text(label, Modifier.weight(1f), fontSize = 14.sp, fontWeight = FontWeight.Medium)
        Switch(
            checked = checked,
            onCheckedChange = onCheckedChange,
            colors = SwitchDefaults.colors(
                checkedThumbColor = Color.White,
                checkedTrackColor = farmColors.idle,
                checkedBorderColor = Color.Transparent,
                uncheckedThumbColor = Color.White,
                uncheckedTrackColor = farmColors.track,
                uncheckedBorderColor = Color.Transparent,
            ),
            thumbContent = {},
        )
    }
}

internal fun queryFile(context: Context, uri: Uri): PickedFile {
    var name = uri.lastPathSegment?.substringAfterLast('/') ?: "input.bin"
    var size = 0L
    context.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE), null, null, null)?.use { c ->
        if (c.moveToFirst()) {
            val nIdx = c.getColumnIndex(OpenableColumns.DISPLAY_NAME)
            val sIdx = c.getColumnIndex(OpenableColumns.SIZE)
            if (nIdx >= 0) c.getString(nIdx)?.let { name = it }
            if (sIdx >= 0) size = c.getLong(sIdx)
        }
    }
    return PickedFile(uri, name, size)
}

private fun sha256Hex(bytes: ByteArray): String =
    MessageDigest.getInstance("SHA-256").digest(bytes).joinToString("") { "%02x".format(it) }

internal fun splitShellWords(raw: String): List<String> {
    val trimmed = raw.trim()
    if (trimmed.isEmpty()) return emptyList()
    val out = mutableListOf<String>()
    val cur = StringBuilder()
    var quote: Char? = null
    for (ch in trimmed) {
        when {
            quote != null && ch == quote -> quote = null
            quote != null -> cur.append(ch)
            ch == '"' || ch == '\'' -> quote = ch
            ch.isWhitespace() -> if (cur.isNotEmpty()) {
                out.add(cur.toString())
                cur.clear()
            }
            else -> cur.append(ch)
        }
    }
    if (cur.isNotEmpty()) out.add(cur.toString())
    return out
}

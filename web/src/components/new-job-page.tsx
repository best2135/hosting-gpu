import {
  ArrowLeft,
  Check,
  CheckCircle2,
  FileBox,
  FileCode2,
  FolderUp,
  LoaderCircle,
  Plus,
  Server,
  Sparkles,
  Trash2,
  TriangleAlert,
  Upload,
  X,
} from "lucide-react"
import { useMemo, useRef, useState, type DragEvent, type FormEvent, type InputHTMLAttributes, type ReactNode } from "react"
import { Link, useNavigate, useSearchParams } from "react-router"
import { coordinatorBlock, useDashboard } from "@/app/dashboard-context"
import { CoordinatorError } from "@/components/coordinator-error"
import { StatusBadge } from "@/components/status-badge"
import { WorkloadIcon } from "@/components/workload-badge"
import { Button } from "@/components/ui/button"
import { Progress } from "@/components/ui/progress"
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group"
import type { CyclesDevice } from "@/gen/CyclesDevice"
import type { EnvVar } from "@/gen/EnvVar"
import type { HostId } from "@/gen/HostId"
import type { JobSpec } from "@/gen/JobSpec"
import type { SessionRuntime } from "@/gen/SessionRuntime"
import { formatBytes } from "@/lib/format"
import { chunkFrames, isSafeRelPath, parseFrames } from "@/lib/frames"
import { gpuSummary } from "@/lib/telemetry"
import {
  JobSubmitError,
  submitJob,
  type InputBlobCandidate,
  type UploadProgress,
} from "@/lib/upload"
import { cn } from "@/lib/utils"
import {
  hostCapabilityPills,
  hostMatchesWorkload,
  parseCudaVersion,
  parseShellArgs,
  SESSION_RUNTIME_META,
  sessionRuntimeLabel,
  WORKLOAD_META,
  type HostMatchQuery,
  type WorkloadEngine,
} from "@/lib/workloads"

const GiB = 1024 ** 3

const WORKLOAD_TABS: ReadonlyArray<{ id: WorkloadEngine; label: string; subtitle: string }> = [
  { id: "blender", label: "Blender", subtitle: "Cycles / EEVEE frame render" },
  { id: "command", label: "Script", subtitle: "Distributed shell & Python" },
  { id: "container", label: "Container / AI", subtitle: "Docker & GPU batch inference" },
  { id: "session", label: "Interactive Session", subtitle: "Jupyter, ComfyUI & vLLM" },
  { id: "distributed", label: "Multi-Node Cluster", subtitle: "Gang-scheduled DDP / NCCL" },
  { id: "unreal", label: "Unreal Engine 5", subtitle: "Movie Render Queue" },
  { id: "unity", label: "Unity", subtitle: "Headless batchmode builds" },
]

const SESSION_RUNTIMES: ReadonlyArray<{ id: SessionRuntime; label: string }> = [
  { id: "jupyter", label: "JupyterLab" },
  { id: "comfy_ui", label: "ComfyUI" },
  { id: "vllm", label: "vLLM" },
  { id: "custom", label: "Custom" },
]

const FORMATS = [
  { id: "PNG", label: "PNG" },
  { id: "JPEG", label: "JPEG" },
  { id: "OPEN_EXR", label: "OpenEXR" },
] as const

const RENDER_ENGINES = [
  { id: "DEFAULT", label: "File default" },
  { id: "CYCLES", label: "Cycles" },
  { id: "BLENDER_EEVEE", label: "EEVEE" },
] as const

const DEVICES: ReadonlyArray<{ id: CyclesDevice; label: string }> = [
  { id: "auto", label: "Auto" },
  { id: "optix", label: "OptiX" },
  { id: "cuda", label: "CUDA" },
  { id: "hip", label: "HIP" },
  { id: "metal", label: "Metal" },
  { id: "cpu", label: "CPU" },
]

type ScriptPreset = {
  id: string
  label: string
  jobName: string
  script: string
  tasks: number
  minVramGb: string
  minCuda: string
  wholeHost: boolean
  env: EnvRow[]
}

type ContainerPreset = {
  id: string
  label: string
  jobName: string
  image: string
  command: string
  tasks: number
  useGpu: boolean
  minVramGb: string
  minCuda: string
  wholeHost: boolean
  env: EnvRow[]
}

type SessionPreset = {
  id: string
  label: string
  jobName: string
  runtime: SessionRuntime
  image: string
  port: number
  command: string
  persistWorkspace: boolean
  useGpu: boolean
  minVramGb: string
  minCuda: string
  wholeHost: boolean
  env: EnvRow[]
}

type DistributedPreset = {
  id: string
  label: string
  jobName: string
  image: string
  command: string
  nodes: number
  masterPort: number
  useGpu: boolean
  minVramGb: string
  minCuda: string
  wholeHost: boolean
  env: EnvRow[]
}

type EnvRow = { id: number; key: string; value: string }

const SCRIPT_PRESETS: readonly ScriptPreset[] = [
  {
    id: "gpu-check",
    label: "GPU & CUDA Check",
    jobName: "GPU & CUDA Diagnostics",
    script: [
      "set -euo pipefail",
      "echo '=== Host & GPU Report ===' > \"$OUT_DIR/gpu_check.txt\"",
      "hostname >> \"$OUT_DIR/gpu_check.txt\"",
      "echo \"TASK_INDEX=$TASK_INDEX TASK_COUNT=$TASK_COUNT CUDA_VISIBLE_DEVICES=${CUDA_VISIBLE_DEVICES:-none}\" >> \"$OUT_DIR/gpu_check.txt\"",
      "if command -v nvidia-smi >/dev/null 2>&1; then",
      "  nvidia-smi >> \"$OUT_DIR/gpu_check.txt\"",
      "else",
      "  echo 'nvidia-smi not installed' >> \"$OUT_DIR/gpu_check.txt\"",
      "fi",
      "echo 'PROGRESS: 100'",
    ].join("\n"),
    tasks: 1,
    minVramGb: "",
    minCuda: "",
    wholeHost: false,
    env: [],
  },
  {
    id: "python-fanout",
    label: "N-Way Python Fan-Out",
    jobName: "Distributed Python Shards",
    script: [
      "python3 - <<'PY'",
      "import json, os, socket, time",
      "idx = int(os.environ['TASK_INDEX'])",
      "count = int(os.environ['TASK_COUNT'])",
      "out_dir = os.environ['OUT_DIR']",
      "total = 0",
      "for step in range(1, 6):",
      "    total += (idx + 1) * step * 100",
      "    print(f'PROGRESS: {step * 20}', flush=True)",
      "    time.sleep(0.2)",
      "with open(os.path.join(out_dir, f'shard_{idx}.json'), 'w') as fh:",
      "    json.dump({'shard': idx, 'of': count, 'host': socket.gethostname(), 'total': total}, fh, indent=2)",
      "PY",
    ].join("\n"),
    tasks: 4,
    minVramGb: "",
    minCuda: "",
    wholeHost: false,
    env: [{ id: 1, key: "PYTHONUNBUFFERED", value: "1" }],
  },
  {
    id: "ffmpeg-video",
    label: "FFmpeg Video Process",
    jobName: "FFmpeg Video Transcode",
    script: [
      "set -euo pipefail",
      "INPUT=$(ls *.mp4 *.mov *.mkv 2>/dev/null | head -n 1 || true)",
      "if [ -z \"$INPUT\" ]; then",
      "  echo 'No input video found; generating 3s test pattern...'",
      "  ffmpeg -y -f lavfi -i testsrc2=size=1280x720:rate=30 -t 3 -c:v libx264 -pix_fmt yuv420p -movflags +faststart \"$OUT_DIR/output.mp4\"",
      "else",
      "  ffmpeg -y -i \"$INPUT\" -c:v libx264 -crf 20 -pix_fmt yuv420p -movflags +faststart \"$OUT_DIR/output.mp4\"",
      "fi",
      "echo 'PROGRESS: 100'",
    ].join("\n"),
    tasks: 1,
    minVramGb: "",
    minCuda: "",
    wholeHost: false,
    env: [],
  },
]

const CONTAINER_PRESETS: readonly ContainerPreset[] = [
  {
    id: "pytorch-cuda",
    label: "PyTorch CUDA",
    jobName: "PyTorch CUDA Batch",
    image: "pytorch/pytorch:2.5.1-cuda12.4-cudnn9-runtime",
    command: `python3 -c "import json, os, torch; idx=os.environ['TASK_INDEX']; print('PROGRESS: 50', flush=True); info={'cuda': torch.cuda.is_available(), 'device': torch.cuda.get_device_name(0) if torch.cuda.is_available() else 'cpu', 'task': idx}; open(os.path.join(os.environ['OUT_DIR'], f'torch_{idx}.json'), 'w').write(json.dumps(info, indent=2)); print('PROGRESS: 100', flush=True)"`,
    tasks: 2,
    useGpu: true,
    minVramGb: "8",
    minCuda: "12.0",
    wholeHost: false,
    env: [{ id: 1, key: "PYTHONUNBUFFERED", value: "1" }],
  },
  {
    id: "comfyui-batch",
    label: "ComfyUI Batch",
    jobName: "ComfyUI Workflow Batch",
    image: "yanwk/comfyui-boot:cu124-slim",
    command: `sh -c "python3 run_workflow.py --workflow /work/workflow_api.json --shard $TASK_INDEX/$TASK_COUNT --output $OUT_DIR"`,
    tasks: 4,
    useGpu: true,
    minVramGb: "12",
    minCuda: "12.0",
    wholeHost: false,
    env: [{ id: 1, key: "COMFYUI_OUTPUT_DIR", value: "/outputs" }],
  },
  {
    id: "whisper-audio",
    label: "Whisper Audio",
    jobName: "Whisper Transcription",
    image: "ghcr.io/systran/faster-whisper:latest-cuda12",
    command: `python3 -c "import os, glob; print('Files:', glob.glob('/work/*')); print('PROGRESS: 100')"`,
    tasks: 1,
    useGpu: true,
    minVramGb: "6",
    minCuda: "12.0",
    wholeHost: false,
    env: [{ id: 1, key: "WHISPER_MODEL", value: "large-v3" }],
  },
  {
    id: "alpine-quick",
    label: "Alpine Quick Test",
    jobName: "Alpine Smoke Test",
    image: "alpine:3.20",
    command: `sh -c "echo 'Hello from task '$TASK_INDEX' of '$TASK_COUNT > $OUT_DIR/task_$TASK_INDEX.txt && echo 'PROGRESS: 100'"`,
    tasks: 2,
    useGpu: false,
    minVramGb: "",
    minCuda: "",
    wholeHost: false,
    env: [],
  },
]

const SESSION_PRESETS: readonly SessionPreset[] = [
  {
    id: "jupyter-pytorch",
    label: "JupyterLab PyTorch GPU",
    jobName: "JupyterLab PyTorch GPU",
    runtime: "jupyter",
    image: "quay.io/jupyter/pytorch-notebook:cuda12-latest",
    port: 8888,
    command: "",
    persistWorkspace: true,
    useGpu: true,
    minVramGb: "8",
    minCuda: "12.0",
    wholeHost: false,
    env: [],
  },
  {
    id: "comfyui",
    label: "ComfyUI",
    jobName: "ComfyUI Studio",
    runtime: "comfy_ui",
    image: "comfyanonymous/comfyui:latest",
    port: 8188,
    command: "",
    persistWorkspace: true,
    useGpu: true,
    minVramGb: "12",
    minCuda: "12.0",
    wholeHost: false,
    env: [],
  },
  {
    id: "vllm-openai",
    label: "vLLM OpenAI Server",
    jobName: "vLLM OpenAI Server",
    runtime: "vllm",
    image: "vllm/vllm-openai:latest",
    port: 8000,
    command: "--model meta-llama/Llama-3.1-8B-Instruct --port 8000",
    persistWorkspace: true,
    useGpu: true,
    minVramGb: "16",
    minCuda: "12.0",
    wholeHost: false,
    env: [],
  },
  {
    id: "custom-web",
    label: "Custom Web Container",
    jobName: "Custom Web Session",
    runtime: "custom",
    image: "python:3.12-slim",
    port: 8080,
    command: "python3 -m http.server 8080 --directory /workspace",
    persistWorkspace: true,
    useGpu: false,
    minVramGb: "",
    minCuda: "",
    wholeHost: false,
    env: [],
  },
]

const DISTRIBUTED_PRESETS: readonly DistributedPreset[] = [
  {
    id: "pytorch-ddp",
    label: "PyTorch DDP / torchrun",
    jobName: "PyTorch DDP Training",
    image: "pytorch/pytorch:2.5.1-cuda12.4-cudnn9-runtime",
    command: `sh -c "torchrun --nnodes=$WORLD_SIZE --nproc_per_node=$LOCAL_WORLD_SIZE --node_rank=$NODE_RANK --master_addr=$MASTER_ADDR --master_port=$MASTER_PORT /work/train_ddp.py"`,
    nodes: 2,
    masterPort: 29500,
    useGpu: true,
    minVramGb: "12",
    minCuda: "12.0",
    wholeHost: true,
    env: [
      { id: 1, key: "PYTHONUNBUFFERED", value: "1" },
      { id: 2, key: "NCCL_DEBUG", value: "INFO" },
    ],
  },
  {
    id: "nccl-allreduce",
    label: "NCCL All-Reduce Benchmark",
    jobName: "NCCL All-Reduce Benchmark",
    image: "pytorch/pytorch:2.5.1-cuda12.4-cudnn9-runtime",
    command: `python3 -c "import os, torch, torch.distributed as dist; dist.init_process_group(backend='nccl'); rank=dist.get_rank(); world=dist.get_world_size(); t=torch.ones(1024*1024, device='cuda')*(rank+1); dist.all_reduce(t); print(f'Rank {rank}/{world}: sum={t[0].item()}', flush=True); print('PROGRESS: 100', flush=True)"`,
    nodes: 2,
    masterPort: 29500,
    useGpu: true,
    minVramGb: "8",
    minCuda: "12.0",
    wholeHost: true,
    env: [
      { id: 1, key: "PYTHONUNBUFFERED", value: "1" },
      { id: 2, key: "NCCL_DEBUG", value: "INFO" },
    ],
  },
]

const INPUT_CLASS =
  "h-9 w-full rounded-lg border border-input bg-background px-3 text-sm outline-none transition-colors placeholder:text-muted-foreground focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/50 disabled:cursor-not-allowed disabled:opacity-50 aria-invalid:border-destructive aria-invalid:ring-3 aria-invalid:ring-destructive/20 dark:bg-input/30"

const TEXTAREA_CLASS =
  "min-h-36 w-full rounded-lg border border-input bg-background p-3 font-mono text-xs leading-relaxed outline-none transition-colors placeholder:text-muted-foreground focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/50 disabled:cursor-not-allowed disabled:opacity-50 aria-invalid:border-destructive aria-invalid:ring-3 aria-invalid:ring-destructive/20 dark:bg-input/30"

const DIRECTORY_INPUT_ATTRS = {
  webkitdirectory: "",
  directory: "",
} as unknown as InputHTMLAttributes<HTMLInputElement>

function normalizeCandidatePath(raw: string): string {
  return raw.replace(/\\/g, "/").replace(/^\/+/, "")
}

function fileToCandidate(file: File): InputBlobCandidate {
  const withRel = file as File & { webkitRelativePath?: string }
  const rawPath = withRel.webkitRelativePath && withRel.webkitRelativePath.length > 0
    ? withRel.webkitRelativePath
    : file.name
  return { file, relPath: normalizeCandidatePath(rawPath) }
}

function mergeCandidates(
  existing: readonly InputBlobCandidate[],
  incoming: readonly InputBlobCandidate[],
): InputBlobCandidate[] {
  const byPath = new Map<string, InputBlobCandidate>()
  for (const item of existing) byPath.set(item.relPath, item)
  for (const item of incoming) byPath.set(item.relPath, item)
  return [...byPath.values()].sort((a, b) => a.relPath.localeCompare(b.relPath))
}

function progressLabel(progress: UploadProgress): { title: string; detail: string; pct: number | null } {
  switch (progress.stage) {
    case "hashing": {
      const pct = progress.total > 0 ? Math.min(100, Math.round((progress.bytes / progress.total) * 100)) : 100
      const countSuffix =
        progress.fileCount && progress.fileCount > 1
          ? ` (${progress.fileIndex ?? 1}/${progress.fileCount})`
          : ""
      return {
        title: `Hashing files (SHA-256)${countSuffix}…`,
        detail: `${formatBytes(progress.bytes)} / ${formatBytes(progress.total)}`,
        pct,
      }
    }
    case "checking":
      return {
        title: "Checking coordinator blob cache…",
        detail:
          progress.fileCount && progress.fileCount > 1
            ? `Deduplicating ${progress.fileCount} unique blobs`
            : "Deduplicating input bytes",
        pct: null,
      }
    case "uploading": {
      const pct = progress.total > 0 ? Math.min(100, Math.round((progress.bytes / progress.total) * 100)) : 100
      const countSuffix =
        progress.fileCount && progress.fileCount > 1
          ? ` (${progress.fileIndex ?? 1}/${progress.fileCount})`
          : ""
      return {
        title: `Uploading missing blobs${countSuffix}…`,
        detail: `${formatBytes(progress.bytes)} / ${formatBytes(progress.total)}`,
        pct,
      }
    }
    case "submitting":
      return {
        title: "Creating job…",
        detail: progress.skippedUpload ? "All inputs ready on coordinator" : "Scheduling tasks",
        pct: 100,
      }
  }
}

const VIDEO_FPS_PRESETS = ["24", "30", "60", "120"] as const
const VIDEO_CRF_PRESETS = [
  { value: "0", label: "0 · Lossless" },
  { value: "12", label: "12 · Ultra" },
  { value: "18", label: "18 · High" },
  { value: "23", label: "23 · Compact" },
] as const

function parseVideoFps(raw: string): number | null {
  const trimmed = raw.trim()
  if (!/^\d+$/.test(trimmed)) return null
  const value = Number(trimmed)
  return Number.isInteger(value) && value >= 1 && value <= 240 ? value : null
}

function parseVideoCrf(raw: string): number | null {
  const trimmed = raw.trim()
  if (!/^\d+$/.test(trimmed)) return null
  const value = Number(trimmed)
  return Number.isInteger(value) && value >= 0 && value <= 51 ? value : null
}

function validateVideoOptions(encode: boolean, fpsRaw: string, crfRaw: string): string | null {
  if (!encode) return null
  if (parseVideoFps(fpsRaw) === null) {
    return "MP4 framerate must be a whole number between 1 and 240 fps."
  }
  if (parseVideoCrf(crfRaw) === null) {
    return "MP4 CRF quality must be a whole number between 0 (lossless) and 51."
  }
  return null
}

function ToggleRow({
  id,
  checked,
  disabled,
  onChange,
  title,
  description,
}: {
  id: string
  checked: boolean
  disabled?: boolean
  onChange: (next: boolean) => void
  title: string
  description: string
}) {
  return (
    <label
      htmlFor={id}
      className={cn(
        "flex cursor-pointer items-start gap-3 rounded-lg bg-muted/35 p-3 ring-1 ring-border/70 transition-colors hover:bg-muted/55",
        disabled && "cursor-not-allowed opacity-60",
      )}
    >
      <input
        id={id}
        type="checkbox"
        checked={checked}
        disabled={disabled}
        onChange={(event) => onChange(event.target.checked)}
        className="mt-0.5 size-4 rounded border-input accent-brand"
      />
      <div className="min-w-0">
        <p className="text-xs font-medium text-foreground">{title}</p>
        <p className="text-xs text-muted-foreground">{description}</p>
      </div>
    </label>
  )
}

function VideoEncodingSection({
  idPrefix,
  encode,
  onEncodeChange,
  fps,
  onFpsChange,
  crf,
  onCrfChange,
  disabled,
}: {
  idPrefix: string
  encode: boolean
  onEncodeChange: (next: boolean) => void
  fps: string
  onFpsChange: (next: string) => void
  crf: string
  onCrfChange: (next: string) => void
  disabled?: boolean
}) {
  const fpsValid = !encode || parseVideoFps(fps) !== null
  const crfValid = !encode || parseVideoCrf(crf) !== null

  return (
    <div className="flex flex-col gap-3">
      <ToggleRow
        id={`${idPrefix}-encode-video`}
        checked={encode}
        disabled={disabled}
        onChange={onEncodeChange}
        title="Encode MP4 video on completion"
        description="When all frames finish, the coordinator invokes ffmpeg to assemble output.mp4 (H.264 / faststart) while also keeping every rendered frame file."
      />

      {encode && (
        <div className="grid grid-cols-1 gap-4 border-l-2 border-brand/30 pl-3 sm:grid-cols-2">
          <div className="flex flex-col gap-1.5">
            <div className="flex items-center justify-between gap-2">
              <label htmlFor={`${idPrefix}-video-fps`} className="text-xs font-medium text-muted-foreground">
                Frame rate (FPS)
              </label>
              <span className="text-[11px] text-muted-foreground tabular">1–240</span>
            </div>
            <ToggleGroup
              variant="outline"
              size="sm"
              spacing={0}
              value={VIDEO_FPS_PRESETS.includes(fps.trim() as (typeof VIDEO_FPS_PRESETS)[number]) ? [fps.trim()] : []}
              disabled={disabled}
              onValueChange={(value: string[]) => {
                if (value[0]) onFpsChange(value[0])
              }}
              aria-label="MP4 framerate presets"
              className="w-fit"
            >
              {VIDEO_FPS_PRESETS.map((preset) => (
                <ToggleGroupItem key={preset} value={preset} className="px-2.5 tabular">
                  {preset}
                </ToggleGroupItem>
              ))}
            </ToggleGroup>
            <input
              id={`${idPrefix}-video-fps`}
              type="number"
              min={1}
              max={240}
              step={1}
              value={fps}
              disabled={disabled}
              aria-invalid={!fpsValid}
              onChange={(event) => onFpsChange(event.target.value)}
              className={cn(INPUT_CLASS, "tabular")}
            />
          </div>

          <div className="flex flex-col gap-1.5">
            <div className="flex items-center justify-between gap-2">
              <label htmlFor={`${idPrefix}-video-crf`} className="text-xs font-medium text-muted-foreground">
                MP4 quality (CRF)
              </label>
              <span className="text-[11px] text-muted-foreground tabular">0 lossless – 51</span>
            </div>
            <ToggleGroup
              variant="outline"
              size="sm"
              spacing={0}
              value={VIDEO_CRF_PRESETS.some((p) => p.value === crf.trim()) ? [crf.trim()] : []}
              disabled={disabled}
              onValueChange={(value: string[]) => {
                if (value[0]) onCrfChange(value[0])
              }}
              aria-label="MP4 CRF quality presets"
              className="flex flex-wrap"
            >
              {VIDEO_CRF_PRESETS.map((preset) => (
                <ToggleGroupItem key={preset.value} value={preset.value} className="px-2.5">
                  {preset.label}
                </ToggleGroupItem>
              ))}
            </ToggleGroup>
            <input
              id={`${idPrefix}-video-crf`}
              type="number"
              min={0}
              max={51}
              step={1}
              value={crf}
              disabled={disabled}
              aria-invalid={!crfValid}
              onChange={(event) => onCrfChange(event.target.value)}
              className={cn(INPUT_CLASS, "tabular")}
            />
          </div>
        </div>
      )}
    </div>
  )
}

function FileDropzone({
  title,
  hint,
  accept,
  files,
  busy,
  error,
  onAddFiles,
  onRemoveFile,
  onClearAll,
}: {
  title: string
  hint: string
  accept?: string
  files: readonly InputBlobCandidate[]
  busy: boolean
  error?: string | null
  onAddFiles: (added: InputBlobCandidate[]) => void
  onRemoveFile: (relPath: string) => void
  onClearAll: () => void
}) {
  const fileInputRef = useRef<HTMLInputElement>(null)
  const folderInputRef = useRef<HTMLInputElement>(null)
  const [dragging, setDragging] = useState(false)

  const totalBytes = files.reduce((sum, item) => sum + item.file.size, 0)

  const handleFileList = (list: FileList | null) => {
    if (!list || list.length === 0) return
    const added: InputBlobCandidate[] = []
    for (let i = 0; i < list.length; i += 1) {
      const f = list.item(i)
      if (f) added.push(fileToCandidate(f))
    }
    if (added.length > 0) onAddFiles(added)
  }

  const onDrop = (event: DragEvent<HTMLDivElement>) => {
    event.preventDefault()
    setDragging(false)
    if (busy) return
    handleFileList(event.dataTransfer.files)
  }

  return (
    <section className="flex flex-col gap-2.5 rounded-xl bg-card p-4 ring-1 ring-foreground/10 sm:p-5">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div>
          <h2 className="text-sm font-semibold tracking-tight">{title}</h2>
          <p className="text-xs text-muted-foreground">{hint}</p>
        </div>
        <div className="flex items-center gap-1.5">
          <Button
            type="button"
            variant="outline"
            size="xs"
            disabled={busy}
            onClick={() => fileInputRef.current?.click()}
          >
            <Plus data-icon="inline-start" />
            Add files
          </Button>
          <Button
            type="button"
            variant="outline"
            size="xs"
            disabled={busy}
            onClick={() => folderInputRef.current?.click()}
          >
            <FolderUp data-icon="inline-start" />
            Add folder
          </Button>
          {files.length > 0 && (
            <Button type="button" variant="ghost" size="xs" disabled={busy} onClick={onClearAll}>
              Clear
            </Button>
          )}
        </div>
      </div>

      <input
        ref={fileInputRef}
        type="file"
        multiple
        accept={accept}
        disabled={busy}
        className="sr-only"
        onChange={(event) => {
          handleFileList(event.target.files)
          event.target.value = ""
        }}
      />
      <input
        ref={folderInputRef}
        type="file"
        multiple
        disabled={busy}
        className="sr-only"
        {...DIRECTORY_INPUT_ATTRS}
        onChange={(event) => {
          handleFileList(event.target.files)
          event.target.value = ""
        }}
      />

      <div
        onDragOver={(event) => {
          event.preventDefault()
          if (!busy) setDragging(true)
        }}
        onDragLeave={() => setDragging(false)}
        onDrop={onDrop}
        onClick={() => {
          if (files.length === 0 && !busy) fileInputRef.current?.click()
        }}
        role={files.length === 0 ? "button" : undefined}
        tabIndex={files.length === 0 ? 0 : undefined}
        onKeyDown={(event) => {
          if (files.length === 0 && (event.key === "Enter" || event.key === " ")) {
            event.preventDefault()
            fileInputRef.current?.click()
          }
        }}
        className={cn(
          "rounded-xl border border-dashed transition-colors outline-none focus-visible:ring-3 focus-visible:ring-ring/50",
          files.length === 0 ? "cursor-pointer px-4 py-6 text-center" : "p-3",
          dragging
            ? "border-brand bg-brand/8"
            : error
              ? "border-destructive/60 bg-destructive/5"
              : "border-border bg-muted/25 hover:border-foreground/30",
        )}
      >
        {files.length === 0 ? (
          <div className="flex flex-col items-center justify-center gap-1.5">
            <div className="grid size-9 place-items-center rounded-xl bg-muted text-muted-foreground">
              <Upload aria-hidden className="size-4" />
            </div>
            <p className="text-sm font-medium">Drop files or a project folder here</p>
            <p className="text-xs text-muted-foreground">
              SHA-256 deduplicated — unchanged files are skipped automatically.
            </p>
          </div>
        ) : (
          <div className="flex flex-col gap-2">
            <div className="flex items-center justify-between px-1 text-[11px] text-muted-foreground tabular">
              <span>
                {files.length} {files.length === 1 ? "file" : "files"} staged
              </span>
              <span>{formatBytes(totalBytes)} total</span>
            </div>
            <ul className="max-h-44 divide-y divide-border/70 overflow-y-auto rounded-lg bg-background/70 ring-1 ring-border/70">
              {files.map((item) => {
                const invalid = !isSafeRelPath(item.relPath)
                return (
                  <li key={item.relPath} className="flex items-center gap-2.5 px-3 py-1.5 text-xs">
                    {item.relPath.endsWith(".py") ? (
                      <FileCode2 aria-hidden className="size-3.5 shrink-0 text-emerald-500" />
                    ) : (
                      <FileBox aria-hidden className="size-3.5 shrink-0 text-muted-foreground" />
                    )}
                    <span className={cn("min-w-0 flex-1 truncate font-mono", invalid && "text-destructive")}>
                      {item.relPath}
                    </span>
                    <span className="shrink-0 text-[11px] text-muted-foreground tabular">
                      {formatBytes(item.file.size)}
                    </span>
                    <Button
                      type="button"
                      variant="ghost"
                      size="icon-xs"
                      disabled={busy}
                      aria-label={`Remove ${item.relPath}`}
                      onClick={() => onRemoveFile(item.relPath)}
                    >
                      <X />
                    </Button>
                  </li>
                )
              })}
            </ul>
          </div>
        )}
      </div>

      {error && (
        <p role="alert" className="text-xs text-destructive">
          {error}
        </p>
      )}
    </section>
  )
}

function EnvEditor({
  rows,
  busy,
  onChange,
  emptyHint,
}: {
  rows: readonly EnvRow[]
  busy: boolean
  onChange: (next: EnvRow[]) => void
  emptyHint?: ReactNode
}) {
  const nextId = useRef(100)

  const addRow = () => {
    nextId.current += 1
    onChange([...rows, { id: nextId.current, key: "", value: "" }])
  }

  return (
    <div className="flex flex-col gap-2">
      <div className="flex items-center justify-between gap-2">
        <span className="text-xs font-medium text-muted-foreground">Environment variables</span>
        <Button type="button" variant="outline" size="xs" disabled={busy} onClick={addRow}>
          <Plus data-icon="inline-start" />
          Add variable
        </Button>
      </div>
      {rows.length === 0 ? (
        <p className="text-xs text-muted-foreground">
          {emptyHint ?? (
            <>
              No custom env vars. <code className="font-mono">OUT_DIR</code>, <code className="font-mono">WORK_DIR</code>,{" "}
              <code className="font-mono">TASK_INDEX</code>, and <code className="font-mono">TASK_COUNT</code> are always injected.
            </>
          )}
        </p>
      ) : (
        <div className="flex flex-col gap-2">
          {rows.map((row) => {
            const invalidKey = row.key.length > 0 && (row.key.includes("=") || row.key.includes("\0"))
            return (
              <div key={row.id} className="flex items-center gap-2">
                <input
                  type="text"
                  value={row.key}
                  disabled={busy}
                  placeholder="KEY"
                  aria-label="Environment variable key"
                  aria-invalid={invalidKey}
                  onChange={(event) =>
                    onChange(rows.map((r) => (r.id === row.id ? { ...r, key: event.target.value } : r)))
                  }
                  className={cn(INPUT_CLASS, "w-2/5 font-mono text-xs")}
                />
                <span aria-hidden className="text-xs text-muted-foreground">=</span>
                <input
                  type="text"
                  value={row.value}
                  disabled={busy}
                  placeholder="value"
                  aria-label="Environment variable value"
                  onChange={(event) =>
                    onChange(rows.map((r) => (r.id === row.id ? { ...r, value: event.target.value } : r)))
                  }
                  className={cn(INPUT_CLASS, "flex-1 font-mono text-xs")}
                />
                <Button
                  type="button"
                  variant="ghost"
                  size="icon-sm"
                  disabled={busy}
                  aria-label="Remove variable"
                  onClick={() => onChange(rows.filter((r) => r.id !== row.id))}
                >
                  <Trash2 />
                </Button>
              </div>
            )
          })}
        </div>
      )}
    </div>
  )
}

export function NewJobPage() {
  const dashboard = useDashboard()
  const { hosts, retryNow } = dashboard
  const navigate = useNavigate()
  const [searchParams] = useSearchParams()
  const abortRef = useRef<AbortController | null>(null)

  const initialEngine = (() => {
    const param = searchParams.get("tab") ?? searchParams.get("engine")
    if (param && WORKLOAD_TABS.some((t) => t.id === param)) return param as WorkloadEngine
    return "blender"
  })()

  const [engine, setEngine] = useState<WorkloadEngine>(initialEngine)
  const [name, setName] = useState(() =>
    initialEngine === "session"
      ? SESSION_PRESETS[0].jobName
      : initialEngine === "distributed"
        ? DISTRIBUTED_PRESETS[0].jobName
        : "",
  )
  const [autoName, setAutoName] = useState(() =>
    initialEngine === "session"
      ? SESSION_PRESETS[0].jobName
      : initialEngine === "distributed"
        ? DISTRIBUTED_PRESETS[0].jobName
        : "",
  )
  const [files, setFiles] = useState<InputBlobCandidate[]>([])

  // Blender state
  const [blendFile, setBlendFile] = useState("")
  const [pythonScript, setPythonScript] = useState("")
  const [scene, setScene] = useState("")
  const [blenderFrames, setBlenderFrames] = useState("1-250")
  const [blenderChunkInput, setBlenderChunkInput] = useState("10")
  const [format, setFormat] = useState<string>("PNG")
  const [device, setDevice] = useState<CyclesDevice>("auto")
  const [renderEngine, setRenderEngine] = useState<string>("DEFAULT")
  const [samplesInput, setSamplesInput] = useState("")
  const [resWidthInput, setResWidthInput] = useState("")
  const [resHeightInput, setResHeightInput] = useState("")
  const [encodeVideo, setEncodeVideo] = useState(false)
  const [blenderVideoFps, setBlenderVideoFps] = useState("24")
  const [blenderVideoCrf, setBlenderVideoCrf] = useState("18")

  // Command / Script state
  const [script, setScript] = useState(SCRIPT_PRESETS[0].script)
  const [commandTasksInput, setCommandTasksInput] = useState("1")
  const [commandEnv, setCommandEnv] = useState<EnvRow[]>([])
  const [commandMinVramGb, setCommandMinVramGb] = useState("")
  const [commandMinCuda, setCommandMinCuda] = useState("")
  const [commandWholeHost, setCommandWholeHost] = useState(false)

  // Container / AI state
  const [containerImage, setContainerImage] = useState(CONTAINER_PRESETS[0].image)
  const [containerCmd, setContainerCmd] = useState(CONTAINER_PRESETS[0].command)
  const [containerTasksInput, setContainerTasksInput] = useState("1")
  const [containerEnv, setContainerEnv] = useState<EnvRow[]>([])
  const [containerUseGpu, setContainerUseGpu] = useState(true)
  const [containerMinVramGb, setContainerMinVramGb] = useState("")
  const [containerMinCuda, setContainerMinCuda] = useState("")
  const [containerWholeHost, setContainerWholeHost] = useState(false)

  // Interactive Session state
  const [sessionRuntime, setSessionRuntime] = useState<SessionRuntime>(SESSION_PRESETS[0].runtime)
  const [sessionImage, setSessionImage] = useState(SESSION_PRESETS[0].image)
  const [sessionPortInput, setSessionPortInput] = useState(String(SESSION_PRESETS[0].port))
  const [sessionCmd, setSessionCmd] = useState(SESSION_PRESETS[0].command)
  const [sessionPersistWorkspace, setSessionPersistWorkspace] = useState(SESSION_PRESETS[0].persistWorkspace)
  const [sessionUseGpu, setSessionUseGpu] = useState(SESSION_PRESETS[0].useGpu)
  const [sessionMinVramGb, setSessionMinVramGb] = useState(SESSION_PRESETS[0].minVramGb)
  const [sessionMinCuda, setSessionMinCuda] = useState(SESSION_PRESETS[0].minCuda)
  const [sessionWholeHost, setSessionWholeHost] = useState(SESSION_PRESETS[0].wholeHost)
  const [sessionEnv, setSessionEnv] = useState<EnvRow[]>(SESSION_PRESETS[0].env)

  // Multi-Node Distributed Cluster state
  const [distImage, setDistImage] = useState(DISTRIBUTED_PRESETS[0].image)
  const [distCmd, setDistCmd] = useState(DISTRIBUTED_PRESETS[0].command)
  const [distNodesInput, setDistNodesInput] = useState(String(DISTRIBUTED_PRESETS[0].nodes))
  const [distMasterPortInput, setDistMasterPortInput] = useState(String(DISTRIBUTED_PRESETS[0].masterPort))
  const [distUseGpu, setDistUseGpu] = useState(DISTRIBUTED_PRESETS[0].useGpu)
  const [distMinVramGb, setDistMinVramGb] = useState(DISTRIBUTED_PRESETS[0].minVramGb)
  const [distMinCuda, setDistMinCuda] = useState(DISTRIBUTED_PRESETS[0].minCuda)
  const [distWholeHost, setDistWholeHost] = useState(DISTRIBUTED_PRESETS[0].wholeHost)
  const [distEnv, setDistEnv] = useState<EnvRow[]>(DISTRIBUTED_PRESETS[0].env)

  // Unreal Engine 5 state
  const [ueProjectFile, setUeProjectFile] = useState("")
  const [ueMap, setUeMap] = useState("/Game/Maps/MainLevel")
  const [ueSequence, setUeSequence] = useState("/Game/Cinematics/Shot01")
  const [ueConfig, setUeConfig] = useState("/Game/Cinematics/MRQ_HighQuality")
  const [ueVersion, setUeVersion] = useState("")
  const [ueFrames, setUeFrames] = useState("1-120")
  const [ueChunkInput, setUeChunkInput] = useState("10")
  const [ueEncodeVideo, setUeEncodeVideo] = useState(false)
  const [ueVideoFps, setUeVideoFps] = useState("24")
  const [ueVideoCrf, setUeVideoCrf] = useState("18")

  // Unity state
  const [unityProjectDir, setUnityProjectDir] = useState(".")
  const [unityExecuteMethod, setUnityExecuteMethod] = useState("BuildScript.PerformBuild")
  const [unityBuildTarget, setUnityBuildTarget] = useState("StandaloneLinux64")
  const [unityVersion, setUnityVersion] = useState("")
  const [unityExtraArgs, setUnityExtraArgs] = useState("")
  const [unityNoGraphics, setUnityNoGraphics] = useState(false)

  // Target host selection & submission state
  const [targetMode, setTargetMode] = useState<"any" | "specific">("any")
  const [selectedHosts, setSelectedHosts] = useState<HostId[]>([])
  const [touched, setTouched] = useState(false)
  const [uploadProgress, setUploadProgress] = useState<UploadProgress | null>(null)
  const [submitError, setSubmitError] = useState<string | null>(null)

  const block = coordinatorBlock(dashboard)

  const maybeAutoSetName = (suggested: string) => {
    if (name.trim() === "" || name === autoName) {
      setName(suggested)
      setAutoName(suggested)
    }
  }

  const handleAddFiles = (added: InputBlobCandidate[]) => {
    setSubmitError(null)
    const next = mergeCandidates(files, added)
    setFiles(next)

    const blendCandidates = next.filter((f) => f.relPath.toLowerCase().endsWith(".blend"))
    if (blendCandidates.length > 0 && (!blendFile || !blendCandidates.some((c) => c.relPath === blendFile))) {
      setBlendFile(blendCandidates[0].relPath)
      if (engine === "blender") maybeAutoSetName(blendCandidates[0].relPath.split("/").pop() || blendCandidates[0].relPath)
    }

    const uproject = next.find((f) => f.relPath.toLowerCase().endsWith(".uproject"))
    if (uproject && !ueProjectFile.trim()) {
      setUeProjectFile(uproject.relPath)
      if (engine === "unreal") maybeAutoSetName(uproject.relPath.split("/").pop() || uproject.relPath)
    }

    if (engine !== "blender" && added.length > 0 && name.trim() === "") {
      maybeAutoSetName(added[0].relPath.split("/").pop() || added[0].relPath)
    }
  }

  const handleRemoveFile = (relPath: string) => {
    const next = files.filter((f) => f.relPath !== relPath)
    setFiles(next)
    if (blendFile === relPath) {
      const fallback = next.find((f) => f.relPath.toLowerCase().endsWith(".blend"))
      setBlendFile(fallback?.relPath ?? "")
    }
    if (pythonScript === relPath) {
      setPythonScript("")
    }
  }

  const handleClearFiles = () => {
    setFiles([])
    setBlendFile("")
    setPythonScript("")
  }

  const applyScriptPreset = (preset: ScriptPreset) => {
    setScript(preset.script)
    setCommandTasksInput(String(preset.tasks))
    setCommandMinVramGb(preset.minVramGb)
    setCommandMinCuda(preset.minCuda)
    setCommandWholeHost(preset.wholeHost)
    setCommandEnv(preset.env)
    setName(preset.jobName)
    setAutoName(preset.jobName)
    setSubmitError(null)
  }

  const applyContainerPreset = (preset: ContainerPreset) => {
    setContainerImage(preset.image)
    setContainerCmd(preset.command)
    setContainerTasksInput(String(preset.tasks))
    setContainerUseGpu(preset.useGpu)
    setContainerMinVramGb(preset.minVramGb)
    setContainerMinCuda(preset.minCuda)
    setContainerWholeHost(preset.wholeHost)
    setContainerEnv(preset.env)
    setName(preset.jobName)
    setAutoName(preset.jobName)
    setSubmitError(null)
  }

  const applySessionPreset = (preset: SessionPreset) => {
    setSessionRuntime(preset.runtime)
    setSessionImage(preset.image)
    setSessionPortInput(String(preset.port))
    setSessionCmd(preset.command)
    setSessionPersistWorkspace(preset.persistWorkspace)
    setSessionUseGpu(preset.useGpu)
    setSessionMinVramGb(preset.minVramGb)
    setSessionMinCuda(preset.minCuda)
    setSessionWholeHost(preset.wholeHost)
    setSessionEnv(preset.env)
    setName(preset.jobName)
    setAutoName(preset.jobName)
    setSubmitError(null)
  }

  const applyDistributedPreset = (preset: DistributedPreset) => {
    setDistImage(preset.image)
    setDistCmd(preset.command)
    setDistNodesInput(String(preset.nodes))
    setDistMasterPortInput(String(preset.masterPort))
    setDistUseGpu(preset.useGpu)
    setDistMinVramGb(preset.minVramGb)
    setDistMinCuda(preset.minCuda)
    setDistWholeHost(preset.wholeHost)
    setDistEnv(preset.env)
    setName(preset.jobName)
    setAutoName(preset.jobName)
    setSubmitError(null)
  }

  const blendFiles = useMemo(
    () => files.filter((f) => f.relPath.toLowerCase().endsWith(".blend")),
    [files],
  )
  const pyFiles = useMemo(
    () => files.filter((f) => f.relPath.toLowerCase().endsWith(".py")),
    [files],
  )

  // Parse scheduling constraints for live Matching Hosts preview
  const activeVramGb =
    engine === "command"
      ? commandMinVramGb
      : engine === "container"
        ? containerMinVramGb
        : engine === "session"
          ? sessionMinVramGb
          : engine === "distributed"
            ? distMinVramGb
            : ""
  const activeCuda =
    engine === "command"
      ? commandMinCuda
      : engine === "container"
        ? containerMinCuda
        : engine === "session"
          ? sessionMinCuda
          : engine === "distributed"
            ? distMinCuda
            : ""
  const parsedVramGb = activeVramGb.trim() === "" ? 0 : Number(activeVramGb)
  const vramValid = activeVramGb.trim() === "" || (Number.isFinite(parsedVramGb) && parsedVramGb >= 0)
  const minVramBytes = vramValid && parsedVramGb > 0 ? Math.round(parsedVramGb * GiB) : 0
  const cudaValid = activeCuda.trim() === "" || parseCudaVersion(activeCuda) !== null

  const matchQuery = useMemo<HostMatchQuery>(() => {
    switch (engine) {
      case "blender":
        return { engine: "blender" }
      case "command":
        return {
          engine: "command",
          minVramBytes,
          minCuda: cudaValid && commandMinCuda.trim() ? commandMinCuda.trim() : null,
          wholeHost: commandWholeHost,
        }
      case "container":
        return {
          engine: "container",
          useGpu: containerUseGpu,
          minVramBytes,
          minCuda: cudaValid && containerMinCuda.trim() ? containerMinCuda.trim() : null,
          wholeHost: containerWholeHost,
        }
      case "session":
        return {
          engine: "session",
          useGpu: sessionUseGpu,
          minVramBytes,
          minCuda: cudaValid && sessionMinCuda.trim() ? sessionMinCuda.trim() : null,
          wholeHost: sessionWholeHost,
        }
      case "distributed":
        return {
          engine: "distributed",
          useGpu: distUseGpu,
          minVramBytes,
          minCuda: cudaValid && distMinCuda.trim() ? distMinCuda.trim() : null,
          wholeHost: distWholeHost,
        }
      case "unreal":
        return { engine: "unreal", engineVersion: ueVersion.trim() || null }
      case "unity":
        return { engine: "unity", engineVersion: unityVersion.trim() || null }
    }
  }, [
    engine,
    minVramBytes,
    cudaValid,
    commandMinCuda,
    commandWholeHost,
    containerUseGpu,
    containerMinCuda,
    containerWholeHost,
    sessionUseGpu,
    sessionMinCuda,
    sessionWholeHost,
    distUseGpu,
    distMinCuda,
    distWholeHost,
    ueVersion,
    unityVersion,
  ])

  const { onlineCount, matchingHosts, readyMatchingCount } = useMemo(() => {
    if (!hosts) return { onlineCount: 0, matchingHosts: [], readyMatchingCount: 0 }
    const order = { idle: 0, busy: 1, paused: 2, offline: 3 }
    const online = [...hosts.values()]
      .map((entry) => entry.host)
      .filter((host) => host.status !== "offline")
    const matching = online
      .filter((host) => hostMatchesWorkload(host, matchQuery))
      .sort((a, b) => order[a.status] - order[b.status] || a.spec.hostname.localeCompare(b.spec.hostname))
    const ready = matching.filter((host) => host.status !== "paused").length
    return { onlineCount: online.length, matchingHosts: matching, readyMatchingCount: ready }
  }, [hosts, matchQuery])

  // Validation per engine
  const parsedBlenderFrames = useMemo(() => parseFrames(blenderFrames), [blenderFrames])
  const blenderChunk = Number(blenderChunkInput)
  const blenderChunkValid = /^\d+$/.test(blenderChunkInput.trim()) && Number.isInteger(blenderChunk) && blenderChunk >= 1

  const parsedUeFrames = useMemo(() => parseFrames(ueFrames), [ueFrames])
  const ueChunk = Number(ueChunkInput)
  const ueChunkValid = /^\d+$/.test(ueChunkInput.trim()) && Number.isInteger(ueChunk) && ueChunk >= 1

  const commandTasks = Number(commandTasksInput)
  const commandTasksValid =
    /^\d+$/.test(commandTasksInput.trim()) && Number.isInteger(commandTasks) && commandTasks >= 1 && commandTasks <= 1000

  const containerTasks = Number(containerTasksInput)
  const containerTasksValid =
    /^\d+$/.test(containerTasksInput.trim()) && Number.isInteger(containerTasks) && containerTasks >= 1 && containerTasks <= 1000

  const sessionPort = Number(sessionPortInput)
  const sessionPortValid =
    /^\d+$/.test(sessionPortInput.trim()) && Number.isInteger(sessionPort) && sessionPort >= 1 && sessionPort <= 65535

  const distNodes = Number(distNodesInput)
  const distNodesValid =
    /^\d+$/.test(distNodesInput.trim()) && Number.isInteger(distNodes) && distNodes >= 1 && distNodes <= 64

  const distMasterPort = Number(distMasterPortInput)
  const distMasterPortValid =
    /^\d+$/.test(distMasterPortInput.trim()) &&
    Number.isInteger(distMasterPort) &&
    distMasterPort >= 1 &&
    distMasterPort <= 65535

  const samplesVal = samplesInput.trim() === "" ? null : Number(samplesInput)
  const samplesValid =
    samplesInput.trim() === "" || (/^\d+$/.test(samplesInput.trim()) && Number.isInteger(samplesVal) && (samplesVal ?? 0) >= 1)

  const resBothEmpty = resWidthInput.trim() === "" && resHeightInput.trim() === ""
  const resW = Number(resWidthInput)
  const resH = Number(resHeightInput)
  const resolutionValid =
    resBothEmpty ||
    (/^\d+$/.test(resWidthInput.trim()) &&
      /^\d+$/.test(resHeightInput.trim()) &&
      resW >= 1 &&
      resH >= 1)

  const blenderVideoError = validateVideoOptions(encodeVideo, blenderVideoFps, blenderVideoCrf)
  const ueVideoError = validateVideoOptions(ueEncodeVideo, ueVideoFps, ueVideoCrf)

  const unsafeFile = files.find((f) => !isSafeRelPath(f.relPath))
  const nameError = name.trim().length === 0 ? "Enter a job name." : null

  const activeEnvRows =
    engine === "command"
      ? commandEnv
      : engine === "container"
        ? containerEnv
        : engine === "session"
          ? sessionEnv
          : engine === "distributed"
            ? distEnv
            : []
  const envError = activeEnvRows.some((r) => (r.key.trim().length === 0 && r.value.length > 0) || r.key.includes("=") || r.key.includes("\0"))
    ? "Environment variable keys must be non-empty and cannot contain '='."
    : null

  const filesError = unsafeFile
    ? `Unsafe file path: ${unsafeFile.relPath}`
    : engine === "blender" && blendFiles.length === 0
      ? "Add at least one .blend file to render."
      : null

  let engineError: string | null = null
  if (engine === "blender") {
    if (!parsedBlenderFrames.ok) engineError = parsedBlenderFrames.error
    else if (!blenderChunkValid) engineError = "Chunk size must be a whole number of at least 1."
    else if (!samplesValid) engineError = "Samples override must be a positive whole number."
    else if (!resolutionValid) engineError = "Enter both width and height as positive integers, or leave both blank."
    else if (!blendFile) engineError = "Select a .blend file."
    else if (blenderVideoError) engineError = blenderVideoError
  } else if (engine === "command") {
    if (!script.trim()) engineError = "Enter a shell script to execute."
    else if (!commandTasksValid) engineError = "Tasks must be a whole number between 1 and 1000."
    else if (!vramValid) engineError = "Min VRAM must be 0 or greater."
    else if (!cudaValid) engineError = "Min CUDA must look like 12.0 or 12.6."
    else if (envError) engineError = envError
  } else if (engine === "container") {
    if (!containerImage.trim() || /\s/.test(containerImage.trim())) {
      engineError = "Enter a valid Docker image name (no spaces)."
    } else if (!containerTasksValid) engineError = "Tasks must be a whole number between 1 and 1000."
    else if (!vramValid) engineError = "Min VRAM must be 0 or greater."
    else if (!cudaValid) engineError = "Min CUDA must look like 12.0 or 12.6."
    else if (envError) engineError = envError
  } else if (engine === "session") {
    if (!sessionImage.trim() || /\s/.test(sessionImage.trim())) {
      engineError = "Enter a valid Docker image name (no spaces)."
    } else if (!sessionPortValid) {
      engineError = "Container port must be a whole number between 1 and 65535."
    } else if (!vramValid) engineError = "Min VRAM must be 0 or greater."
    else if (!cudaValid) engineError = "Min CUDA must look like 12.0 or 12.6."
    else if (envError) engineError = envError
  } else if (engine === "distributed") {
    if (!distImage.trim() || /\s/.test(distImage.trim())) {
      engineError = "Enter a valid Docker image name (no spaces)."
    } else if (!distNodesValid) {
      engineError = "Node count must be a whole number between 1 and 64."
    } else if (!distMasterPortValid) {
      engineError = "Master port must be a whole number between 1 and 65535."
    } else if (!vramValid) engineError = "Min VRAM must be 0 or greater."
    else if (!cudaValid) engineError = "Min CUDA must look like 12.0 or 12.6."
    else if (envError) engineError = envError
  } else if (engine === "unreal") {
    if (!ueProjectFile.trim()) engineError = "Enter the .uproject path."
    else if (!ueMap.trim()) engineError = "Enter a Map path (e.g. /Game/Maps/MainLevel)."
    else if (!ueSequence.trim()) engineError = "Enter a Level Sequence path."
    else if (!ueConfig.trim()) engineError = "Enter a MoviePipelineConfig path."
    else if (!parsedUeFrames.ok) engineError = parsedUeFrames.error
    else if (!ueChunkValid) engineError = "Chunk size must be a whole number of at least 1."
    else if (ueVideoError) engineError = ueVideoError
  } else if (engine === "unity") {
    const dir = unityProjectDir.trim()
    if (!dir || (dir !== "." && !isSafeRelPath(dir))) {
      engineError = "Project dir must be '.' or a safe relative path."
    } else if (!unityExecuteMethod.trim()) {
      engineError = "Enter an -executeMethod (e.g. BuildScript.PerformBuild)."
    }
  }

  const effectiveSelectedHosts = useMemo(
    () => selectedHosts.filter((id) => matchingHosts.some((h) => h.id === id)),
    [selectedHosts, matchingHosts],
  )
  const hostsError =
    targetMode === "specific" && effectiveSelectedHosts.length === 0
      ? "Select at least one matching host, or switch to Any host."
      : targetMode === "specific" && engine === "distributed" && distNodesValid && effectiveSelectedHosts.length < distNodes
        ? `Select at least ${distNodes} matching hosts for a ${distNodes}-node cluster, or switch to Any matching host.`
        : null

  const busy = uploadProgress !== null
  const canSubmit = !nameError && !filesError && !engineError && !hostsError && !busy

  const summaryTaskCount = useMemo(() => {
    switch (engine) {
      case "blender":
        return parsedBlenderFrames.ok && blenderChunkValid
          ? chunkFrames(parsedBlenderFrames.frames, blenderChunk).length
          : null
      case "command":
        return commandTasksValid ? commandTasks : null
      case "container":
        return containerTasksValid ? containerTasks : null
      case "session":
        return 1
      case "distributed":
        return distNodesValid ? distNodes : null
      case "unreal":
        return parsedUeFrames.ok && ueChunkValid
          ? chunkFrames(parsedUeFrames.frames, ueChunk).length
          : null
      case "unity":
        return 1
    }
  }, [
    engine,
    parsedBlenderFrames,
    blenderChunkValid,
    blenderChunk,
    commandTasksValid,
    commandTasks,
    containerTasksValid,
    containerTasks,
    distNodesValid,
    distNodes,
    parsedUeFrames,
    ueChunkValid,
    ueChunk,
  ])

  const buildSpec = (): JobSpec => {
    const toEnvVars = (rows: readonly EnvRow[]): EnvVar[] =>
      rows
        .filter((r) => r.key.trim().length > 0)
        .map((r) => ({ key: r.key.trim(), value: r.value }))

    switch (engine) {
      case "blender":
        return {
          engine: "blender",
          blend_file: blendFile,
          scene: scene.trim() || null,
          frames: blenderFrames.trim(),
          chunk_size: blenderChunk,
          format,
          device,
          render_engine: renderEngine === "DEFAULT" ? null : renderEngine,
          samples: samplesVal,
          resolution: resBothEmpty ? null : [resW, resH],
          python_script: pythonScript || null,
          encode_video: encodeVideo,
          video_fps: encodeVideo ? parseVideoFps(blenderVideoFps) : null,
          video_crf: encodeVideo ? parseVideoCrf(blenderVideoCrf) : null,
        }
      case "command":
        return {
          engine: "command",
          script,
          env: toEnvVars(commandEnv),
          tasks: commandTasks,
          min_vram_bytes: minVramBytes,
          min_cuda: commandMinCuda.trim() || null,
          whole_host: commandWholeHost,
        }
      case "container":
        return {
          engine: "container",
          image: containerImage.trim(),
          command: parseShellArgs(containerCmd),
          env: toEnvVars(containerEnv),
          tasks: containerTasks,
          use_gpu: containerUseGpu,
          min_vram_bytes: minVramBytes,
          min_cuda: containerMinCuda.trim() || null,
          whole_host: containerWholeHost,
        }
      case "session":
        return {
          engine: "session",
          runtime: sessionRuntime,
          image: sessionImage.trim(),
          command: parseShellArgs(sessionCmd),
          env: toEnvVars(sessionEnv),
          port: sessionPort,
          persist_workspace: sessionPersistWorkspace,
          use_gpu: sessionUseGpu,
          min_vram_bytes: minVramBytes,
          min_cuda: sessionMinCuda.trim() || null,
          whole_host: sessionWholeHost,
        }
      case "distributed":
        return {
          engine: "distributed",
          image: distImage.trim(),
          command: parseShellArgs(distCmd),
          env: toEnvVars(distEnv),
          nodes: distNodes,
          master_port: distMasterPort,
          use_gpu: distUseGpu,
          min_vram_bytes: minVramBytes,
          min_cuda: distMinCuda.trim() || null,
          whole_host: distWholeHost,
        }
      case "unreal":
        return {
          engine: "unreal",
          project_file: ueProjectFile.trim(),
          map: ueMap.trim(),
          sequence: ueSequence.trim(),
          config: ueConfig.trim(),
          engine_version: ueVersion.trim() || null,
          frames: ueFrames.trim(),
          chunk_size: ueChunk,
          encode_video: ueEncodeVideo,
          video_fps: ueEncodeVideo ? parseVideoFps(ueVideoFps) : null,
          video_crf: ueEncodeVideo ? parseVideoCrf(ueVideoCrf) : null,
        }
      case "unity":
        return {
          engine: "unity",
          project_dir: unityProjectDir.trim() || ".",
          execute_method: unityExecuteMethod.trim(),
          build_target: unityBuildTarget.trim() || null,
          engine_version: unityVersion.trim() || null,
          extra_args: parseShellArgs(unityExtraArgs),
          no_graphics: unityNoGraphics,
        }
    }
  }

  const toggleHost = (id: HostId) => {
    setSelectedHosts((current) =>
      current.includes(id) ? current.filter((item) => item !== id) : [...current, id],
    )
  }

  const cancelUpload = () => {
    abortRef.current?.abort()
    abortRef.current = null
    setUploadProgress(null)
  }

  const onSubmit = async (event: FormEvent) => {
    event.preventDefault()
    setTouched(true)
    setSubmitError(null)
    if (!canSubmit) return

    const controller = new AbortController()
    abortRef.current = controller
    try {
      const { job } = await submitJob(
        {
          name: name.trim(),
          spec: buildSpec(),
          files,
          targetHosts: targetMode === "specific" ? effectiveSelectedHosts : [],
        },
        {
          signal: controller.signal,
          onProgress: (progress) => setUploadProgress(progress),
        },
      )
      abortRef.current = null
      navigate(`/jobs/${job.id}`)
    } catch (error: unknown) {
      abortRef.current = null
      setUploadProgress(null)
      if (error instanceof DOMException && error.name === "AbortError") return
      if (error instanceof JobSubmitError) {
        setSubmitError(error.reason)
      } else {
        setSubmitError(error instanceof Error ? error.message : String(error))
      }
    }
  }

  if (block) return <CoordinatorError block={block} onRetry={retryNow} />

  const stageInfo = uploadProgress ? progressLabel(uploadProgress) : null
  const parsedContainerArgs = parseShellArgs(containerCmd)
  const parsedSessionArgs = parseShellArgs(sessionCmd)
  const parsedDistArgs = parseShellArgs(distCmd)
  const distInsufficientHosts =
    engine === "distributed" && distNodesValid && readyMatchingCount < distNodes

  return (
    <div className="flex flex-col gap-6">
      <div className="flex flex-col gap-2">
        <Link
          to="/jobs"
          className="inline-flex w-fit items-center gap-1.5 text-sm text-muted-foreground transition-colors hover:text-foreground"
        >
          <ArrowLeft aria-hidden className="size-4" />
          Jobs
        </Link>
        <div className="flex flex-wrap items-end justify-between gap-3">
          <div>
            <h1 className="text-2xl font-semibold tracking-tight">Compute &amp; Render Studio</h1>
            <p className="text-sm text-muted-foreground">
              Dispatch Blender renders, scripts, AI containers, interactive GPU sessions, multi-node clusters, UE5 MRQ, or Unity builds across the farm.
            </p>
          </div>
          <Link
            to="/connectors"
            className="text-xs font-medium text-muted-foreground underline-offset-4 hover:text-foreground hover:underline"
          >
            Submit from Blender, Unity, or UE5 directly →
          </Link>
        </div>
      </div>

      {/* Workload selector tabs */}
      <div
        role="tablist"
        aria-label="Workload type"
        className="grid grid-cols-2 gap-2 sm:grid-cols-3 lg:grid-cols-4 xl:grid-cols-7"
      >
        {WORKLOAD_TABS.map((tab) => {
          const active = engine === tab.id
          return (
            <button
              key={tab.id}
              type="button"
              role="tab"
              aria-selected={active}
              disabled={busy}
              onClick={() => {
                setEngine(tab.id)
                setTouched(false)
                setSubmitError(null)
              }}
              className={cn(
                "flex items-start gap-2.5 rounded-xl p-3 text-left ring-1 transition-all outline-none focus-visible:ring-3 focus-visible:ring-ring/50",
                active
                  ? "bg-card text-foreground shadow-xs ring-brand/60"
                  : "bg-card/50 text-muted-foreground ring-foreground/10 hover:bg-card hover:text-foreground",
              )}
            >
              <span
                className={cn(
                  "mt-0.5 grid size-7 shrink-0 place-items-center rounded-lg",
                  active ? "bg-brand/15 text-brand" : "bg-muted text-muted-foreground",
                )}
              >
                <WorkloadIcon engine={tab.id} className="size-4" />
              </span>
              <span className="min-w-0">
                <span className="block truncate text-xs font-semibold">{tab.label}</span>
                <span className="block truncate text-[11px] text-muted-foreground">{tab.subtitle}</span>
              </span>
            </button>
          )
        })}
      </div>

      <form onSubmit={onSubmit} noValidate className="grid grid-cols-1 gap-6 lg:grid-cols-3">
        <div className="flex flex-col gap-5 lg:col-span-2">
          {/* Job name (shared) */}
          <section className="flex flex-col gap-3 rounded-xl bg-card p-4 ring-1 ring-foreground/10 sm:p-5">
            <div className="flex flex-col gap-1.5">
              <label htmlFor="job-name" className="text-xs font-medium text-muted-foreground">
                Job name
              </label>
              <input
                id="job-name"
                type="text"
                value={name}
                disabled={busy}
                placeholder={
                  engine === "blender"
                    ? "kitchen_interior.blend"
                    : engine === "command"
                      ? "Distributed Python Shards"
                      : engine === "container"
                        ? "PyTorch CUDA Batch"
                        : engine === "session"
                          ? "JupyterLab PyTorch GPU"
                          : engine === "distributed"
                            ? "PyTorch DDP Training"
                            : engine === "unreal"
                              ? "Shot01 MRQ Render"
                              : "Unity StandaloneLinux64 Build"
                }
                aria-invalid={touched && Boolean(nameError)}
                onChange={(event) => setName(event.target.value)}
                className={INPUT_CLASS}
              />
              {touched && nameError && (
                <p role="alert" className="text-xs text-destructive">
                  {nameError}
                </p>
              )}
            </div>
          </section>

          {/* TAB 1: BLENDER */}
          {engine === "blender" && (
            <>
              <FileDropzone
                title="Scene & asset files"
                hint="Upload a .blend file (or an entire project folder with textures and an optional .py pre-script)."
                accept=".blend,.py,.png,.jpg,.jpeg,.exr,.hdr,.tx"
                files={files}
                busy={busy}
                error={touched ? filesError : null}
                onAddFiles={handleAddFiles}
                onRemoveFile={handleRemoveFile}
                onClearAll={handleClearFiles}
              />

              <section className="flex flex-col gap-4 rounded-xl bg-card p-4 ring-1 ring-foreground/10 sm:p-5">
                <h2 className="text-sm font-semibold tracking-tight">Blender render settings</h2>

                <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
                  {blendFiles.length > 0 && (
                    <div className="flex flex-col gap-1.5">
                      <label htmlFor="blend-entry" className="text-xs font-medium text-muted-foreground">
                        Entry .blend file
                      </label>
                      <select
                        id="blend-entry"
                        value={blendFile}
                        disabled={busy}
                        onChange={(event) => setBlendFile(event.target.value)}
                        className={INPUT_CLASS}
                      >
                        {blendFiles.map((f) => (
                          <option key={f.relPath} value={f.relPath}>
                            {f.relPath}
                          </option>
                        ))}
                      </select>
                    </div>
                  )}

                  <div className="flex flex-col gap-1.5">
                    <label htmlFor="blend-py" className="text-xs font-medium text-muted-foreground">
                      Pre-render Python script <span className="font-normal">(optional)</span>
                    </label>
                    <select
                      id="blend-py"
                      value={pythonScript}
                      disabled={busy || pyFiles.length === 0}
                      onChange={(event) => setPythonScript(event.target.value)}
                      className={INPUT_CLASS}
                    >
                      <option value="">{pyFiles.length === 0 ? "Upload a .py file to enable" : "None"}</option>
                      {pyFiles.map((f) => (
                        <option key={f.relPath} value={f.relPath}>
                          {f.relPath}
                        </option>
                      ))}
                    </select>
                  </div>

                  <div className="flex flex-col gap-1.5">
                    <label htmlFor="job-scene" className="text-xs font-medium text-muted-foreground">
                      Scene <span className="font-normal">(optional)</span>
                    </label>
                    <input
                      id="job-scene"
                      type="text"
                      value={scene}
                      disabled={busy}
                      placeholder="Active scene"
                      onChange={(event) => setScene(event.target.value)}
                      className={INPUT_CLASS}
                    />
                  </div>

                  <div className="flex flex-col gap-1.5">
                    <label htmlFor="job-frames" className="text-xs font-medium text-muted-foreground">
                      Frames
                    </label>
                    <input
                      id="job-frames"
                      type="text"
                      value={blenderFrames}
                      disabled={busy}
                      placeholder="1-250 or 1,5-10,20"
                      aria-invalid={!parsedBlenderFrames.ok}
                      onChange={(event) => setBlenderFrames(event.target.value)}
                      className={cn(INPUT_CLASS, "font-mono")}
                    />
                    {!parsedBlenderFrames.ok ? (
                      <p role="alert" className="text-xs text-destructive">
                        {parsedBlenderFrames.error}
                      </p>
                    ) : (
                      <p className="text-xs text-muted-foreground tabular">
                        {parsedBlenderFrames.count} {parsedBlenderFrames.count === 1 ? "frame" : "frames"}
                        {summaryTaskCount !== null
                          ? ` · ${summaryTaskCount} ${summaryTaskCount === 1 ? "task" : "tasks"}`
                          : ""}
                      </p>
                    )}
                  </div>

                  <div className="flex flex-col gap-1.5">
                    <label htmlFor="job-chunk-size" className="text-xs font-medium text-muted-foreground">
                      Chunk size <span className="font-normal">(frames per task)</span>
                    </label>
                    <input
                      id="job-chunk-size"
                      type="number"
                      min={1}
                      step={1}
                      value={blenderChunkInput}
                      disabled={busy}
                      aria-invalid={!blenderChunkValid}
                      onChange={(event) => setBlenderChunkInput(event.target.value)}
                      className={cn(INPUT_CLASS, "tabular")}
                    />
                  </div>

                  <div className="flex flex-col gap-1.5">
                    <label htmlFor="job-samples" className="text-xs font-medium text-muted-foreground">
                      Samples override <span className="font-normal">(optional)</span>
                    </label>
                    <input
                      id="job-samples"
                      type="number"
                      min={1}
                      step={1}
                      value={samplesInput}
                      disabled={busy}
                      placeholder="Use file default"
                      aria-invalid={!samplesValid}
                      onChange={(event) => setSamplesInput(event.target.value)}
                      className={cn(INPUT_CLASS, "tabular")}
                    />
                  </div>
                </div>

                <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
                  <div className="flex flex-col gap-1.5">
                    <span className="text-xs font-medium text-muted-foreground">Resolution override (px)</span>
                    <div className="flex items-center gap-2">
                      <input
                        type="number"
                        min={1}
                        step={1}
                        value={resWidthInput}
                        disabled={busy}
                        placeholder="Width (e.g. 1920)"
                        aria-label="Resolution width"
                        aria-invalid={!resolutionValid}
                        onChange={(event) => setResWidthInput(event.target.value)}
                        className={cn(INPUT_CLASS, "tabular")}
                      />
                      <span aria-hidden className="text-xs text-muted-foreground">×</span>
                      <input
                        type="number"
                        min={1}
                        step={1}
                        value={resHeightInput}
                        disabled={busy}
                        placeholder="Height (e.g. 1080)"
                        aria-label="Resolution height"
                        aria-invalid={!resolutionValid}
                        onChange={(event) => setResHeightInput(event.target.value)}
                        className={cn(INPUT_CLASS, "tabular")}
                      />
                    </div>
                  </div>

                  <div className="flex flex-col gap-1.5">
                    <span className="text-xs font-medium text-muted-foreground">Render engine override</span>
                    <ToggleGroup
                      variant="outline"
                      size="sm"
                      spacing={0}
                      value={[renderEngine]}
                      disabled={busy}
                      onValueChange={(value: string[]) => {
                        if (value[0]) setRenderEngine(value[0])
                      }}
                      aria-label="Render engine override"
                      className="w-fit"
                    >
                      {RENDER_ENGINES.map((option) => (
                        <ToggleGroupItem key={option.id} value={option.id} className="px-3">
                          {option.label}
                        </ToggleGroupItem>
                      ))}
                    </ToggleGroup>
                  </div>
                </div>

                <div className="flex flex-col gap-1.5">
                  <span className="text-xs font-medium text-muted-foreground">Output format</span>
                  <ToggleGroup
                    variant="outline"
                    size="sm"
                    spacing={0}
                    value={[format]}
                    disabled={busy}
                    onValueChange={(value: string[]) => {
                      if (value[0]) setFormat(value[0])
                    }}
                    aria-label="Output format"
                    className="w-fit"
                  >
                    {FORMATS.map((option) => (
                      <ToggleGroupItem key={option.id} value={option.id} className="px-3">
                        {option.label}
                      </ToggleGroupItem>
                    ))}
                  </ToggleGroup>
                </div>

                <div className="flex flex-col gap-1.5">
                  <span className="text-xs font-medium text-muted-foreground">Cycles device</span>
                  <ToggleGroup
                    variant="outline"
                    size="sm"
                    spacing={0}
                    value={[device]}
                    disabled={busy}
                    onValueChange={(value: string[]) => {
                      const next = DEVICES.find((d) => d.id === value[0])
                      if (next) setDevice(next.id)
                    }}
                    aria-label="Cycles device"
                    className="flex flex-wrap"
                  >
                    {DEVICES.map((option) => (
                      <ToggleGroupItem key={option.id} value={option.id} className="px-3">
                        {option.label}
                      </ToggleGroupItem>
                    ))}
                  </ToggleGroup>
                </div>

                <VideoEncodingSection
                  idPrefix="blender"
                  encode={encodeVideo}
                  onEncodeChange={setEncodeVideo}
                  fps={blenderVideoFps}
                  onFpsChange={setBlenderVideoFps}
                  crf={blenderVideoCrf}
                  onCrfChange={setBlenderVideoCrf}
                  disabled={busy}
                />
              </section>
            </>
          )}

          {/* TAB 2: SCRIPT / DISTRIBUTED */}
          {engine === "command" && (
            <>
              <section className="flex flex-col gap-3 rounded-xl bg-card p-4 ring-1 ring-foreground/10 sm:p-5">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <h2 className="text-sm font-semibold tracking-tight">Quick presets</h2>
                  <span className="inline-flex items-center gap-1 text-[11px] text-muted-foreground">
                    <Sparkles aria-hidden className="size-3" /> One-click templates
                  </span>
                </div>
                <div className="flex flex-wrap gap-2">
                  {SCRIPT_PRESETS.map((preset) => (
                    <Button
                      key={preset.id}
                      type="button"
                      variant="outline"
                      size="sm"
                      disabled={busy}
                      onClick={() => applyScriptPreset(preset)}
                    >
                      {preset.label}
                    </Button>
                  ))}
                </div>
              </section>

              <FileDropzone
                title="Input files (optional)"
                hint="Stage scripts, datasets, or media files into $WORK_DIR. Leave empty to run standalone commands."
                files={files}
                busy={busy}
                error={touched ? filesError : null}
                onAddFiles={handleAddFiles}
                onRemoveFile={handleRemoveFile}
                onClearAll={handleClearFiles}
              />

              <section className="flex flex-col gap-4 rounded-xl bg-card p-4 ring-1 ring-foreground/10 sm:p-5">
                <div className="flex flex-col gap-1.5">
                  <div className="flex items-baseline justify-between gap-2">
                    <label htmlFor="command-script" className="text-sm font-semibold tracking-tight">
                      Shell script (<code className="font-mono text-xs">sh -c</code>)
                    </label>
                    <span className="text-[11px] text-muted-foreground">
                      Emit <code className="font-mono">PROGRESS: 0..100</code> for live progress
                    </span>
                  </div>
                  <textarea
                    id="command-script"
                    value={script}
                    disabled={busy}
                    rows={8}
                    spellCheck={false}
                    onChange={(event) => setScript(event.target.value)}
                    className={TEXTAREA_CLASS}
                  />
                </div>

                <div className="grid grid-cols-1 gap-4 sm:grid-cols-3">
                  <div className="flex flex-col gap-1.5">
                    <label htmlFor="cmd-tasks" className="text-xs font-medium text-muted-foreground">
                      Distributed tasks (1–1000)
                    </label>
                    <input
                      id="cmd-tasks"
                      type="number"
                      min={1}
                      max={1000}
                      step={1}
                      value={commandTasksInput}
                      disabled={busy}
                      aria-invalid={!commandTasksValid}
                      onChange={(event) => setCommandTasksInput(event.target.value)}
                      className={cn(INPUT_CLASS, "tabular")}
                    />
                  </div>
                  <div className="flex flex-col gap-1.5">
                    <label htmlFor="cmd-vram" className="text-xs font-medium text-muted-foreground">
                      Min VRAM (GB)
                    </label>
                    <input
                      id="cmd-vram"
                      type="number"
                      min={0}
                      step={1}
                      value={commandMinVramGb}
                      disabled={busy}
                      placeholder="Any (CPU ok)"
                      aria-invalid={!vramValid}
                      onChange={(event) => setCommandMinVramGb(event.target.value)}
                      className={cn(INPUT_CLASS, "tabular")}
                    />
                  </div>
                  <div className="flex flex-col gap-1.5">
                    <label htmlFor="cmd-cuda" className="text-xs font-medium text-muted-foreground">
                      Min CUDA
                    </label>
                    <input
                      id="cmd-cuda"
                      type="text"
                      value={commandMinCuda}
                      disabled={busy}
                      placeholder="e.g. 12.0"
                      aria-invalid={!cudaValid}
                      onChange={(event) => setCommandMinCuda(event.target.value)}
                      className={cn(INPUT_CLASS, "font-mono")}
                    />
                  </div>
                </div>

                <p className="text-xs text-muted-foreground">
                  Each parallel task receives <code className="font-mono">TASK_INDEX</code> (0..N-1),{" "}
                  <code className="font-mono">TASK_COUNT</code>, and <code className="font-mono">OUT_DIR</code>. Any
                  files written inside <code className="font-mono">$OUT_DIR</code> are uploaded as job artifacts.
                </p>

                <ToggleRow
                  id="cmd-whole-host"
                  checked={commandWholeHost}
                  disabled={busy}
                  onChange={setCommandWholeHost}
                  title="Whole host (all GPUs)"
                  description="Wait until every GPU on a host is idle and expose all GPUs to this task instead of pinning CUDA_VISIBLE_DEVICES to one GPU."
                />

                <EnvEditor rows={commandEnv} busy={busy} onChange={setCommandEnv} />
              </section>
            </>
          )}

          {/* TAB 3: CONTAINER / AI */}
          {engine === "container" && (
            <>
              <section className="flex flex-col gap-3 rounded-xl bg-card p-4 ring-1 ring-foreground/10 sm:p-5">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <h2 className="text-sm font-semibold tracking-tight">Container &amp; AI presets</h2>
                  <span className="inline-flex items-center gap-1 text-[11px] text-muted-foreground">
                    <Sparkles aria-hidden className="size-3" /> One-click templates
                  </span>
                </div>
                <div className="flex flex-wrap gap-2">
                  {CONTAINER_PRESETS.map((preset) => (
                    <Button
                      key={preset.id}
                      type="button"
                      variant="outline"
                      size="sm"
                      disabled={busy}
                      onClick={() => applyContainerPreset(preset)}
                    >
                      {preset.label}
                    </Button>
                  ))}
                </div>
              </section>

              <FileDropzone
                title="Input files (optional)"
                hint="Mounted at /work inside the container. Outputs written to /outputs ($OUT_DIR) are collected automatically."
                files={files}
                busy={busy}
                error={touched ? filesError : null}
                onAddFiles={handleAddFiles}
                onRemoveFile={handleRemoveFile}
                onClearAll={handleClearFiles}
              />

              <section className="flex flex-col gap-4 rounded-xl bg-card p-4 ring-1 ring-foreground/10 sm:p-5">
                <h2 className="text-sm font-semibold tracking-tight">Container configuration</h2>

                <div className="flex flex-col gap-1.5">
                  <label htmlFor="container-image" className="text-xs font-medium text-muted-foreground">
                    Docker image
                  </label>
                  <input
                    id="container-image"
                    type="text"
                    value={containerImage}
                    disabled={busy}
                    placeholder="pytorch/pytorch:2.5.1-cuda12.4-cudnn9-runtime"
                    onChange={(event) => setContainerImage(event.target.value)}
                    className={cn(INPUT_CLASS, "font-mono text-xs")}
                  />
                </div>

                <div className="flex flex-col gap-1.5">
                  <label htmlFor="container-cmd" className="text-xs font-medium text-muted-foreground">
                    Command arguments <span className="font-normal">(shell-quoted tokens, optional)</span>
                  </label>
                  <textarea
                    id="container-cmd"
                    value={containerCmd}
                    disabled={busy}
                    rows={3}
                    spellCheck={false}
                    placeholder='python3 train.py --epochs 10'
                    onChange={(event) => setContainerCmd(event.target.value)}
                    className={cn(TEXTAREA_CLASS, "min-h-20")}
                  />
                  {parsedContainerArgs.length > 0 && (
                    <p className="truncate font-mono text-[11px] text-muted-foreground">
                      argv[{parsedContainerArgs.length}]: {JSON.stringify(parsedContainerArgs)}
                    </p>
                  )}
                </div>

                <div className="grid grid-cols-1 gap-4 sm:grid-cols-3">
                  <div className="flex flex-col gap-1.5">
                    <label htmlFor="ctr-tasks" className="text-xs font-medium text-muted-foreground">
                      Distributed tasks (1–1000)
                    </label>
                    <input
                      id="ctr-tasks"
                      type="number"
                      min={1}
                      max={1000}
                      step={1}
                      value={containerTasksInput}
                      disabled={busy}
                      aria-invalid={!containerTasksValid}
                      onChange={(event) => setContainerTasksInput(event.target.value)}
                      className={cn(INPUT_CLASS, "tabular")}
                    />
                  </div>
                  <div className="flex flex-col gap-1.5">
                    <label htmlFor="ctr-vram" className="text-xs font-medium text-muted-foreground">
                      Min VRAM (GB)
                    </label>
                    <input
                      id="ctr-vram"
                      type="number"
                      min={0}
                      step={1}
                      value={containerMinVramGb}
                      disabled={busy}
                      placeholder="Any"
                      aria-invalid={!vramValid}
                      onChange={(event) => setContainerMinVramGb(event.target.value)}
                      className={cn(INPUT_CLASS, "tabular")}
                    />
                  </div>
                  <div className="flex flex-col gap-1.5">
                    <label htmlFor="ctr-cuda" className="text-xs font-medium text-muted-foreground">
                      Min CUDA
                    </label>
                    <input
                      id="ctr-cuda"
                      type="text"
                      value={containerMinCuda}
                      disabled={busy}
                      placeholder="e.g. 12.0"
                      aria-invalid={!cudaValid}
                      onChange={(event) => setContainerMinCuda(event.target.value)}
                      className={cn(INPUT_CLASS, "font-mono")}
                    />
                  </div>
                </div>

                <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
                  <ToggleRow
                    id="ctr-use-gpu"
                    checked={containerUseGpu}
                    disabled={busy}
                    onChange={setContainerUseGpu}
                    title="Use NVIDIA GPU (--gpus)"
                    description="Requires Docker GPU runtime on host. Disable for CPU-only containers."
                  />
                  <ToggleRow
                    id="ctr-whole-host"
                    checked={containerWholeHost}
                    disabled={busy || !containerUseGpu}
                    onChange={setContainerWholeHost}
                    title="Whole host (--gpus all)"
                    description="Reserve all GPUs on the host for multi-GPU training or inference."
                  />
                </div>

                <EnvEditor rows={containerEnv} busy={busy} onChange={setContainerEnv} />
              </section>
            </>
          )}

          {/* TAB 4: INTERACTIVE SESSION */}
          {engine === "session" && (
            <>
              <section className="flex flex-col gap-3 rounded-xl bg-card p-4 ring-1 ring-foreground/10 sm:p-5">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <h2 className="text-sm font-semibold tracking-tight">Interactive session presets</h2>
                  <span className="inline-flex items-center gap-1 text-[11px] text-muted-foreground">
                    <Sparkles aria-hidden className="size-3" /> One-click templates
                  </span>
                </div>
                <div className="flex flex-wrap gap-2">
                  {SESSION_PRESETS.map((preset) => (
                    <Button
                      key={preset.id}
                      type="button"
                      variant="outline"
                      size="sm"
                      disabled={busy}
                      onClick={() => applySessionPreset(preset)}
                    >
                      {preset.label}
                    </Button>
                  ))}
                </div>
              </section>

              <FileDropzone
                title="Input files (optional)"
                hint="Staged read-only at /inputs inside the container. Save notebooks and checkpoints to /workspace for persistence."
                files={files}
                busy={busy}
                error={touched ? filesError : null}
                onAddFiles={handleAddFiles}
                onRemoveFile={handleRemoveFile}
                onClearAll={handleClearFiles}
              />

              <section className="flex flex-col gap-4 rounded-xl bg-card p-4 ring-1 ring-foreground/10 sm:p-5">
                <h2 className="text-sm font-semibold tracking-tight">Interactive session settings</h2>

                <div className="flex flex-col gap-1.5">
                  <span className="text-xs font-medium text-muted-foreground">Runtime proxy mode</span>
                  <ToggleGroup
                    variant="outline"
                    size="sm"
                    spacing={0}
                    value={[sessionRuntime]}
                    disabled={busy}
                    onValueChange={(value: string[]) => {
                      const next = SESSION_RUNTIMES.find((r) => r.id === value[0])
                      if (next) {
                        setSessionRuntime(next.id)
                        setSessionPortInput(String(SESSION_RUNTIME_META[next.id].defaultPort))
                      }
                    }}
                    aria-label="Session runtime"
                    className="flex flex-wrap"
                  >
                    {SESSION_RUNTIMES.map((option) => (
                      <ToggleGroupItem key={option.id} value={option.id} className="px-3">
                        {option.label}
                      </ToggleGroupItem>
                    ))}
                  </ToggleGroup>
                </div>

                <div className="grid grid-cols-1 gap-4 sm:grid-cols-3">
                  <div className="flex flex-col gap-1.5 sm:col-span-2">
                    <label htmlFor="session-image" className="text-xs font-medium text-muted-foreground">
                      Docker image
                    </label>
                    <input
                      id="session-image"
                      type="text"
                      value={sessionImage}
                      disabled={busy}
                      placeholder="quay.io/jupyter/pytorch-notebook:cuda12-latest"
                      onChange={(event) => setSessionImage(event.target.value)}
                      className={cn(INPUT_CLASS, "font-mono text-xs")}
                    />
                  </div>
                  <div className="flex flex-col gap-1.5">
                    <label htmlFor="session-port" className="text-xs font-medium text-muted-foreground">
                      Container port (1–65535)
                    </label>
                    <input
                      id="session-port"
                      type="number"
                      min={1}
                      max={65535}
                      step={1}
                      value={sessionPortInput}
                      disabled={busy}
                      aria-invalid={!sessionPortValid}
                      onChange={(event) => setSessionPortInput(event.target.value)}
                      className={cn(INPUT_CLASS, "tabular")}
                    />
                  </div>
                </div>

                <div className="flex flex-col gap-1.5">
                  <label htmlFor="session-cmd" className="text-xs font-medium text-muted-foreground">
                    Startup command tokens <span className="font-normal">(optional; leave blank for runtime default)</span>
                  </label>
                  <textarea
                    id="session-cmd"
                    value={sessionCmd}
                    disabled={busy}
                    rows={2}
                    spellCheck={false}
                    placeholder={
                      sessionRuntime === "jupyter"
                        ? "Default: jupyter lab --ip=0.0.0.0 --port=8888 --ServerApp.base_url=..."
                        : "Leave blank to use image ENTRYPOINT/CMD"
                    }
                    onChange={(event) => setSessionCmd(event.target.value)}
                    className={cn(TEXTAREA_CLASS, "min-h-16")}
                  />
                  {parsedSessionArgs.length > 0 && (
                    <p className="truncate font-mono text-[11px] text-muted-foreground">
                      argv[{parsedSessionArgs.length}]: {JSON.stringify(parsedSessionArgs)}
                    </p>
                  )}
                </div>

                <ToggleRow
                  id="session-persist-workspace"
                  checked={sessionPersistWorkspace}
                  disabled={busy}
                  onChange={setSessionPersistWorkspace}
                  title="Persistent /workspace storage"
                  description="Mount your per-user host volume at /workspace so notebooks, models, and files survive across sessions and soft reclaims."
                />

                <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
                  <div className="flex flex-col gap-1.5">
                    <label htmlFor="session-vram" className="text-xs font-medium text-muted-foreground">
                      Min VRAM (GB)
                    </label>
                    <input
                      id="session-vram"
                      type="number"
                      min={0}
                      step={1}
                      value={sessionMinVramGb}
                      disabled={busy}
                      placeholder="Any"
                      aria-invalid={!vramValid}
                      onChange={(event) => setSessionMinVramGb(event.target.value)}
                      className={cn(INPUT_CLASS, "tabular")}
                    />
                  </div>
                  <div className="flex flex-col gap-1.5">
                    <label htmlFor="session-cuda" className="text-xs font-medium text-muted-foreground">
                      Min CUDA
                    </label>
                    <input
                      id="session-cuda"
                      type="text"
                      value={sessionMinCuda}
                      disabled={busy}
                      placeholder="e.g. 12.0"
                      aria-invalid={!cudaValid}
                      onChange={(event) => setSessionMinCuda(event.target.value)}
                      className={cn(INPUT_CLASS, "font-mono")}
                    />
                  </div>
                </div>

                <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
                  <ToggleRow
                    id="session-use-gpu"
                    checked={sessionUseGpu}
                    disabled={busy}
                    onChange={(checked) => {
                      setSessionUseGpu(checked)
                      if (!checked) setSessionWholeHost(false)
                    }}
                    title="Use NVIDIA GPU (--gpus)"
                    description="Requires Docker GPU runtime on host. Disable for CPU-only web tools."
                  />
                  <ToggleRow
                    id="session-whole-host"
                    checked={sessionWholeHost}
                    disabled={busy || !sessionUseGpu}
                    onChange={setSessionWholeHost}
                    title="Whole host (--gpus all)"
                    description="Reserve every GPU on the host for large models or multi-GPU interactive notebooks."
                  />
                </div>

                <EnvEditor
                  rows={sessionEnv}
                  busy={busy}
                  onChange={setSessionEnv}
                  emptyHint={
                    <>
                      No custom env vars. <code className="font-mono">SESSION_PORT</code>,{" "}
                      <code className="font-mono">SESSION_BASE_PATH</code>,{" "}
                      <code className="font-mono">SESSION_TOKEN</code>, and{" "}
                      <code className="font-mono">HF_HOME</code> are injected automatically.
                    </>
                  }
                />
              </section>
            </>
          )}

          {/* TAB 5: MULTI-NODE CLUSTER (DISTRIBUTED) */}
          {engine === "distributed" && (
            <>
              <section className="flex flex-col gap-3 rounded-xl bg-card p-4 ring-1 ring-foreground/10 sm:p-5">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <h2 className="text-sm font-semibold tracking-tight">Distributed cluster presets</h2>
                  <span className="inline-flex items-center gap-1 text-[11px] text-muted-foreground">
                    <Sparkles aria-hidden className="size-3" /> One-click templates
                  </span>
                </div>
                <div className="flex flex-wrap gap-2">
                  {DISTRIBUTED_PRESETS.map((preset) => (
                    <Button
                      key={preset.id}
                      type="button"
                      variant="outline"
                      size="sm"
                      disabled={busy}
                      onClick={() => applyDistributedPreset(preset)}
                    >
                      {preset.label}
                    </Button>
                  ))}
                </div>
              </section>

              <FileDropzone
                title="Training code & inputs (optional)"
                hint="Mounted at /work on every node rank. Outputs written to /outputs ($OUT_DIR) are uploaded when ranks finish."
                files={files}
                busy={busy}
                error={touched ? filesError : null}
                onAddFiles={handleAddFiles}
                onRemoveFile={handleRemoveFile}
                onClearAll={handleClearFiles}
              />

              <section className="flex flex-col gap-4 rounded-xl bg-card p-4 ring-1 ring-foreground/10 sm:p-5">
                <h2 className="text-sm font-semibold tracking-tight">Gang cluster configuration</h2>

                <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
                  <div className="flex flex-col gap-1.5">
                    <div className="flex items-center justify-between gap-2">
                      <label htmlFor="dist-nodes" className="text-xs font-medium text-muted-foreground">
                        Nodes (WORLD_SIZE, 1–64)
                      </label>
                      <span
                        className={cn(
                          "text-[11px] font-medium tabular",
                          distInsufficientHosts ? "text-status-paused-fg" : "text-status-idle-fg",
                        )}
                      >
                        {readyMatchingCount} eligible {readyMatchingCount === 1 ? "host" : "hosts"} ready
                      </span>
                    </div>
                    <input
                      id="dist-nodes"
                      type="number"
                      min={1}
                      max={64}
                      step={1}
                      value={distNodesInput}
                      disabled={busy}
                      aria-invalid={!distNodesValid}
                      onChange={(event) => setDistNodesInput(event.target.value)}
                      className={cn(INPUT_CLASS, "tabular")}
                    />
                    <p className="text-[11px] text-muted-foreground">
                      {distInsufficientHosts
                        ? `Needs ${distNodes} distinct unpaused hosts simultaneously (${matchingHosts.length} online match, ${readyMatchingCount} ready now).`
                        : `All-or-nothing gang scheduling reserves ${distNodesValid ? distNodes : "N"} distinct hosts simultaneously.`}
                    </p>
                  </div>

                  <div className="flex flex-col gap-1.5">
                    <label htmlFor="dist-master-port" className="text-xs font-medium text-muted-foreground">
                      Master port (MASTER_PORT)
                    </label>
                    <input
                      id="dist-master-port"
                      type="number"
                      min={1}
                      max={65535}
                      step={1}
                      value={distMasterPortInput}
                      disabled={busy}
                      aria-invalid={!distMasterPortValid}
                      onChange={(event) => setDistMasterPortInput(event.target.value)}
                      className={cn(INPUT_CLASS, "tabular")}
                    />
                    <p className="text-[11px] text-muted-foreground">
                      Rank 0 Tailscale IP is automatically injected as <code className="font-mono">MASTER_ADDR</code>.
                    </p>
                  </div>
                </div>

                <div className="flex flex-col gap-1.5">
                  <label htmlFor="dist-image" className="text-xs font-medium text-muted-foreground">
                    Docker image
                  </label>
                  <input
                    id="dist-image"
                    type="text"
                    value={distImage}
                    disabled={busy}
                    placeholder="pytorch/pytorch:2.5.1-cuda12.4-cudnn9-runtime"
                    onChange={(event) => setDistImage(event.target.value)}
                    className={cn(INPUT_CLASS, "font-mono text-xs")}
                  />
                </div>

                <div className="flex flex-col gap-1.5">
                  <label htmlFor="dist-cmd" className="text-xs font-medium text-muted-foreground">
                    Command arguments <span className="font-normal">(shell-quoted tokens)</span>
                  </label>
                  <textarea
                    id="dist-cmd"
                    value={distCmd}
                    disabled={busy}
                    rows={3}
                    spellCheck={false}
                    placeholder='sh -c "torchrun --nnodes=$WORLD_SIZE --node_rank=$NODE_RANK ..."'
                    onChange={(event) => setDistCmd(event.target.value)}
                    className={cn(TEXTAREA_CLASS, "min-h-20")}
                  />
                  {parsedDistArgs.length > 0 && (
                    <p className="truncate font-mono text-[11px] text-muted-foreground">
                      argv[{parsedDistArgs.length}]: {JSON.stringify(parsedDistArgs)}
                    </p>
                  )}
                </div>

                <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
                  <div className="flex flex-col gap-1.5">
                    <label htmlFor="dist-vram" className="text-xs font-medium text-muted-foreground">
                      Min VRAM (GB)
                    </label>
                    <input
                      id="dist-vram"
                      type="number"
                      min={0}
                      step={1}
                      value={distMinVramGb}
                      disabled={busy}
                      placeholder="Any"
                      aria-invalid={!vramValid}
                      onChange={(event) => setDistMinVramGb(event.target.value)}
                      className={cn(INPUT_CLASS, "tabular")}
                    />
                  </div>
                  <div className="flex flex-col gap-1.5">
                    <label htmlFor="dist-cuda" className="text-xs font-medium text-muted-foreground">
                      Min CUDA
                    </label>
                    <input
                      id="dist-cuda"
                      type="text"
                      value={distMinCuda}
                      disabled={busy}
                      placeholder="e.g. 12.0"
                      aria-invalid={!cudaValid}
                      onChange={(event) => setDistMinCuda(event.target.value)}
                      className={cn(INPUT_CLASS, "font-mono")}
                    />
                  </div>
                </div>

                <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
                  <ToggleRow
                    id="dist-use-gpu"
                    checked={distUseGpu}
                    disabled={busy}
                    onChange={(checked) => {
                      setDistUseGpu(checked)
                      if (!checked) setDistWholeHost(false)
                    }}
                    title="Use NVIDIA GPU (--gpus)"
                    description="Requires Docker GPU runtime on every participating node."
                  />
                  <ToggleRow
                    id="dist-whole-host"
                    checked={distWholeHost}
                    disabled={busy || !distUseGpu}
                    onChange={setDistWholeHost}
                    title="Whole host (--gpus all)"
                    description="Reserve all GPUs on each node (recommended for multi-node DDP / NCCL)."
                  />
                </div>

                <EnvEditor
                  rows={distEnv}
                  busy={busy}
                  onChange={setDistEnv}
                  emptyHint={
                    <>
                      No custom env vars. <code className="font-mono">MASTER_ADDR</code>,{" "}
                      <code className="font-mono">MASTER_PORT</code>, <code className="font-mono">WORLD_SIZE</code>,{" "}
                      <code className="font-mono">NODE_RANK</code>, <code className="font-mono">RANK</code>,{" "}
                      <code className="font-mono">LOCAL_WORLD_SIZE</code>, and{" "}
                      <code className="font-mono">NCCL_SOCKET_IFNAME</code> are injected automatically.
                    </>
                  }
                />
              </section>
            </>
          )}

          {/* TAB 4: UNREAL ENGINE 5 */}
          {engine === "unreal" && (
            <>
              <FileDropzone
                title="Project files (optional)"
                hint="Upload a lightweight project bundle, or leave empty to reference a host-local .uproject path."
                files={files}
                busy={busy}
                error={touched ? filesError : null}
                onAddFiles={handleAddFiles}
                onRemoveFile={handleRemoveFile}
                onClearAll={handleClearFiles}
              />

              <section className="flex flex-col gap-4 rounded-xl bg-card p-4 ring-1 ring-foreground/10 sm:p-5">
                <h2 className="text-sm font-semibold tracking-tight">Unreal Engine 5 MRQ settings</h2>

                <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
                  <div className="flex flex-col gap-1.5 sm:col-span-2">
                    <label htmlFor="ue-project" className="text-xs font-medium text-muted-foreground">
                      .uproject path
                    </label>
                    <input
                      id="ue-project"
                      type="text"
                      value={ueProjectFile}
                      disabled={busy}
                      placeholder="MyProject/MyProject.uproject or /projects/MyProject/MyProject.uproject"
                      onChange={(event) => setUeProjectFile(event.target.value)}
                      className={cn(INPUT_CLASS, "font-mono text-xs")}
                    />
                  </div>

                  <div className="flex flex-col gap-1.5">
                    <label htmlFor="ue-map" className="text-xs font-medium text-muted-foreground">
                      Map path
                    </label>
                    <input
                      id="ue-map"
                      type="text"
                      value={ueMap}
                      disabled={busy}
                      placeholder="/Game/Maps/MainLevel"
                      onChange={(event) => setUeMap(event.target.value)}
                      className={cn(INPUT_CLASS, "font-mono text-xs")}
                    />
                  </div>

                  <div className="flex flex-col gap-1.5">
                    <label htmlFor="ue-sequence" className="text-xs font-medium text-muted-foreground">
                      Level Sequence path
                    </label>
                    <input
                      id="ue-sequence"
                      type="text"
                      value={ueSequence}
                      disabled={busy}
                      placeholder="/Game/Cinematics/Shot01"
                      onChange={(event) => setUeSequence(event.target.value)}
                      className={cn(INPUT_CLASS, "font-mono text-xs")}
                    />
                  </div>

                  <div className="flex flex-col gap-1.5">
                    <label htmlFor="ue-config" className="text-xs font-medium text-muted-foreground">
                      MoviePipelineConfig path
                    </label>
                    <input
                      id="ue-config"
                      type="text"
                      value={ueConfig}
                      disabled={busy}
                      placeholder="/Game/Cinematics/MRQ_HighQuality"
                      onChange={(event) => setUeConfig(event.target.value)}
                      className={cn(INPUT_CLASS, "font-mono text-xs")}
                    />
                  </div>

                  <div className="flex flex-col gap-1.5">
                    <label htmlFor="ue-version" className="text-xs font-medium text-muted-foreground">
                      UE version filter <span className="font-normal">(optional)</span>
                    </label>
                    <input
                      id="ue-version"
                      type="text"
                      value={ueVersion}
                      disabled={busy}
                      placeholder="e.g. 5.5"
                      onChange={(event) => setUeVersion(event.target.value)}
                      className={cn(INPUT_CLASS, "font-mono")}
                    />
                  </div>

                  <div className="flex flex-col gap-1.5">
                    <label htmlFor="ue-frames" className="text-xs font-medium text-muted-foreground">
                      Frames
                    </label>
                    <input
                      id="ue-frames"
                      type="text"
                      value={ueFrames}
                      disabled={busy}
                      placeholder="1-120"
                      aria-invalid={!parsedUeFrames.ok}
                      onChange={(event) => setUeFrames(event.target.value)}
                      className={cn(INPUT_CLASS, "font-mono")}
                    />
                    {!parsedUeFrames.ok ? (
                      <p role="alert" className="text-xs text-destructive">
                        {parsedUeFrames.error}
                      </p>
                    ) : (
                      <p className="text-xs text-muted-foreground tabular">
                        {parsedUeFrames.count} frames
                        {summaryTaskCount !== null ? ` · ${summaryTaskCount} tasks` : ""}
                      </p>
                    )}
                  </div>

                  <div className="flex flex-col gap-1.5">
                    <label htmlFor="ue-chunk" className="text-xs font-medium text-muted-foreground">
                      Chunk size <span className="font-normal">(frames per task)</span>
                    </label>
                    <input
                      id="ue-chunk"
                      type="number"
                      min={1}
                      step={1}
                      value={ueChunkInput}
                      disabled={busy}
                      aria-invalid={!ueChunkValid}
                      onChange={(event) => setUeChunkInput(event.target.value)}
                      className={cn(INPUT_CLASS, "tabular")}
                    />
                  </div>
                </div>

                <VideoEncodingSection
                  idPrefix="ue"
                  encode={ueEncodeVideo}
                  onEncodeChange={setUeEncodeVideo}
                  fps={ueVideoFps}
                  onFpsChange={setUeVideoFps}
                  crf={ueVideoCrf}
                  onCrfChange={setUeVideoCrf}
                  disabled={busy}
                />
              </section>
            </>
          )}

          {/* TAB 5: UNITY */}
          {engine === "unity" && (
            <>
              <FileDropzone
                title="Unity project folder (optional)"
                hint="Upload Assets/, ProjectSettings/, and Packages/, or use the Unity Editor Connector for automatic uploads."
                files={files}
                busy={busy}
                error={touched ? filesError : null}
                onAddFiles={handleAddFiles}
                onRemoveFile={handleRemoveFile}
                onClearAll={handleClearFiles}
              />

              <section className="flex flex-col gap-4 rounded-xl bg-card p-4 ring-1 ring-foreground/10 sm:p-5">
                <h2 className="text-sm font-semibold tracking-tight">Unity batchmode settings</h2>

                <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
                  <div className="flex flex-col gap-1.5">
                    <label htmlFor="unity-dir" className="text-xs font-medium text-muted-foreground">
                      Project directory
                    </label>
                    <input
                      id="unity-dir"
                      type="text"
                      value={unityProjectDir}
                      disabled={busy}
                      placeholder="."
                      onChange={(event) => setUnityProjectDir(event.target.value)}
                      className={cn(INPUT_CLASS, "font-mono text-xs")}
                    />
                  </div>

                  <div className="flex flex-col gap-1.5">
                    <label htmlFor="unity-method" className="text-xs font-medium text-muted-foreground">
                      -executeMethod
                    </label>
                    <input
                      id="unity-method"
                      type="text"
                      value={unityExecuteMethod}
                      disabled={busy}
                      placeholder="BuildScript.PerformBuild"
                      onChange={(event) => setUnityExecuteMethod(event.target.value)}
                      className={cn(INPUT_CLASS, "font-mono text-xs")}
                    />
                  </div>

                  <div className="flex flex-col gap-1.5">
                    <label htmlFor="unity-target" className="text-xs font-medium text-muted-foreground">
                      Build target <span className="font-normal">(optional)</span>
                    </label>
                    <input
                      id="unity-target"
                      type="text"
                      value={unityBuildTarget}
                      disabled={busy}
                      placeholder="StandaloneLinux64"
                      onChange={(event) => setUnityBuildTarget(event.target.value)}
                      className={INPUT_CLASS}
                    />
                  </div>

                  <div className="flex flex-col gap-1.5">
                    <label htmlFor="unity-version" className="text-xs font-medium text-muted-foreground">
                      Unity version filter <span className="font-normal">(optional)</span>
                    </label>
                    <input
                      id="unity-version"
                      type="text"
                      value={unityVersion}
                      disabled={busy}
                      placeholder="e.g. 6000.0"
                      onChange={(event) => setUnityVersion(event.target.value)}
                      className={cn(INPUT_CLASS, "font-mono")}
                    />
                  </div>

                  <div className="flex flex-col gap-1.5 sm:col-span-2">
                    <label htmlFor="unity-args" className="text-xs font-medium text-muted-foreground">
                      Extra CLI args <span className="font-normal">(optional)</span>
                    </label>
                    <input
                      id="unity-args"
                      type="text"
                      value={unityExtraArgs}
                      disabled={busy}
                      placeholder="-buildVersion 1.2.0 -enableCodeCoverage"
                      onChange={(event) => setUnityExtraArgs(event.target.value)}
                      className={cn(INPUT_CLASS, "font-mono text-xs")}
                    />
                  </div>
                </div>

                <ToggleRow
                  id="unity-no-graphics"
                  checked={unityNoGraphics}
                  disabled={busy}
                  onChange={setUnityNoGraphics}
                  title="Disable GPU (-nographics)"
                  description="Pass -nographics to skip GPU initialization. Leave off (recommended) so Unity Recorder and GPU lightmap baking run on the worker GPU."
                />
              </section>
            </>
          )}

          {/* Target hosts */}
          <section className="flex flex-col gap-3 rounded-xl bg-card p-4 ring-1 ring-foreground/10 sm:p-5">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <h2 className="text-sm font-semibold tracking-tight">Target hosts</h2>
              <ToggleGroup
                variant="outline"
                size="sm"
                spacing={0}
                value={[targetMode]}
                disabled={busy}
                onValueChange={(value: string[]) => {
                  if (value[0] === "any" || value[0] === "specific") setTargetMode(value[0])
                }}
                aria-label="Target host mode"
              >
                <ToggleGroupItem value="any" className="px-3">
                  Any matching host
                </ToggleGroupItem>
                <ToggleGroupItem value="specific" className="px-3">
                  Pick hosts
                </ToggleGroupItem>
              </ToggleGroup>
            </div>

            {targetMode === "any" ? (
              <p className="text-xs text-muted-foreground">
                Tasks dispatch to any online, unpaused host matching this workload ({matchingHosts.length} online{" "}
                {matchingHosts.length === 1 ? "host matches" : "hosts match"} now).
              </p>
            ) : matchingHosts.length === 0 ? (
              <p className="rounded-lg bg-muted/50 px-3 py-2.5 text-xs text-muted-foreground">
                No online hosts currently satisfy all requirements for this workload. Switch to &ldquo;Any matching
                host&rdquo; to queue the job until an eligible host comes online.
              </p>
            ) : (
              <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
                {matchingHosts.map((host) => {
                  const checked = effectiveSelectedHosts.includes(host.id)
                  const pills = hostCapabilityPills(host)
                  return (
                    <button
                      key={host.id}
                      type="button"
                      disabled={busy}
                      aria-pressed={checked}
                      onClick={() => toggleHost(host.id)}
                      className={cn(
                        "flex items-center gap-3 rounded-lg p-3 text-left ring-1 transition-colors outline-none focus-visible:ring-3 focus-visible:ring-ring/50",
                        checked
                          ? "bg-brand/10 ring-brand/50"
                          : "bg-muted/30 ring-border hover:bg-muted/60",
                      )}
                    >
                      <span
                        aria-hidden
                        className={cn(
                          "grid size-4 shrink-0 place-items-center rounded border transition-colors",
                          checked ? "border-brand bg-brand text-brand-foreground" : "border-input bg-background",
                        )}
                      >
                        {checked && <Check className="size-3" />}
                      </span>
                      <div className="min-w-0 flex-1">
                        <div className="flex items-center justify-between gap-2">
                          <span className="truncate text-sm font-medium">{host.spec.hostname}</span>
                          <StatusBadge status={host.status} className="h-5 px-2 text-[11px]" />
                        </div>
                        <p className="truncate text-xs text-muted-foreground">{gpuSummary(host.spec)}</p>
                        {pills.length > 0 && (
                          <div className="mt-1 flex flex-wrap gap-1">
                            {pills.map((pill) => (
                              <span
                                key={pill.id}
                                className="rounded bg-muted px-1.5 py-0.5 text-[10px] font-medium text-muted-foreground"
                              >
                                {pill.label}
                              </span>
                            ))}
                          </div>
                        )}
                      </div>
                    </button>
                  )
                })}
              </div>
            )}

            {touched && hostsError && (
              <p role="alert" className="text-xs text-destructive">
                {hostsError}
              </p>
            )}
          </section>
        </div>

        {/* Summary & Matching Hosts sidebar */}
        <div className="flex flex-col gap-4 lg:sticky lg:top-20 lg:self-start">
          <div className="flex flex-col gap-4 rounded-xl bg-card p-4 ring-1 ring-foreground/10 sm:p-5">
            <h2 className="text-sm font-semibold tracking-tight">Summary</h2>

            {/* Live Matching Hosts indicator */}
            <div
              className={cn(
                "flex items-start gap-2.5 rounded-lg p-3 ring-1 ring-inset",
                matchingHosts.length > 0 && !distInsufficientHosts
                  ? "bg-status-idle/10 text-status-idle-fg ring-status-idle/25"
                  : "bg-status-paused/10 text-status-paused-fg ring-status-paused/25",
              )}
            >
              {matchingHosts.length > 0 && !distInsufficientHosts ? (
                <CheckCircle2 aria-hidden className="mt-0.5 size-4 shrink-0" />
              ) : (
                <Server aria-hidden className="mt-0.5 size-4 shrink-0" />
              )}
              <div className="min-w-0">
                <p className="text-xs font-semibold tabular">
                  {matchingHosts.length} of {onlineCount} online {onlineCount === 1 ? "host" : "hosts"} match
                </p>
                <p className="mt-0.5 text-[11px] opacity-85">
                  {distInsufficientHosts
                    ? `Only ${readyMatchingCount} unpaused ${readyMatchingCount === 1 ? "host is" : "hosts are"} ready; cluster needs ${distNodes} hosts simultaneously.`
                    : matchingHosts.length > 0
                      ? `${readyMatchingCount} unpaused and ready for ${WORKLOAD_META[engine].label} tasks.`
                      : `No online hosts currently match. Job will stay queued until one connects.`}
                </p>
              </div>
            </div>

            <dl className="flex flex-col gap-2 text-xs">
              <div className="flex justify-between gap-3">
                <dt className="text-muted-foreground">Workload</dt>
                <dd className="font-medium">{WORKLOAD_META[engine].label}</dd>
              </div>
              <div className="flex justify-between gap-3">
                <dt className="text-muted-foreground">Inputs</dt>
                <dd className="truncate font-medium tabular">
                  {files.length === 0
                    ? "None (0 files)"
                    : `${files.length} ${files.length === 1 ? "file" : "files"} (${formatBytes(files.reduce((s, f) => s + f.file.size, 0))})`}
                </dd>
              </div>
              <div className="flex justify-between gap-3">
                <dt className="text-muted-foreground">Tasks</dt>
                <dd className="font-medium tabular">{summaryTaskCount ?? "—"}</dd>
              </div>
              {engine === "blender" && (
                <>
                  <div className="flex justify-between gap-3">
                    <dt className="text-muted-foreground">Frames</dt>
                    <dd className="font-medium tabular">
                      {parsedBlenderFrames.ok ? `${parsedBlenderFrames.count} (${blenderFrames.trim()})` : "Invalid"}
                    </dd>
                  </div>
                  <div className="flex justify-between gap-3">
                    <dt className="text-muted-foreground">Format / Device</dt>
                    <dd className="font-medium">
                      {format} · {device.toUpperCase()}
                    </dd>
                  </div>
                  {encodeVideo && (
                    <div className="flex justify-between gap-3">
                      <dt className="text-muted-foreground">Post-process</dt>
                      <dd className="font-medium tabular">
                        Encode MP4 ({parseVideoFps(blenderVideoFps) ?? 24} fps · CRF {parseVideoCrf(blenderVideoCrf) ?? 18})
                      </dd>
                    </div>
                  )}
                </>
              )}
              {engine === "unreal" && ueEncodeVideo && (
                <div className="flex justify-between gap-3">
                  <dt className="text-muted-foreground">Post-process</dt>
                  <dd className="font-medium tabular">
                    Encode MP4 ({parseVideoFps(ueVideoFps) ?? 24} fps · CRF {parseVideoCrf(ueVideoCrf) ?? 18})
                  </dd>
                </div>
              )}
              {engine === "unity" && (
                <div className="flex justify-between gap-3">
                  <dt className="text-muted-foreground">Graphics</dt>
                  <dd className="font-medium">
                    {unityNoGraphics ? "Disabled (-nographics)" : "GPU enabled"}
                  </dd>
                </div>
              )}
              {engine === "container" && (
                <>
                  <div className="flex justify-between gap-3">
                    <dt className="text-muted-foreground">Image</dt>
                    <dd className="truncate font-mono font-medium">{containerImage.trim() || "—"}</dd>
                  </div>
                  <div className="flex justify-between gap-3">
                    <dt className="text-muted-foreground">Compute</dt>
                    <dd className="font-medium">
                      {containerUseGpu ? (containerWholeHost ? "All GPUs" : "1 GPU / task") : "CPU only"}
                    </dd>
                  </div>
                </>
              )}
              {engine === "session" && (
                <>
                  <div className="flex justify-between gap-3">
                    <dt className="text-muted-foreground">Runtime</dt>
                    <dd className="font-medium">{sessionRuntimeLabel(sessionRuntime)}</dd>
                  </div>
                  <div className="flex justify-between gap-3">
                    <dt className="text-muted-foreground">Image / Port</dt>
                    <dd className="truncate font-mono font-medium">
                      {sessionImage.trim() || "—"}:{sessionPortValid ? sessionPort : "?"}
                    </dd>
                  </div>
                  <div className="flex justify-between gap-3">
                    <dt className="text-muted-foreground">/workspace</dt>
                    <dd className="font-medium">{sessionPersistWorkspace ? "Persistent" : "Ephemeral"}</dd>
                  </div>
                  <div className="flex justify-between gap-3">
                    <dt className="text-muted-foreground">Compute</dt>
                    <dd className="font-medium">
                      {sessionUseGpu ? (sessionWholeHost ? "All GPUs" : "1 GPU") : "CPU only"}
                    </dd>
                  </div>
                </>
              )}
              {engine === "distributed" && (
                <>
                  <div className="flex justify-between gap-3">
                    <dt className="text-muted-foreground">Gang size</dt>
                    <dd className="font-medium tabular">
                      {distNodesValid ? `${distNodes} ${distNodes === 1 ? "node" : "nodes"}` : "—"} · port{" "}
                      {distMasterPortValid ? distMasterPort : "?"}
                    </dd>
                  </div>
                  <div className="flex justify-between gap-3">
                    <dt className="text-muted-foreground">Image</dt>
                    <dd className="truncate font-mono font-medium">{distImage.trim() || "—"}</dd>
                  </div>
                  <div className="flex justify-between gap-3">
                    <dt className="text-muted-foreground">Compute</dt>
                    <dd className="font-medium">
                      {distUseGpu ? (distWholeHost ? "All GPUs / node" : "1 GPU / node") : "CPU only"}
                    </dd>
                  </div>
                </>
              )}
              {(engine === "command" || engine === "container" || engine === "session" || engine === "distributed") &&
                (minVramBytes > 0 || activeCuda.trim()) && (
                <div className="flex justify-between gap-3">
                  <dt className="text-muted-foreground">GPU constraints</dt>
                  <dd className="font-medium tabular">
                    {[
                      minVramBytes > 0 ? `≥${formatBytes(minVramBytes, 0)}` : null,
                      activeCuda.trim() ? `CUDA ≥${activeCuda.trim()}` : null,
                    ]
                      .filter(Boolean)
                      .join(" · ")}
                  </dd>
                </div>
              )}
              <div className="flex justify-between gap-3">
                <dt className="text-muted-foreground">Targets</dt>
                <dd className="font-medium">
                  {targetMode === "any"
                    ? "Any matching host"
                    : `${effectiveSelectedHosts.length} ${effectiveSelectedHosts.length === 1 ? "host" : "hosts"}`}
                </dd>
              </div>
            </dl>

            {touched && engineError && (
              <div
                role="alert"
                className="flex items-start gap-2 rounded-lg bg-destructive/10 p-3 text-xs text-destructive ring-1 ring-destructive/25 ring-inset"
              >
                <TriangleAlert aria-hidden className="mt-0.5 size-4 shrink-0" />
                <span className="min-w-0 [overflow-wrap:anywhere]">{engineError}</span>
              </div>
            )}

            {stageInfo && (
              <div
                role="status"
                aria-live="polite"
                className="flex flex-col gap-2 rounded-lg bg-muted/60 p-3 ring-1 ring-border ring-inset"
              >
                <div className="flex items-center gap-2 text-xs font-medium">
                  <LoaderCircle aria-hidden className="size-3.5 shrink-0 animate-spin text-brand motion-reduce:animate-none" />
                  <span>{stageInfo.title}</span>
                </div>
                <Progress
                  value={stageInfo.pct}
                  getAriaValueText={() => stageInfo.detail}
                  className="gap-1.5 [&_[data-slot=progress-indicator]]:bg-brand [&_[data-slot=progress-track]]:h-1.5"
                >
                  <span className="text-[11px] text-muted-foreground tabular">{stageInfo.detail}</span>
                  {stageInfo.pct !== null && (
                    <span className="ml-auto text-[11px] font-semibold tabular">{stageInfo.pct}%</span>
                  )}
                </Progress>
              </div>
            )}

            {submitError && (
              <div
                role="alert"
                className="flex items-start gap-2 rounded-lg bg-destructive/10 p-3 text-xs text-destructive ring-1 ring-destructive/25 ring-inset"
              >
                <TriangleAlert aria-hidden className="mt-0.5 size-4 shrink-0" />
                <span className="min-w-0 [overflow-wrap:anywhere]">{submitError}</span>
              </div>
            )}

            <div className="flex flex-col gap-2">
              <Button type="submit" size="lg" disabled={busy} className="w-full">
                {busy ? (
                  <>
                    <LoaderCircle data-icon="inline-start" className="animate-spin motion-reduce:animate-none" />
                    Submitting…
                  </>
                ) : (
                  <>
                    <Upload data-icon="inline-start" />
                    {engine === "session"
                      ? "Launch interactive session"
                      : engine === "distributed"
                        ? "Launch multi-node cluster"
                        : `Submit ${WORKLOAD_META[engine].shortLabel} job`}
                  </>
                )}
              </Button>
              {busy && (
                <Button type="button" variant="outline" size="sm" onClick={cancelUpload} className="w-full">
                  Cancel upload
                </Button>
              )}
            </div>
          </div>
        </div>
      </form>
    </div>
  )
}

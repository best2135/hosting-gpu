import type { CyclesDevice } from "../../gen/CyclesDevice.ts"
import type { SessionRuntime } from "../../gen/SessionRuntime.ts"
import type { WorkloadEngine } from "../../lib/workloads.ts"
import type {
  ContainerDraft,
  DistributedDraft,
  Drafts,
  EnvRow,
  ScriptDraft,
  SessionDraft,
} from "./model.ts"

type GpuPresetFields = { minVramGb: string; minCuda: string; wholeHost: boolean; env: EnvRow[] }

type ScriptPreset = GpuPresetFields & { id: string; label: string; jobName: string; script: string; tasks: number }

type ContainerPreset = GpuPresetFields & {
  id: string
  label: string
  jobName: string
  image: string
  command: string
  tasks: number
  useGpu: boolean
}

type SessionPreset = GpuPresetFields & {
  id: string
  label: string
  jobName: string
  runtime: SessionRuntime
  image: string
  port: number
  command: string
  persistWorkspace: boolean
  useGpu: boolean
}

type DistributedPreset = GpuPresetFields & {
  id: string
  label: string
  jobName: string
  image: string
  command: string
  nodes: number
  masterPort: number
  useGpu: boolean
}

export type Preset = { id: string; label: string; jobName: string }

export const TASK_ENV = ["OUT_DIR", "WORK_DIR", "TASK_INDEX", "TASK_COUNT"] as const

export const NAME_PLACEHOLDER: Record<WorkloadEngine, string> = {
  blender: "kitchen_interior.blend",
  command: "Distributed Python Shards",
  container: "PyTorch CUDA Batch",
  session: "JupyterLab PyTorch GPU",
  distributed: "PyTorch DDP Training",
  unreal: "Shot01 MRQ Render",
  unity: "Unity StandaloneLinux64 Build",
}

export const DROPZONE_COPY: Record<WorkloadEngine, { title: string; hint: string; accept?: string }> = {
  blender: {
    title: "Scene & assets",
    hint: "A .blend file, or a whole project folder with textures and an optional .py pre-script.",
    accept: ".blend,.py,.png,.jpg,.jpeg,.exr,.hdr,.tx",
  },
  command: { title: "Input files", hint: "Staged into $WORK_DIR. Leave empty for standalone commands." },
  container: { title: "Input files", hint: "Mounted at /work. Anything written to /outputs ($OUT_DIR) is collected." },
  session: { title: "Input files", hint: "Read-only at /inputs. Save notebooks and checkpoints to /workspace." },
  distributed: { title: "Training code & inputs", hint: "Mounted at /work on every rank. /outputs is uploaded when ranks finish." },
  unreal: { title: "Project files", hint: "A lightweight project bundle, or leave empty to use a host-local .uproject." },
  unity: { title: "Unity project", hint: "Assets/, ProjectSettings/, and Packages/. The Unity connector uploads these for you." },
}

export const SESSION_RUNTIMES: ReadonlyArray<{ id: SessionRuntime; label: string }> = [
  { id: "jupyter", label: "JupyterLab" },
  { id: "comfy_ui", label: "ComfyUI" },
  { id: "vllm", label: "vLLM" },
  { id: "custom", label: "Custom" },
]

export const FORMATS = [
  { id: "PNG", label: "PNG" },
  { id: "JPEG", label: "JPEG" },
  { id: "OPEN_EXR", label: "OpenEXR" },
] as const

export const RENDER_ENGINES = [
  { id: "DEFAULT", label: "File default" },
  { id: "CYCLES", label: "Cycles" },
  { id: "BLENDER_EEVEE", label: "EEVEE" },
] as const

export const DEVICES: ReadonlyArray<{ id: CyclesDevice; label: string }> = [
  { id: "auto", label: "Auto" },
  { id: "optix", label: "OptiX" },
  { id: "cuda", label: "CUDA" },
  { id: "hip", label: "HIP" },
  { id: "metal", label: "Metal" },
  { id: "cpu", label: "CPU" },
]

export const VIDEO_FPS_PRESETS = ["24", "30", "60", "120"] as const
export const VIDEO_CRF_PRESETS = [
  { value: "0", label: "Lossless" },
  { value: "12", label: "Ultra" },
  { value: "18", label: "High" },
  { value: "23", label: "Compact" },
] as const

export const SCRIPT_PRESETS: readonly ScriptPreset[] = [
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

export const CONTAINER_PRESETS: readonly ContainerPreset[] = [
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

export const SESSION_PRESETS: readonly SessionPreset[] = [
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

export const DISTRIBUTED_PRESETS: readonly DistributedPreset[] = [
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

const gpuFields = (p: GpuPresetFields) => ({
  gpu: { minVramGb: p.minVramGb, minCuda: p.minCuda, wholeHost: p.wholeHost },
  env: p.env,
})

export function scriptFromPreset(p: ScriptPreset): ScriptDraft {
  return { script: p.script, tasks: String(p.tasks), perGpu: "1", ...gpuFields(p) }
}

export function containerFromPreset(p: ContainerPreset): ContainerDraft {
  return { image: p.image, command: p.command, tasks: String(p.tasks), perGpu: "1", useGpu: p.useGpu, ...gpuFields(p) }
}

export function sessionFromPreset(p: SessionPreset): SessionDraft {
  return {
    runtime: p.runtime,
    image: p.image,
    port: String(p.port),
    command: p.command,
    persistWorkspace: p.persistWorkspace,
    useGpu: p.useGpu,
    replicas: "1",
    ...gpuFields(p),
  }
}

export function distributedFromPreset(p: DistributedPreset): DistributedDraft {
  return {
    image: p.image,
    command: p.command,
    nodes: String(p.nodes),
    masterPort: String(p.masterPort),
    useGpu: p.useGpu,
    ...gpuFields(p),
  }
}

const NO_GPU_CONSTRAINTS = { minVramGb: "", minCuda: "", wholeHost: false }

/** Initial form state. Script and Container borrow only the first preset's script/image. */
export function initialDrafts(): Drafts {
  return {
    blender: {
      blendFile: "",
      pythonScript: "",
      scene: "",
      frames: "1-250",
      chunk: "10",
      format: "PNG",
      device: "auto",
      renderEngine: "DEFAULT",
      samples: "",
      resWidth: "",
      resHeight: "",
      video: { encode: false, fps: "24", crf: "18" },
    },
    command: { script: SCRIPT_PRESETS[0].script, tasks: "1", perGpu: "1", env: [], gpu: { ...NO_GPU_CONSTRAINTS } },
    container: {
      image: CONTAINER_PRESETS[0].image,
      command: CONTAINER_PRESETS[0].command,
      tasks: "1",
      perGpu: "1",
      env: [],
      useGpu: true,
      gpu: { ...NO_GPU_CONSTRAINTS },
    },
    session: sessionFromPreset(SESSION_PRESETS[0]),
    distributed: distributedFromPreset(DISTRIBUTED_PRESETS[0]),
    unreal: {
      projectFile: "",
      map: "/Game/Maps/MainLevel",
      sequence: "/Game/Cinematics/Shot01",
      config: "/Game/Cinematics/MRQ_HighQuality",
      version: "",
      frames: "1-120",
      chunk: "10",
      video: { encode: false, fps: "24", crf: "18" },
    },
    unity: {
      projectDir: ".",
      executeMethod: "BuildScript.PerformBuild",
      buildTarget: "StandaloneLinux64",
      version: "",
      extraArgs: "",
      noGraphics: false,
      tasks: "1",
      perGpu: "1",
    },
  }
}

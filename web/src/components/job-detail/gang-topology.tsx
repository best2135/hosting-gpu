import { Crown, Cpu, Network, Server } from "lucide-react"
import { Link } from "react-router"
import { TaskStatusBadge } from "@/components/job-status-badge"
import { ReclaimCountdownBanner } from "@/components/reclaim-banner"
import { TaskProgressBar } from "@/components/task-progress-bar"
import { Section, surface } from "@/components/ui/section-card"
import type { Host } from "@/gen/Host"
import type { HostId } from "@/gen/HostId"
import type { Job } from "@/gen/Job"
import type { Task } from "@/gen/Task"
import type { TaskId } from "@/gen/TaskId"
import { cn } from "@/lib/utils"
import { taskProgressPct, taskProgressText } from "@/lib/workloads"

type RankTask = Task & { payload: Extract<Task["payload"], { engine: "distributed" }> }

function rankGpuSummary(task: RankTask, host: Host | undefined): string {
  if (!task.payload.use_gpu) return "CPU only"
  if (task.payload.whole_host) {
    const count = host?.spec.gpus.length ?? 0
    if (count > 1) return `All ${count} GPUs (${host?.spec.gpus[0]?.name ?? "GPU"})`
    if (count === 1) return host?.spec.gpus[0]?.name ?? "1 GPU"
    return "All GPUs"
  }
  if (task.gpu_index != null) {
    const gpu = host?.spec.gpus.find((g) => g.index === task.gpu_index)
    return gpu ? `GPU ${task.gpu_index} · ${gpu.name}` : `GPU ${task.gpu_index}`
  }
  return "GPU"
}

function EnvChip({ name, value }: { name: string; value: string | number }) {
  return (
    <span className="inline-flex items-center overflow-hidden rounded-md font-mono text-[11px] ring-1 ring-border ring-inset">
      <span className="bg-muted px-1.5 py-1 text-muted-foreground">{name}</span>
      <span className="px-1.5 py-1 font-medium text-foreground tabular">{value}</span>
    </span>
  )
}

export function GangTopology({
  job,
  tasks,
  selectedTaskId,
  onSelect,
  hostLabel,
  getHost,
}: {
  job: Job
  tasks: readonly Task[]
  selectedTaskId: TaskId | null
  onSelect: (id: TaskId) => void
  hostLabel: (id: HostId) => string
  getHost: (id: HostId) => Host | undefined
}) {
  if (job.spec.engine !== "distributed") return null

  const ranks = tasks
    .filter((t): t is RankTask => t.payload.engine === "distributed")
    .sort((a, b) => a.payload.node_rank - b.payload.node_rank)
  const master = ranks.find((t) => t.payload.node_rank === 0) ?? ranks[0]
  const masterAddr = master?.payload.master_addr?.trim() || ""
  const masterPort = master?.payload.master_port ?? job.spec.master_port
  const worldSize = master?.payload.world_size ?? job.spec.nodes

  return (
    <Section
      title={
        <span className="inline-flex items-center gap-2">
          <Network aria-hidden className="size-4 text-brand" />
          Distributed gang
        </span>
      }
      count={worldSize}
      action={
        <div className="flex flex-wrap items-center gap-1.5">
          <EnvChip name="MASTER_ADDR:MASTER_PORT" value={masterAddr ? `${masterAddr}:${masterPort}` : `pending:${masterPort}`} />
          <EnvChip name="WORLD_SIZE" value={worldSize} />
        </div>
      }
    >
      <div className="grid grid-cols-1 gap-3 sm:grid-cols-2 lg:grid-cols-3">
        {ranks.map((task) => {
          const rank = task.payload.node_rank
          const isMaster = rank === 0
          const selected = task.id === selectedTaskId
          const host = task.host ? getHost(task.host) : undefined
          return (
            <div
              key={task.id}
              role="button"
              tabIndex={0}
              aria-pressed={selected}
              onClick={() => onSelect(task.id)}
              onKeyDown={(event) => {
                if (event.key === "Enter" || event.key === " ") {
                  event.preventDefault()
                  onSelect(task.id)
                }
              }}
              className={cn(
                surface,
                "flex cursor-pointer flex-col gap-3 p-3.5 text-left transition-shadow outline-none focus-visible:ring-3 focus-visible:ring-ring/40",
                selected ? "bg-brand/5 ring-brand/50" : "hover:ring-foreground/20",
              )}
            >
              <div className="flex items-center justify-between gap-2">
                <span className="inline-flex items-center gap-2">
                  <span
                    className={cn(
                      "grid size-6 place-items-center rounded-md font-mono text-[11px] font-semibold tabular",
                      isMaster ? "bg-brand/15 text-brand" : "bg-muted text-muted-foreground",
                    )}
                  >
                    {rank}
                  </span>
                  <span className="text-xs font-semibold">{isMaster ? "Master" : `Rank ${rank}`}</span>
                  {isMaster && <Crown aria-hidden className="size-3.5 text-brand" />}
                </span>
                <TaskStatusBadge status={task.status} className="h-5 px-2 text-[11px]" />
              </div>

              <div className="flex flex-col gap-1 text-xs text-muted-foreground">
                <span className="flex items-center gap-1.5">
                  <Server aria-hidden className="size-3.5 shrink-0" />
                  {task.host ? (
                    <Link
                      to={`/hosts/${task.host}`}
                      onClick={(event) => event.stopPropagation()}
                      className="truncate font-medium text-foreground underline-offset-2 hover:underline"
                    >
                      {hostLabel(task.host)}
                    </Link>
                  ) : (
                    "Waiting for gang placement"
                  )}
                </span>
                <span className="flex items-center gap-1.5">
                  <Cpu aria-hidden className="size-3.5 shrink-0" />
                  <span className="truncate">{rankGpuSummary(task, host)}</span>
                </span>
              </div>

              <div className="flex items-center gap-2">
                <TaskProgressBar status={task.status} pct={taskProgressPct(task)} className="flex-1" />
                <span className="text-[11px] font-medium text-muted-foreground tabular">{taskProgressText(task)}</span>
              </div>

              {task.reclaim_deadline_at != null && (
                <ReclaimCountdownBanner
                  deadlineAt={task.reclaim_deadline_at}
                  hostLabel={task.host ? hostLabel(task.host) : undefined}
                  compact
                />
              )}
              {task.error && (
                <p className="truncate text-[11px] text-destructive" title={task.error}>
                  {task.error}
                </p>
              )}
            </div>
          )
        })}
      </div>
    </Section>
  )
}

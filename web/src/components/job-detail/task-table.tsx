import { ExternalLink, RotateCcw } from "lucide-react"
import { Link } from "react-router"
import { TaskStatusBadge } from "@/components/job-status-badge"
import { TaskProgressBar } from "@/components/task-progress-bar"
import { surface } from "@/components/ui/section-card"
import type { HostId } from "@/gen/HostId"
import type { Task } from "@/gen/Task"
import type { TaskId } from "@/gen/TaskId"
import { cn } from "@/lib/utils"
import { taskHasFrames, taskPayloadLabel, taskProgressPct, taskProgressText, taskReservesWholeHost } from "@/lib/workloads"

const chip = "rounded-md bg-muted px-1.5 py-0.5 font-mono text-[10px] text-muted-foreground"

export function TaskTable({
  tasks,
  selectedTaskId,
  onSelect,
  hostLabel,
}: {
  tasks: readonly Task[]
  selectedTaskId: TaskId | null
  onSelect: (id: TaskId) => void
  hostLabel: (id: HostId) => string
}) {
  const frameBased = tasks.some((t) => taskHasFrames(t.payload))

  return (
    <div className={cn(surface, "overflow-hidden")}>
      <div className="overflow-x-auto">
        <table className="w-full min-w-[680px] border-collapse text-left text-xs">
          <thead>
            <tr className="border-b bg-muted/40 text-[11px] font-medium text-muted-foreground">
              <th className="py-2 pr-3 pl-4 font-medium">Task</th>
              <th className="px-3 py-2 font-medium">{frameBased ? "Frames" : "Slice"}</th>
              <th className="px-3 py-2 font-medium">Status</th>
              <th className="px-3 py-2 font-medium">Host / GPU</th>
              <th className="px-3 py-2 font-medium">Attempt</th>
              <th className="px-3 py-2 font-medium">Progress</th>
              <th className="py-2 pr-4 pl-3 font-medium">Error</th>
            </tr>
          </thead>
          <tbody className="divide-y divide-border">
            {tasks.map((task) => {
              const selected = task.id === selectedTaskId
              const failedHosts = task.failed_on.map(hostLabel)
              return (
                <tr
                  key={task.id}
                  onClick={() => onSelect(task.id)}
                  className={cn(
                    "cursor-pointer transition-colors",
                    selected ? "bg-brand/6 shadow-[inset_2px_0_0_var(--brand)]" : "hover:bg-muted/40",
                  )}
                >
                  <td className="py-2.5 pr-3 pl-4 font-mono font-medium whitespace-nowrap">
                    <button
                      type="button"
                      onClick={(event) => {
                        event.stopPropagation()
                        onSelect(task.id)
                      }}
                      aria-pressed={selected}
                      aria-label={`Show log for task ${task.index}`}
                      className={cn(
                        "rounded px-1 py-0.5 outline-none focus-visible:ring-2 focus-visible:ring-ring",
                        selected && "text-brand",
                      )}
                    >
                      #{task.index}
                    </button>
                  </td>
                  <td className="px-3 py-2.5 font-mono whitespace-nowrap tabular">{taskPayloadLabel(task.payload)}</td>
                  <td className="px-3 py-2.5 whitespace-nowrap">
                    <div className="flex flex-wrap items-center gap-1.5">
                      <TaskStatusBadge status={task.status} className="h-5 px-2 text-[11px]" />
                      {task.endpoint_url && (
                        <a
                          href={task.endpoint_url}
                          target="_blank"
                          rel="noopener noreferrer"
                          onClick={(event) => event.stopPropagation()}
                          className="inline-flex items-center gap-1 rounded-md bg-brand/10 px-1.5 py-0.5 text-[10px] font-medium text-brand ring-1 ring-brand/25 ring-inset hover:bg-brand/15"
                        >
                          <ExternalLink aria-hidden className="size-2.5" />
                          Open
                        </a>
                      )}
                      {task.reclaim_deadline_at != null && (
                        <span className="rounded-md bg-status-paused/12 px-1.5 py-0.5 text-[10px] font-semibold text-status-paused-fg ring-1 ring-status-paused/30 ring-inset">
                          Reclaiming
                        </span>
                      )}
                    </div>
                  </td>
                  <td className="px-3 py-2.5 whitespace-nowrap">
                    {task.host ? (
                      <div className="flex flex-wrap items-center gap-1.5">
                        <Link
                          to={`/hosts/${task.host}`}
                          onClick={(event) => event.stopPropagation()}
                          className="font-medium text-foreground underline-offset-2 hover:underline"
                        >
                          {hostLabel(task.host)}
                        </Link>
                        {taskReservesWholeHost(task.payload) ? (
                          <span className={chip}>All GPUs</span>
                        ) : task.gpu_index != null ? (
                          <span className={chip}>GPU {task.gpu_index}</span>
                        ) : null}
                      </div>
                    ) : (
                      <span className="text-muted-foreground">—</span>
                    )}
                    {failedHosts.length > 0 && (
                      <p
                        className="mt-0.5 flex items-center gap-1 text-[11px] text-status-paused-fg"
                        title={`Failed on: ${failedHosts.join(", ")}`}
                      >
                        <RotateCcw aria-hidden className="size-3 shrink-0" />
                        retried after {failedHosts.join(", ")}
                      </p>
                    )}
                  </td>
                  <td className="px-3 py-2.5 whitespace-nowrap text-muted-foreground tabular">
                    {task.attempt}/{task.max_attempts}
                  </td>
                  <td className="px-3 py-2.5 whitespace-nowrap">
                    <div className="flex min-w-28 items-center gap-2">
                      <TaskProgressBar status={task.status} pct={taskProgressPct(task)} className="w-16" />
                      <span className="text-muted-foreground tabular">{taskProgressText(task)}</span>
                    </div>
                  </td>
                  <td className="max-w-xs py-2.5 pr-4 pl-3">
                    {task.error ? (
                      <span className="block truncate text-destructive" title={task.error}>
                        {task.error}
                      </span>
                    ) : (
                      <span className="text-muted-foreground">—</span>
                    )}
                  </td>
                </tr>
              )
            })}
          </tbody>
        </table>
      </div>
    </div>
  )
}

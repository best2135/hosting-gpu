import { Check, Copy, Download, LoaderCircle, Terminal } from "lucide-react"
import { useEffect, useRef, useState } from "react"
import { useDashboard } from "@/app/dashboard-context"
import { TaskStatusBadge } from "@/components/job-status-badge"
import { Button } from "@/components/ui/button"
import { Section } from "@/components/ui/section-card"
import { Switch } from "@/components/ui/switch"
import type { HostId } from "@/gen/HostId"
import type { Task } from "@/gen/Task"
import { cn } from "@/lib/utils"

function lineTone(line: string): string {
  if (/\b(error|failed|illegal address|out of memory)\b/i.test(line)) return "text-red-400"
  if (/\bwarn(ing)?\b/i.test(line)) return "text-amber-300"
  if (/\bsaved:/i.test(line) || /\bsucceeded\b/i.test(line)) return "text-emerald-400"
  if (/^PROGRESS:/.test(line)) return "text-fuchsia-300/80"
  return "text-terminal-foreground"
}

function LogPlaceholder({ icon, children }: { icon: React.ReactNode; children: React.ReactNode }) {
  return <div className="flex items-center gap-2 px-4 py-10 text-xs text-terminal-foreground/55 [&_svg]:size-4">{icon}{children}</div>
}

export function TaskLog({
  task,
  hostLabel,
  isSample = false,
}: {
  task: Task | null
  hostLabel: (id: HostId) => string
  isSample?: boolean
}) {
  const { jobs, ensureTaskLog } = useDashboard()
  const [follow, setFollow] = useState(true)
  const [copied, setCopied] = useState<"idle" | "copied" | "selected">("idle")
  const scrollerRef = useRef<HTMLDivElement>(null)

  const logEntry = task && !isSample ? jobs.taskLogs.get(task.id) : undefined
  const lines = logEntry?.lines ?? []

  useEffect(() => {
    if (!task || isSample) return
    ensureTaskLog(task.id)
  }, [task?.id, task?.attempt, isSample, ensureTaskLog, task])

  useEffect(() => {
    if (!follow || !scrollerRef.current) return
    scrollerRef.current.scrollTop = scrollerRef.current.scrollHeight
  }, [lines.length, follow, task?.id])

  const onScroll = () => {
    const el = scrollerRef.current
    if (!el) return
    const atBottom = el.scrollHeight - el.scrollTop - el.clientHeight < 28
    if (atBottom !== follow) setFollow(atBottom)
  }

  const flash = (state: "copied" | "selected") => {
    setCopied(state)
    setTimeout(() => setCopied("idle"), 1800)
  }

  // The Clipboard API needs a secure context; over plain HTTP on the tailnet, select the text instead.
  const copyLogs = () => {
    const selectAll = () => {
      const selection = window.getSelection()
      if (scrollerRef.current && selection) {
        selection.selectAllChildren(scrollerRef.current)
        flash("selected")
      }
    }
    if (!navigator.clipboard) return selectAll()
    navigator.clipboard.writeText(lines.join("\n")).then(() => flash("copied"), selectAll)
  }

  const downloadHref = lines.length > 0 ? `data:text/plain;charset=utf-8,${encodeURIComponent(lines.join("\n"))}` : undefined

  return (
    <Section
      title="Task log"
      action={
        task && (
          <div className="flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
            <span className="font-mono font-medium text-foreground">#{task.index}</span>
            <TaskStatusBadge status={task.status} className="h-5 px-2 text-[11px]" />
            {task.host && <span>{hostLabel(task.host)}</span>}
          </div>
        )
      }
    >
      <div className="overflow-hidden rounded-xl bg-terminal text-terminal-foreground shadow-sm ring-1 ring-black/10 dark:ring-white/8">
        <div className="flex items-center justify-between gap-2 border-b border-white/8 px-3 py-1.5">
          <span className="inline-flex items-center gap-1.5 font-mono text-[11px] text-terminal-foreground/60 tabular">
            <Terminal aria-hidden className="size-3.5" />
            {task ? `task-${task.index}.log · ${lines.length} ${lines.length === 1 ? "line" : "lines"}` : "no task selected"}
          </span>
          <div className="flex items-center gap-1">
            <span className="mr-1.5 inline-flex items-center gap-1.5 text-[11px] text-terminal-foreground/70">
              <Switch
                checked={follow}
                onCheckedChange={(next) => {
                  setFollow(next)
                  if (next && scrollerRef.current) scrollerRef.current.scrollTop = scrollerRef.current.scrollHeight
                }}
                className="bg-white/15"
                aria-label="Follow log tail"
              />
              <span aria-hidden>Follow</span>
            </span>
            <Button
              type="button"
              variant="ghost"
              size="xs"
              disabled={lines.length === 0}
              onClick={copyLogs}
              className="text-terminal-foreground/75 hover:bg-white/10 hover:text-terminal-foreground"
            >
              {copied === "copied" ? <Check data-icon="inline-start" className="text-emerald-400" /> : <Copy data-icon="inline-start" />}
              {copied === "copied" ? "Copied" : copied === "selected" ? "Press Ctrl+C" : "Copy"}
            </Button>
            {downloadHref && task && (
              <a
                href={downloadHref}
                download={`task-${task.index}.log`}
                aria-label="Download log"
                className="inline-grid size-6 place-items-center rounded-md text-terminal-foreground/75 hover:bg-white/10 hover:text-terminal-foreground"
              >
                <Download className="size-3.5" />
              </a>
            )}
          </div>
        </div>
        {!task ? (
          <LogPlaceholder icon={<Terminal />}>Select a task to stream its output.</LogPlaceholder>
        ) : logEntry?.loading && lines.length === 0 ? (
          <LogPlaceholder icon={<LoaderCircle className="animate-spin motion-reduce:animate-none" />}>
            Loading log for task #{task.index}…
          </LogPlaceholder>
        ) : lines.length === 0 ? (
          <LogPlaceholder icon={<Terminal />}>
            {task.status === "queued" ? "Waiting for a host to start this task…" : "No log lines recorded for this attempt yet."}
          </LogPlaceholder>
        ) : (
          <div
            ref={scrollerRef}
            onScroll={onScroll}
            className="max-h-96 overflow-y-auto py-2 font-mono text-xs leading-5"
          >
            {lines.map((line, index) => (
              <div key={index} className="flex hover:bg-white/4">
                <span aria-hidden className="w-12 shrink-0 pr-3 text-right text-terminal-foreground/30 select-none tabular">
                  {index + 1}
                </span>
                <span className={cn("min-w-0 flex-1 pr-4 whitespace-pre-wrap [overflow-wrap:anywhere]", lineTone(line))}>
                  {line}
                </span>
              </div>
            ))}
          </div>
        )}
      </div>
    </Section>
  )
}

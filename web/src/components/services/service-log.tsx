import { LoaderCircle, RefreshCw, Terminal } from "lucide-react"
import { useCallback, useEffect, useRef, useState } from "react"
import { Button } from "@/components/ui/button"
import { Section } from "@/components/ui/section-card"
import type { Service } from "@/gen/Service"
import { fetchServiceLogs, splitLogTimestamp } from "@/lib/services"
import { cn } from "@/lib/utils"

const TAIL = 500
const POLL_MS = 3_000
const LOG_TIME = new Intl.DateTimeFormat(undefined, { hour: "2-digit", minute: "2-digit", second: "2-digit", hourCycle: "h23" })

type LogState = { status: "loading" } | { status: "ok"; lines: string[] } | { status: "error"; message: string; lines: string[] }

function lineTone(text: string): string {
  if (/\b(error|exception|failed|fatal|panic)\b/i.test(text)) return "text-red-400"
  if (/\bwarn(ing)?\b/i.test(text)) return "text-amber-300"
  return "text-terminal-foreground"
}

/** The container's newest output, read from its host every few seconds while the service is up. */
export function ServiceLog({ service }: { service: Service }) {
  const [log, setLog] = useState<LogState>({ status: "loading" })
  const scrollerRef = useRef<HTMLDivElement>(null)
  const follow = useRef(true)
  const live = service.state !== "host_offline"

  const load = useCallback(
    (signal?: AbortSignal) =>
      fetchServiceLogs(service.id, TAIL, signal).then(
        (lines) => setLog({ status: "ok", lines }),
        (error: unknown) => {
          if (signal?.aborted) return
          const message = error instanceof Error ? error.message : String(error)
          setLog((previous) => ({ status: "error", message, lines: previous.status === "loading" ? [] : previous.lines }))
        },
      ),
    [service.id],
  )

  useEffect(() => {
    if (!live) return
    const controller = new AbortController()
    load(controller.signal)
    const timer = setInterval(() => load(controller.signal), POLL_MS)
    return () => {
      controller.abort()
      clearInterval(timer)
    }
  }, [live, load, service.revision])

  const lines = log.status === "loading" ? [] : log.lines
  useEffect(() => {
    const el = scrollerRef.current
    if (el && follow.current) el.scrollTop = el.scrollHeight
  }, [log])

  const onScroll = () => {
    const el = scrollerRef.current
    if (el) follow.current = el.scrollHeight - el.scrollTop - el.clientHeight < 28
  }

  return (
    <Section
      title="Logs"
      action={
        <Button variant="ghost" size="xs" onClick={() => load()} disabled={!live}>
          <RefreshCw data-icon="inline-start" />
          Refresh
        </Button>
      }
    >
      <div className="overflow-hidden rounded-xl bg-terminal text-terminal-foreground shadow-sm ring-1 ring-black/10 dark:ring-white/8">
        <div className="flex items-center justify-between gap-2 border-b border-white/8 px-3 py-1.5">
          <span className="inline-flex items-center gap-1.5 font-mono text-[11px] text-terminal-foreground/60 tabular">
            <Terminal aria-hidden className="size-3.5" />
            {service.name} · last {lines.length} {lines.length === 1 ? "line" : "lines"}
          </span>
          {log.status === "error" && <span className="truncate text-[11px] text-red-300">{log.message}</span>}
        </div>
        {!live ? (
          <p className="px-4 py-10 text-xs text-terminal-foreground/55">The host is offline, so its logs can't be read.</p>
        ) : log.status === "loading" ? (
          <p className="flex items-center gap-2 px-4 py-10 text-xs text-terminal-foreground/55">
            <LoaderCircle className="size-4 animate-spin motion-reduce:animate-none" />
            Reading logs from the host…
          </p>
        ) : lines.length === 0 ? (
          <p className="px-4 py-10 text-xs text-terminal-foreground/55">No output yet.</p>
        ) : (
          <div ref={scrollerRef} onScroll={onScroll} className="max-h-[28rem] overflow-y-auto py-2 font-mono text-xs leading-5">
            {lines.map((line, index) => {
              const { at, text } = splitLogTimestamp(line)
              return (
                <div key={index} className="flex hover:bg-white/4">
                  <span aria-hidden className="w-20 shrink-0 pr-3 text-right text-terminal-foreground/35 select-none tabular">
                    {at === null ? "" : LOG_TIME.format(at)}
                  </span>
                  <span className={cn("min-w-0 flex-1 pr-4 whitespace-pre-wrap [overflow-wrap:anywhere]", lineTone(text))}>{text}</span>
                </div>
              )
            })}
          </div>
        )}
      </div>
    </Section>
  )
}

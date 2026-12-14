import { Box, Clapperboard, Film, Globe, Layers, Network, Terminal } from "lucide-react"
import { WORKLOAD_META, type WorkloadEngine } from "@/lib/workloads"
import { cn } from "@/lib/utils"

const ENGINE_TONE: Record<WorkloadEngine, string> = {
  blender: "bg-orange-500/12 text-orange-700 ring-orange-500/25 dark:text-orange-300",
  command: "bg-emerald-500/12 text-emerald-700 ring-emerald-500/25 dark:text-emerald-300",
  powershell: "bg-sky-500/12 text-sky-700 ring-sky-500/25 dark:text-sky-300",
  container: "bg-sky-500/12 text-sky-700 ring-sky-500/25 dark:text-sky-300",
  unreal: "bg-rose-500/12 text-rose-700 ring-rose-500/25 dark:text-rose-300",
  unity: "bg-zinc-500/12 text-zinc-700 ring-zinc-500/25 dark:text-zinc-300",
  session: "bg-teal-500/12 text-teal-700 ring-teal-500/25 dark:text-teal-300",
  distributed: "bg-lime-500/12 text-lime-700 ring-lime-500/25 dark:text-lime-300",
}

export function WorkloadIcon({ engine, className }: { engine: WorkloadEngine; className?: string }) {
  const iconClass = cn("size-3.5 shrink-0", className)
  switch (engine) {
    case "blender":
      return <Clapperboard aria-hidden className={iconClass} />
    case "command":
    case "powershell":
      return <Terminal aria-hidden className={iconClass} />
    case "container":
      return <Box aria-hidden className={iconClass} />
    case "unreal":
      return <Film aria-hidden className={iconClass} />
    case "unity":
      return <Layers aria-hidden className={iconClass} />
    case "session":
      return <Globe aria-hidden className={iconClass} />
    case "distributed":
      return <Network aria-hidden className={iconClass} />
  }
}

export function WorkloadBadge({
  engine,
  className,
}: {
  engine: WorkloadEngine
  className?: string
}) {
  return (
    <span
      className={cn(
        "inline-flex h-5 items-center gap-1 rounded-full px-2 text-[11px] font-medium ring-1 ring-inset",
        ENGINE_TONE[engine],
        className,
      )}
    >
      <WorkloadIcon engine={engine} className="size-3" />
      {WORKLOAD_META[engine].shortLabel}
    </span>
  )
}

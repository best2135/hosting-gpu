import { WorkloadIcon } from "@/components/workload-badge"
import { cn } from "@/lib/utils"
import type { WorkloadEngine } from "@/lib/workloads"
import { WORKLOAD_GROUPS } from "./model"

export function WorkloadPicker({
  engine,
  onChange,
  disabled,
}: {
  engine: WorkloadEngine
  onChange: (next: WorkloadEngine) => void
  disabled: boolean
}) {
  return (
    <nav aria-label="Workload type" className="grid grid-cols-1 gap-4 lg:grid-cols-[4fr_3fr]">
      {WORKLOAD_GROUPS.map((group) => (
        <div key={group.id} role="group" aria-labelledby={`workload-group-${group.id}`} className="flex min-w-0 flex-col gap-2">
          <span
            id={`workload-group-${group.id}`}
            className="px-0.5 text-[11px] font-semibold tracking-wider text-muted-foreground uppercase"
          >
            {group.label}
          </span>
          <div
            className={cn(
              "grid gap-1 rounded-xl bg-muted/50 p-1 ring-1 ring-border ring-inset",
              group.tabs.length === 4 ? "grid-cols-2 sm:grid-cols-4" : "grid-cols-3",
            )}
          >
            {group.tabs.map((tab) => {
              const active = engine === tab.id
              return (
                <button
                  key={tab.id}
                  type="button"
                  aria-pressed={active}
                  disabled={disabled}
                  onClick={() => onChange(tab.id)}
                  className={cn(
                    "flex min-w-0 items-center gap-2 rounded-lg px-2 py-2 text-left transition-all outline-none focus-visible:ring-3 focus-visible:ring-ring/40 disabled:cursor-not-allowed disabled:opacity-60",
                    active
                      ? "bg-card text-foreground shadow-sm ring-1 ring-border"
                      : "text-muted-foreground hover:bg-card/60 hover:text-foreground",
                  )}
                >
                  <span
                    className={cn(
                      "grid size-7 shrink-0 place-items-center rounded-md transition-colors",
                      active ? "bg-brand/12 text-brand" : "bg-background/60 text-muted-foreground",
                    )}
                  >
                    <WorkloadIcon engine={tab.id} className="size-3.5" />
                  </span>
                  <span className="min-w-0">
                    <span className="block truncate text-xs font-semibold">{tab.label}</span>
                    <span className="hidden truncate text-[11px] text-muted-foreground md:block lg:max-xl:hidden">{tab.subtitle}</span>
                  </span>
                </button>
              )
            })}
          </div>
        </div>
      ))}
    </nav>
  )
}

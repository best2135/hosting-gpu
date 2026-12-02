import { Collapsible as CollapsiblePrimitive } from "@base-ui/react/collapsible"
import { ChevronRight } from "lucide-react"
import * as React from "react"
import { cn } from "cn"

/** A quiet disclosure for advanced settings: summary line closed, full controls open. */
function Disclosure({
  title,
  summary,
  defaultOpen = false,
  className,
  children,
}: {
  title: React.ReactNode
  summary?: React.ReactNode
  defaultOpen?: boolean
  className?: string
  children: React.ReactNode
}) {
  return (
    <CollapsiblePrimitive.Root defaultOpen={defaultOpen} className={cn("group/disclosure border-t border-border", className)}>
      <CollapsiblePrimitive.Trigger className="flex w-full items-center gap-2 py-3 text-left outline-none focus-visible:rounded-md focus-visible:ring-3 focus-visible:ring-ring/40">
        <ChevronRight
          aria-hidden
          className="size-3.5 shrink-0 text-muted-foreground transition-transform duration-150 group-data-open/disclosure:rotate-90"
        />
        <span className="text-xs font-semibold">{title}</span>
        {summary && <span className="ml-auto min-w-0 truncate text-[11px] text-muted-foreground">{summary}</span>}
      </CollapsiblePrimitive.Trigger>
      <CollapsiblePrimitive.Panel className="h-(--collapsible-panel-height) overflow-hidden transition-[height] duration-200 ease-out data-ending-style:h-0 data-starting-style:h-0">
        <div className="flex flex-col gap-4 pb-4 pl-5.5">{children}</div>
      </CollapsiblePrimitive.Panel>
    </CollapsiblePrimitive.Root>
  )
}

export { Disclosure }

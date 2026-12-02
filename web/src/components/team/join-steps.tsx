import type { ReactNode } from "react"
import { cn } from "@/lib/utils"

export type JoinStep = { title: ReactNode; body: ReactNode }

export function JoinSteps({ steps, className }: { steps: JoinStep[]; className?: string }) {
  return (
    <ol className={cn("flex flex-col gap-4", className)}>
      {steps.map((step, index) => (
        <li key={index} className="flex gap-3">
          <span
            aria-hidden
            className="grid size-6 shrink-0 place-items-center rounded-full bg-brand/12 text-xs font-semibold text-brand ring-1 ring-brand/25 ring-inset tabular"
          >
            {index + 1}
          </span>
          <div className="min-w-0 flex-1 pt-0.5 text-sm">
            <p className="font-medium">{step.title}</p>
            <div className="mt-1 text-muted-foreground [overflow-wrap:anywhere]">{step.body}</div>
          </div>
        </li>
      ))}
    </ol>
  )
}

export function ExternalLink({ href, children }: { href: string; children: ReactNode }) {
  return (
    <a
      href={href}
      target="_blank"
      rel="noreferrer"
      className="font-medium text-foreground underline decoration-border underline-offset-4 transition-colors hover:decoration-foreground"
    >
      {children}
    </a>
  )
}

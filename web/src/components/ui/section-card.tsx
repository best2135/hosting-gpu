import * as React from "react"
import { cn } from "cn"

/** The one raised-surface recipe: cards, panels, and list rows share it. */
const surface = "rounded-xl bg-card text-card-foreground ring-1 ring-border shadow-xs dark:shadow-none"

function SectionCard({
  title,
  description,
  action,
  icon,
  className,
  bodyClassName,
  children,
  ...props
}: Omit<React.ComponentProps<"section">, "title"> & {
  title?: React.ReactNode
  description?: React.ReactNode
  action?: React.ReactNode
  icon?: React.ReactNode
  bodyClassName?: string
}) {
  return (
    <section data-slot="section-card" className={cn(surface, "flex flex-col", className)} {...props}>
      {(title || action) && (
        <header className="flex flex-wrap items-start justify-between gap-3 px-4 pt-4 sm:px-5 sm:pt-5">
          <div className="flex min-w-0 items-start gap-2.5">
            {icon && (
              <span className="mt-px grid size-6 shrink-0 place-items-center rounded-md bg-muted text-muted-foreground [&_svg]:size-3.5">
                {icon}
              </span>
            )}
            <div className="min-w-0">
              {title && <h2 className="text-sm font-semibold tracking-tight">{title}</h2>}
              {description && <p className="mt-0.5 text-xs text-muted-foreground">{description}</p>}
            </div>
          </div>
          {action}
        </header>
      )}
      <div className={cn("flex flex-col gap-4 p-4 sm:p-5", (title || action) && "pt-3 sm:pt-4", bodyClassName)}>
        {children}
      </div>
    </section>
  )
}

/** An unboxed page section: a heading row (title, optional count and action) above free content. */
function Section({
  title,
  count,
  action,
  className,
  children,
}: {
  title: React.ReactNode
  count?: number
  action?: React.ReactNode
  className?: string
  children: React.ReactNode
}) {
  return (
    <section className={cn("flex flex-col gap-3", className)}>
      <div className="flex min-h-8 flex-wrap items-center justify-between gap-2">
        <h2 className="flex items-center gap-2 text-sm font-semibold tracking-tight">
          {title}
          {count !== undefined && (
            <span className="rounded-full bg-muted px-1.5 text-[11px] font-medium text-muted-foreground tabular">{count}</span>
          )}
        </h2>
        {action}
      </div>
      {children}
    </section>
  )
}

/** Page-level and panel-level emptiness, with an optional call to action. */
function EmptyState({
  icon,
  title,
  description,
  action,
  tone = "neutral",
  size = "default",
  className,
}: {
  icon: React.ReactNode
  title: React.ReactNode
  description?: React.ReactNode
  action?: React.ReactNode
  tone?: "neutral" | "brand" | "destructive"
  size?: "default" | "page"
  className?: string
}) {
  return (
    <div
      data-slot="empty-state"
      className={cn(
        "mx-auto flex max-w-xl flex-col items-center text-center animate-in fade-in-0 duration-300",
        size === "page" ? "gap-5 py-16 sm:py-24" : "gap-3 py-10",
        className,
      )}
    >
      <div
        className={cn(
          "grid place-items-center rounded-2xl ring-1 ring-inset",
          size === "page" ? "size-14 [&_svg]:size-7" : "size-10 [&_svg]:size-5",
          tone === "brand" && "bg-brand/12 text-brand ring-brand/25",
          tone === "destructive" && "bg-destructive/10 text-destructive ring-destructive/25",
          tone === "neutral" && "bg-muted text-muted-foreground ring-border",
        )}
      >
        {icon}
      </div>
      <div className="space-y-1.5">
        {size === "page" ? (
          <h1 className="text-2xl font-semibold tracking-tight text-balance">{title}</h1>
        ) : (
          <p className="text-sm font-medium">{title}</p>
        )}
        {description && <p className="text-sm text-balance text-muted-foreground">{description}</p>}
      </div>
      {action}
    </div>
  )
}

export { EmptyState, Section, SectionCard, surface }

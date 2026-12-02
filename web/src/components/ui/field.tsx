import * as React from "react"
import { cn } from "cn"
import { Switch } from "@/components/ui/switch"

/** Label, control, then either an error or a hint. Errors replace hints so the row height stays stable. */
function Field({
  label,
  htmlFor,
  hint,
  error,
  aside,
  optional,
  className,
  children,
}: {
  label: React.ReactNode
  htmlFor?: string
  hint?: React.ReactNode
  error?: React.ReactNode
  aside?: React.ReactNode
  optional?: boolean
  className?: string
  children: React.ReactNode
}) {
  const LabelTag = htmlFor ? "label" : "span"
  return (
    <div data-slot="field" className={cn("flex min-w-0 flex-col gap-1.5", className)}>
      <div className="flex min-h-4 items-baseline justify-between gap-2">
        <LabelTag htmlFor={htmlFor} className="text-xs font-medium text-foreground/80">
          {label}
          {optional && <span className="ml-1 font-normal text-muted-foreground">optional</span>}
        </LabelTag>
        {aside && <span className="text-[11px] text-muted-foreground tabular">{aside}</span>}
      </div>
      {children}
      {error ? (
        <p role="alert" className="text-xs text-destructive">
          {error}
        </p>
      ) : hint ? (
        <p className="text-xs text-muted-foreground">{hint}</p>
      ) : null}
    </div>
  )
}

function FieldGrid({ className, ...props }: React.ComponentProps<"div">) {
  return <div className={cn("grid grid-cols-1 gap-x-4 gap-y-4 sm:grid-cols-2", className)} {...props} />
}

/** A row whose whole surface toggles a Base UI switch. */
function SwitchField({
  id,
  checked,
  onCheckedChange,
  disabled,
  title,
  description,
  className,
}: {
  id: string
  checked: boolean
  onCheckedChange: (next: boolean) => void
  disabled?: boolean
  title: React.ReactNode
  description?: React.ReactNode
  className?: string
}) {
  return (
    <div
      data-slot="switch-field"
      data-disabled={disabled ? "" : undefined}
      className={cn(
        "flex items-start justify-between gap-4 py-3 data-disabled:opacity-60",
        className,
      )}
    >
      <div className="min-w-0">
        <label htmlFor={id} className="block cursor-pointer text-sm font-medium in-data-disabled:cursor-not-allowed">
          {title}
        </label>
        {description && <p className="mt-0.5 text-xs text-muted-foreground">{description}</p>}
      </div>
      <Switch
        id={id}
        checked={checked}
        disabled={disabled}
        onCheckedChange={(next) => onCheckedChange(next)}
        className="mt-0.5"
      />
    </div>
  )
}

export { Field, FieldGrid, SwitchField }

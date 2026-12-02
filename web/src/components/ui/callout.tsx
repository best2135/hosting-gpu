import { cva, type VariantProps } from "class-variance-authority"
import * as React from "react"
import { cn } from "cn"

const calloutVariants = cva(
  "flex items-start gap-2.5 rounded-lg px-3 py-2.5 text-xs ring-1 ring-inset [&>svg]:mt-px [&>svg]:size-4 [&>svg]:shrink-0",
  {
    variants: {
      tone: {
        neutral: "bg-muted/60 text-muted-foreground ring-border",
        success: "bg-status-idle/10 text-status-idle-fg ring-status-idle/25",
        warning: "bg-status-paused/10 text-status-paused-fg ring-status-paused/30",
        danger: "bg-destructive/10 text-destructive ring-destructive/25",
        brand: "bg-brand/8 text-foreground ring-brand/25 [&>svg]:text-brand",
      },
    },
    defaultVariants: { tone: "neutral" },
  },
)

function Callout({
  className,
  tone,
  icon,
  title,
  children,
  ...props
}: Omit<React.ComponentProps<"div">, "title"> &
  VariantProps<typeof calloutVariants> & { icon?: React.ReactNode; title?: React.ReactNode }) {
  return (
    <div data-slot="callout" className={cn(calloutVariants({ tone }), className)} {...props}>
      {icon}
      <div className="min-w-0 flex-1 [overflow-wrap:anywhere]">
        {title && <p className="font-semibold">{title}</p>}
        {children && <div className={cn(title && "mt-0.5 opacity-90")}>{children}</div>}
      </div>
    </div>
  )
}

export { Callout }

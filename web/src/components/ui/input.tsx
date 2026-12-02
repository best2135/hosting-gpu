import { Input as InputPrimitive } from "@base-ui/react/input"
import * as React from "react"
import { cn } from "cn"

const controlBase =
  "w-full min-w-0 rounded-lg border border-input bg-card text-sm shadow-xs transition-[color,box-shadow,border-color] outline-none placeholder:text-muted-foreground/80 focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/25 disabled:cursor-not-allowed disabled:opacity-50 aria-invalid:border-destructive/70 aria-invalid:ring-3 aria-invalid:ring-destructive/15 dark:bg-input/25 dark:shadow-none"

function Input({ className, type = "text", ...props }: InputPrimitive.Props) {
  return (
    <InputPrimitive
      data-slot="input"
      type={type}
      className={cn(controlBase, "h-9 px-3 [&[type=number]]:tabular-nums", className)}
      {...props}
    />
  )
}

function Textarea({ className, ...props }: React.ComponentProps<"textarea">) {
  return (
    <textarea
      data-slot="textarea"
      spellCheck={false}
      className={cn(controlBase, "min-h-20 resize-y px-3 py-2.5 font-mono text-xs leading-relaxed", className)}
      {...props}
    />
  )
}

function NativeSelect({ className, ...props }: React.ComponentProps<"select">) {
  return (
    <select
      data-slot="native-select"
      className={cn(
        controlBase,
        "h-9 appearance-none bg-[url(\"data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 16 16' fill='none' stroke='%23888' stroke-width='1.5'%3E%3Cpath d='m4 6 4 4 4-4'/%3E%3C/svg%3E\")] bg-[length:14px] bg-[right_0.6rem_center] bg-no-repeat pr-8 pl-3",
        className,
      )}
      {...props}
    />
  )
}

export { Input, NativeSelect, Textarea }

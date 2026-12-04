import { CopyButton } from "@/components/ui/copy-button"
import { cn } from "@/lib/utils"

/**
 * A copyable line of text. `command` renders it as a terminal line with a `$` prompt.
 * Over plain HTTP on the tailnet the Clipboard API is missing, so CopyButton falls back
 * to `execCommand("copy")`.
 */
export function CopyCommand({
  text,
  variant = "command",
  label = "Copy command",
  className,
}: {
  text: string
  variant?: "command" | "url"
  label?: string
  className?: string
}) {
  const command = variant === "command"
  return (
    <div
      className={cn(
        "flex w-full min-w-0 items-start gap-2 rounded-lg py-1.5 pr-1.5 pl-3 text-left ring-1 ring-border",
        command ? "bg-terminal text-terminal-foreground" : "bg-muted/50",
        className,
      )}
    >
      <code className="min-w-0 flex-1 py-1 font-mono text-xs leading-relaxed [overflow-wrap:anywhere] sm:text-sm">
        {command && <span className="text-terminal-foreground/50 select-none">$ </span>}
        {text}
      </code>
      <CopyButton
        value={text}
        size="icon-sm"
        title={label}
        className={cn("rounded-md data-[copied=true]:text-status-idle", command && "text-terminal-foreground/75 hover:bg-white/10 hover:text-terminal-foreground")}
      />
    </div>
  )
}

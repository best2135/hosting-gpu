import { Check, Copy } from "lucide-react"
import { useRef, useState } from "react"
import { Button } from "@/components/ui/button"
import { cn } from "@/lib/utils"

const COPY_SHORTCUT = /Mac|iPhone|iPad/.test(navigator.userAgent) ? "⌘C" : "Ctrl+C"

/**
 * A copyable line of text. `command` renders it as a terminal line with a `$` prompt.
 * The Clipboard API exists only in secure contexts, so over plain HTTP on the tailnet
 * the button selects the text and asks for the shortcut instead.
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
  const textRef = useRef<HTMLSpanElement>(null)
  const [copyState, setCopyState] = useState<"idle" | "copied" | "manual">("idle")

  const selectText = () => {
    const node = textRef.current
    const selection = window.getSelection()
    if (!node || !selection) return
    selection.selectAllChildren(node)
    setCopyState("manual")
  }
  const copy = () => {
    if (!navigator.clipboard) return selectText()
    navigator.clipboard.writeText(text).then(() => {
      setCopyState("copied")
      setTimeout(() => setCopyState("idle"), 1500)
    }, selectText)
  }
  const command = variant === "command"
  return (
    <div className={cn("flex w-full min-w-0 flex-col gap-1.5", className)}>
      <div
        className={cn(
          "flex w-full items-start gap-2 rounded-lg py-1.5 pr-1.5 pl-3 text-left ring-1 ring-border",
          command ? "bg-terminal text-terminal-foreground" : "bg-muted/50",
        )}
      >
        <code className="min-w-0 flex-1 py-1 font-mono text-xs leading-relaxed [overflow-wrap:anywhere] sm:text-sm">
          {command && <span className="text-terminal-foreground/50 select-none">$ </span>}
          <span ref={textRef}>{text}</span>
        </code>
        <Button
          variant="ghost"
          size="icon-sm"
          onClick={copy}
          aria-label={copyState === "copied" ? "Copied" : label}
          className={cn(command && "text-terminal-foreground/75 hover:bg-white/10 hover:text-terminal-foreground")}
        >
          {copyState === "copied" ? <Check className="text-status-idle" /> : <Copy />}
        </Button>
      </div>
      <p role="status" className="text-xs text-muted-foreground empty:hidden">
        {copyState === "manual" && `Press ${COPY_SHORTCUT} to copy`}
      </p>
    </div>
  )
}

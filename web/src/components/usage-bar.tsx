import { Progress, ProgressLabel } from "@/components/ui/progress"
import { cn } from "@/lib/utils"

export function UsageBar({ label, used, total, valueText, className }: { label: string; used: number; total: number; valueText: string; className?: string }) {
  const pct = total > 0 ? Math.min(100, (used / total) * 100) : 0
  return (
    <Progress value={pct} getAriaValueText={() => valueText} className={cn("gap-1.5 [&_[data-slot=progress-indicator]]:bg-brand [&_[data-slot=progress-track]]:h-1.5", className)}>
      <ProgressLabel className="text-xs font-medium text-muted-foreground">{label}</ProgressLabel>
      <span className="ml-auto text-xs font-medium tabular">{valueText}</span>
    </Progress>
  )
}

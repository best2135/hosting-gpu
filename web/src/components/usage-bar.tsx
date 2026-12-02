import { Progress, ProgressLabel } from "@/components/ui/progress"

export function UsageBar({ label, used, total, valueText }: { label: string; used: number; total: number; valueText: string }) {
  const pct = total > 0 ? Math.min(100, (used / total) * 100) : 0
  return (
    <Progress value={pct} getAriaValueText={() => valueText} className="gap-1.5 [&_[data-slot=progress-indicator]]:bg-brand [&_[data-slot=progress-track]]:h-1.5">
      <ProgressLabel className="text-xs font-medium text-muted-foreground">{label}</ProgressLabel>
      <span className="ml-auto text-xs font-medium tabular">{valueText}</span>
    </Progress>
  )
}

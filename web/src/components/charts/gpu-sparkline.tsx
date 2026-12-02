import { useId } from "react"
import { Area, AreaChart, YAxis } from "recharts"
import { ChartContainer, type ChartConfig } from "@/components/ui/chart"
import type { SparkPoint } from "@/lib/telemetry"

const config = { util: { label: "GPU", color: "var(--brand)" } } satisfies ChartConfig

/** Decorative: the card shows the value as text, so assistive tech and the tab order skip it. */
export function GpuSparkline({ data, muted }: { data: SparkPoint[]; muted?: boolean }) {
  const fillId = `spark-fill-${useId().replace(/:/g, "")}`
  return (
    <ChartContainer config={config} className="aspect-auto h-full w-full" aria-hidden>
      <AreaChart data={data} margin={{ top: 2, right: 0, bottom: 0, left: 0 }} accessibilityLayer={false}>
        <defs>
          <linearGradient id={fillId} x1="0" y1="0" x2="0" y2="1">
            <stop offset="0%" stopColor="var(--color-util)" stopOpacity={0.35} />
            <stop offset="100%" stopColor="var(--color-util)" stopOpacity={0} />
          </linearGradient>
        </defs>
        <YAxis hide domain={[0, 100]} />
        <Area
          dataKey="util"
          type="monotone"
          stroke={muted ? "var(--muted-foreground)" : "var(--color-util)"}
          strokeWidth={1.5}
          fill={muted ? "transparent" : `url(#${fillId})`}
          isAnimationActive={false}
          dot={false}
          activeDot={false}
        />
      </AreaChart>
    </ChartContainer>
  )
}

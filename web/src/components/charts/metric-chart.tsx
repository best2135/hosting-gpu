import { useId, useMemo } from "react"
import { Area, AreaChart, CartesianGrid, XAxis, YAxis } from "recharts"
import { ChartContainer, ChartTooltip, ChartTooltipContent, type ChartConfig } from "@/components/ui/chart"
import { formatClock } from "@/lib/format"
import { seriesColor, type Row, type Series } from "@/lib/series"

function formatLiveTime(unixMs: number): string {
  return new Date(unixMs).toLocaleTimeString(undefined, {
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
  })
}

function formatTooltipTime(unixMs: number, range: "live" | "day" | "week"): string {
  if (range === "live") return formatLiveTime(unixMs)
  return formatClock(unixMs, range === "week")
}

export function MetricChart({
  rows,
  series,
  domain,
  format,
  tick,
  range,
  muted = false,
}: {
  rows: Row[]
  series: Series[]
  domain: [number, number | "auto"]
  format: (value: number) => string
  tick: (value: number) => string
  range: "live" | "day" | "week"
  muted?: boolean
}) {
  const baseId = useId().replace(/:/g, "")

  const hasData = useMemo(
    () => rows.some((row) => series.some((s) => typeof row[s.key] === "number")),
    [rows, series],
  )

  const config = useMemo<ChartConfig>(() => {
    const entries: ChartConfig = {}
    series.forEach((s, index) => {
      entries[s.key] = { label: s.label, color: seriesColor(index, muted) }
    })
    return entries
  }, [series, muted])

  if (!hasData) {
    return (
      <div className="grid h-full w-full place-items-center rounded-md bg-muted/30 text-xs text-muted-foreground">
        Not reported
      </div>
    )
  }

  return (
    <ChartContainer config={config} className="aspect-auto h-full w-full">
      <AreaChart data={rows} margin={{ top: 8, right: 6, bottom: 0, left: 0 }}>
        <defs>
          {series.map((s, index) => (
            <linearGradient key={s.key} id={`${baseId}-${s.key}`} x1="0" y1="0" x2="0" y2="1">
              <stop
                offset="0%"
                stopColor={seriesColor(index, muted)}
                stopOpacity={muted ? 0 : series.length > 1 ? 0.2 : 0.3}
              />
              <stop offset="100%" stopColor={seriesColor(index, muted)} stopOpacity={0} />
            </linearGradient>
          ))}
        </defs>
        <CartesianGrid vertical={false} strokeDasharray="3 3" stroke="var(--border)" strokeOpacity={0.6} />
        <XAxis
          dataKey="at"
          type="number"
          scale="time"
          domain={["dataMin", "dataMax"]}
          hide={range === "live"}
          tickLine={false}
          axisLine={false}
          tickMargin={6}
          minTickGap={48}
          tickFormatter={(value: number) => formatClock(value, range === "week")}
        />
        <YAxis
          domain={domain}
          ticks={typeof domain[1] === "number" ? [domain[0], (domain[0] + domain[1]) / 2, domain[1]] : undefined}
          tickCount={3}
          width={56}
          tickLine={false}
          axisLine={false}
          tickFormatter={tick}
        />
        <ChartTooltip
          isAnimationActive={false}
          content={
            <ChartTooltipContent
              labelFormatter={(_, payload) => {
                const at = payload?.[0]?.payload?.at
                return typeof at === "number" ? formatTooltipTime(at, range) : ""
              }}
              formatter={(value, name) => {
                const label = config[String(name)]?.label ?? String(name)
                const color = config[String(name)]?.color
                return (
                  <div className="flex flex-1 items-center justify-between gap-4">
                    <span className="flex items-center gap-1.5 text-muted-foreground">
                      <span
                        className="size-2 shrink-0 rounded-[2px]"
                        style={{ backgroundColor: color }}
                      />
                      {label}
                    </span>
                    <span className="font-mono font-medium text-foreground tabular-nums">
                      {typeof value === "number" ? format(value) : String(value)}
                    </span>
                  </div>
                )
              }}
            />
          }
        />
        {series.map((s, index) => (
          <Area
            key={s.key}
            dataKey={s.key}
            type="monotone"
            stroke={seriesColor(index, muted)}
            strokeWidth={1.5}
            fill={muted ? "transparent" : `url(#${baseId}-${s.key})`}
            connectNulls={false}
            isAnimationActive={false}
            dot={false}
            activeDot={{ r: 3, strokeWidth: 0 }}
          />
        ))}
      </AreaChart>
    </ChartContainer>
  )
}

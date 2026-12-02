const BYTE_UNITS = ["B", "KiB", "MiB", "GiB", "TiB", "PiB"]

export function formatBytes(bytes: number, fractionDigits = 1): string {
  let value = bytes
  let unit = 0
  while (Math.abs(value) >= 1024 && unit < BYTE_UNITS.length - 1) {
    value /= 1024
    unit += 1
  }
  const digits = unit === 0 || value >= 100 ? 0 : fractionDigits
  return `${value.toFixed(digits)} ${BYTE_UNITS[unit]}`
}

export function formatRate(bytesPerSecond: number): string {
  return `${formatBytes(bytesPerSecond)}/s`
}

export function formatWatts(watts: number | null | undefined): string {
  return watts == null ? "—" : `${Math.round(watts)} W`
}

export function formatTemp(celsius: number | null | undefined): string {
  return celsius == null ? "—" : `${Math.round(celsius)} °C`
}

export function formatPct(pct: number | null | undefined): string {
  return pct == null ? "—" : `${Math.round(pct)}%`
}

export function formatMhz(mhz: number | null | undefined): string {
  return mhz == null ? "—" : mhz >= 1000 ? `${(mhz / 1000).toFixed(2)} GHz` : `${mhz} MHz`
}

const relative = new Intl.RelativeTimeFormat(undefined, { numeric: "auto" })

export function formatAgo(unixMs: number, now = Date.now()): string {
  const seconds = Math.round((unixMs - now) / 1000)
  if (Math.abs(seconds) < 60) return relative.format(seconds, "second")
  const minutes = Math.round(seconds / 60)
  if (Math.abs(minutes) < 60) return relative.format(minutes, "minute")
  const hours = Math.round(minutes / 60)
  if (Math.abs(hours) < 24) return relative.format(hours, "hour")
  return relative.format(Math.round(hours / 24), "day")
}

export function formatClock(unixMs: number, withDay = false): string {
  return new Date(unixMs).toLocaleString(undefined, {
    weekday: withDay ? "short" : undefined,
    hour: "2-digit",
    minute: "2-digit",
  })
}

export function formatDuration(ms: number): string {
  const totalSeconds = Math.max(0, Math.round(ms / 1000))
  if (totalSeconds < 60) return `${totalSeconds}s`
  const hours = Math.floor(totalSeconds / 3600)
  const minutes = Math.floor((totalSeconds % 3600) / 60)
  const seconds = totalSeconds % 60
  if (hours > 0) return minutes > 0 ? `${hours}h ${minutes}m` : `${hours}h`
  return seconds > 0 ? `${minutes}m ${seconds}s` : `${minutes}m`
}

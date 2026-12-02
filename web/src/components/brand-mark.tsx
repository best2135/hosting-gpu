import { cn } from "@/lib/utils"

/** The geometric GPU-die mark. Served from /icon.svg so the favicon, header, and README share one file. */
export function BrandMark({ className }: { className?: string }) {
  return <img src="/icon.svg" alt="" width={28} height={28} draggable={false} className={cn("size-7 shrink-0 select-none", className)} />
}

import { useState } from "react"
import { initials } from "@/lib/team"
import { cn } from "@/lib/utils"

const TONES = [
  "bg-brand/12 text-brand",
  "bg-status-busy/15 text-status-busy-fg",
  "bg-status-idle/15 text-status-idle-fg",
  "bg-status-paused/18 text-status-paused-fg",
]

function toneFor(login: string): string {
  let hash = 0
  for (const char of login) hash = (hash * 31 + char.charCodeAt(0)) | 0
  return TONES[Math.abs(hash) % TONES.length]
}

/** A Tailscale profile picture, or the person's initials when there is none or it fails to load. */
export function MemberAvatar({
  login,
  name,
  src,
  className,
}: {
  login: string
  name: string
  src: string | null
  className?: string
}) {
  const [failed, setFailed] = useState<string | null>(null)
  const showImage = src !== null && failed !== src
  return (
    <span
      className={cn(
        "relative grid size-10 shrink-0 place-items-center overflow-hidden rounded-full text-sm font-semibold ring-1 ring-border select-none",
        !showImage && toneFor(login),
        className,
      )}
    >
      {showImage ? (
        <img
          src={src}
          alt=""
          referrerPolicy="no-referrer"
          draggable={false}
          onError={() => setFailed(src)}
          className="size-full object-cover"
        />
      ) : (
        <span aria-hidden>{initials(name)}</span>
      )}
    </span>
  )
}

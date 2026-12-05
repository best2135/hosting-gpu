import { ExternalLink, LoaderCircle } from "lucide-react"
import { Button, buttonVariants } from "@/components/ui/button"

/** "Open Session" once the proxy endpoint exists, a disabled "Starting container…" before that. */
export function SessionOpenButton({ url, size = "default" }: { url: string | null | undefined; size?: "default" | "sm" }) {
  if (url) {
    return (
      <a href={url} target="_blank" rel="noopener noreferrer" className={buttonVariants({ variant: "brand", size })}>
        <ExternalLink data-icon="inline-start" />
        Open Session
      </a>
    )
  }
  return (
    <Button type="button" variant="secondary" size={size} disabled focusableWhenDisabled>
      <LoaderCircle data-icon="inline-start" className="animate-spin motion-reduce:animate-none" />
      Starting container…
    </Button>
  )
}

import type { Host } from "@/gen/Host"
import type { AgentUpdate } from "@/gen/AgentUpdate"

const labels: Record<AgentUpdate, string> = {
  unknown: "Update status unknown",
  current: "Up to date",
  pending: "Waiting for idle",
  updating: "Updating",
  failed: "Update failed",
  manual: "Manual update required",
}

export function AgentBuild({ host }: { host: Host }) {
  const build = host.spec.build
  return (
    <p className="text-xs text-muted-foreground" title={build ? `${build.target} · ${build.sha256}` : undefined}>
      Agent v{host.spec.agent_version}{build ? ` · ${build.sha256.slice(0, 8)}` : ""} · {labels[host.update ?? "unknown"]}
    </p>
  )
}

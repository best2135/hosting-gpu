import { useState } from "react"
import { useDashboard } from "@/app/dashboard-context"
import { CopyCommand } from "@/components/copy-command"
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs"
import type { AgentBuild } from "@/gen/AgentBuild"
import type { AgentOs } from "@/gen/AgentOs"
import { detectedOs, INSTALL_OSES, initialOs, installCommand } from "@/lib/agent-install"
import { useJson } from "@/lib/api"
import { agentSocketUrl, coordinatorHttpUrl, REPO_URL } from "@/lib/coordinator-url"
import { cn } from "@/lib/utils"

const WHERE_IT_GOES: Record<AgentOs, string> = {
  linux: "Installs to ~/.local/bin and runs as a systemd user service, so it starts again after a reboot.",
  macos: "Installs to ~/.local/bin and runs as a launchd agent, so it starts again after a reboot.",
  windows: "Run it in PowerShell. Installs to %LOCALAPPDATA%\\hosting-gpu and starts at every sign-in.",
}

/**
 * How to share a GPU: a one-line installer per OS this coordinator has a build for. Without any build (or on a
 * coordinator too old to list them) it falls back to building the agent from source.
 */
export function AgentInstall({ className }: { className?: string }) {
  const { coordinator } = useDashboard()
  const { remote } = useJson<AgentBuild[]>("/api/agent/builds")
  if (remote.status === "loading") {
    return <div aria-busy className={cn("h-24 animate-pulse rounded-lg bg-muted", className)} />
  }
  const builds = remote.status === "ok" ? remote.data : []
  const first = initialOs(builds, detectedOs())
  if (!first) {
    return (
      <div className={cn("flex flex-col gap-3 text-left", className)}>
        <CopyCommand text={`git clone ${REPO_URL}`} />
        <CopyCommand text="cd hosting-gpu && cargo install --path crates/agent" />
        <CopyCommand text={`hosting-gpu-agent run --coordinator ${agentSocketUrl(coordinator)}`} />
        <p className="text-xs text-muted-foreground">
          This coordinator has no prebuilt agents yet, so this builds one from source. Its owner can offer a one-line
          install instead by running <code className="font-mono">scripts/build-agent.sh</code>.
        </p>
      </div>
    )
  }
  const url = coordinatorHttpUrl(coordinator)
  return (
    <InstallTabs
      key={first}
      first={first}
      available={new Set(builds.map((build) => build.os))}
      command={(os) => installCommand(os, url)}
      notes={WHERE_IT_GOES}
      className={className}
    />
  )
}

/** One copyable command per OS, with a note under it. OSes without a build show as disabled tabs. */
export function InstallTabs({
  first,
  available,
  command,
  notes,
  className,
}: {
  first: AgentOs
  available: ReadonlySet<AgentOs>
  command: (os: AgentOs) => string
  notes: Record<AgentOs, string>
  className?: string
}) {
  const [os, setOs] = useState<AgentOs>(first)
  return (
    <Tabs value={os} onValueChange={(value) => setOs(value as AgentOs)} className={cn("text-left", className)}>
      <TabsList>
        {INSTALL_OSES.map(({ os, label }) => (
          <TabsTrigger
            key={os}
            value={os}
            disabled={!available.has(os)}
            title={available.has(os) ? undefined : `No ${label} build on this coordinator yet`}
            className="px-3"
          >
            {label}
          </TabsTrigger>
        ))}
      </TabsList>
      {INSTALL_OSES.filter(({ os }) => available.has(os)).map(({ os }) => (
        <TabsContent key={os} value={os} className="flex flex-col gap-2">
          <CopyCommand text={command(os)} />
          <p className="text-xs text-muted-foreground">{notes[os]}</p>
        </TabsContent>
      ))}
    </Tabs>
  )
}

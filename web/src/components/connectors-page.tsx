import { Bot, Check, Clapperboard, Copy, Download, Film, Layers, Plug, Smartphone, Terminal } from "lucide-react"
import { useMemo, useState } from "react"
import { Link } from "react-router"
import { encode as encodeQr } from "uqr"
import { useDashboard } from "@/app/dashboard-context"
import { Button, buttonVariants } from "@/components/ui/button"
import { surface } from "@/components/ui/section-card"
import { InstallTabs } from "@/components/team/agent-install"
import type { AgentBuild } from "@/gen/AgentBuild"
import type { AgentOs } from "@/gen/AgentOs"
import type { AndroidBuild } from "@/gen/AndroidBuild"
import { detectedOs, initialOs, mcpInstallCommand } from "@/lib/agent-install"
import { useJson } from "@/lib/api"
import { coordinatorHttpUrl, phoneCoordinatorHttpUrl } from "@/lib/coordinator-url"
import { formatBytes } from "@/lib/format"
import { cn } from "@/lib/utils"

type ConnectorSpec = {
  id: string
  name: string
  subtitle: string
  compatibility: string
  filename: string
  href: string
  icon: "blender" | "unity" | "unreal"
  steps: string[]
  snippet?: { label: string; code: (origin: string) => string }
}

const CONNECTORS: ConnectorSpec[] = [
  {
    id: "blender",
    name: "Blender Add-on",
    subtitle: "Submit directly from Render Properties with automatic asset packing and SHA-256 deduplication.",
    compatibility: "Blender 4.x & 5.x",
    filename: "hosting_gpu_addon.py",
    href: "/downloads/hosting_gpu_addon.py",
    icon: "blender",
    steps: [
      "Download hosting_gpu_addon.py using the button below.",
      "In Blender, open Edit -> Preferences -> Add-ons -> Install from Disk… and choose hosting_gpu_addon.py.",
      "Enable \"hosting-gpu Render Farm\" in the Add-ons list.",
      "Open Render Properties -> hosting-gpu Farm, paste your Coordinator URL, and click Submit to hosting-gpu.",
    ],
  },
  {
    id: "unity",
    name: "Unity Editor Submitter",
    subtitle: "Hash and upload Assets/, ProjectSettings/, and Packages/ to trigger headless -batchmode builds.",
    compatibility: "Unity 2022.3+ / Unity 6",
    filename: "HostingGpuSubmitter.cs",
    href: "/downloads/HostingGpuSubmitter.cs",
    icon: "unity",
    steps: [
      "Download HostingGpuSubmitter.cs and place it inside Assets/Editor/ in your Unity project.",
      "Wait for Unity to compile scripts, then open Tools -> hosting-gpu -> Submit Job.",
      "Paste your Coordinator URL, set your -executeMethod (e.g. BuildScript.PerformBuild) and optional Build Target.",
      "Click Submit Job to Farm — unchanged assets are automatically skipped via SHA-256 deduplication.",
    ],
  },
  {
    id: "unreal",
    name: "Unreal Engine 5 MRQ Script",
    subtitle: "Dispatch distributed Movie Render Queue frame chunks directly from the UE5 Editor Python environment.",
    compatibility: "Unreal Engine 5.3 – 5.5+",
    filename: "hosting_gpu_ue5.py",
    href: "/downloads/hosting_gpu_ue5.py",
    icon: "unreal",
    steps: [
      "Ensure the Python Editor Script Plugin and Movie Render Queue plugins are enabled in your UE5 project.",
      "Download hosting_gpu_ue5.py into your project's Content/Python/ folder.",
      "Run the snippet below in Output Log (Python) or bind it to an Editor Utility Widget button.",
    ],
    snippet: {
      label: "UE5 Python Console",
      code: (origin) =>
        `import hosting_gpu_ue5\nhosting_gpu_ue5.submit_mrq_job(\n    coordinator_url="${origin}",\n    sequence="/Game/Cinematics/Shot01",\n    config="/Game/Cinematics/MRQ_HighQuality",\n    frames="1-120",\n    chunk_size=10,\n)`,
    },
  },
]

function ConnectorIcon({ kind }: { kind: ConnectorSpec["icon"] }) {
  switch (kind) {
    case "blender":
      return <Clapperboard aria-hidden className="size-5" />
    case "unity":
      return <Layers aria-hidden className="size-5" />
    case "unreal":
      return <Film aria-hidden className="size-5" />
  }
}

function CopyButton({ value, label = "Copy", tone = "default" }: { value: string; label?: string; tone?: "default" | "terminal" }) {
  const [copied, setCopied] = useState(false)

  const onCopy = () => {
    navigator.clipboard?.writeText(value).then(
      () => {
        setCopied(true)
        setTimeout(() => setCopied(false), 1800)
      },
      () => {},
    )
  }

  return (
    <Button
      type="button"
      variant={tone === "terminal" ? "ghost" : "outline"}
      size={tone === "terminal" ? "xs" : "sm"}
      onClick={onCopy}
      className={cn(tone === "terminal" && "text-terminal-foreground/75 hover:bg-white/10 hover:text-terminal-foreground")}
    >
      {copied ? <Check data-icon="inline-start" className="text-status-idle" /> : <Copy data-icon="inline-start" />}
      {copied ? "Copied" : label}
    </Button>
  )
}

const MCP_NOTES: Record<AgentOs, string> = {
  linux:
    "Installs hosting-gpu to ~/.local/bin, then registers its MCP server with Claude Code, Codex and Antigravity if they're installed. Run it again to update.",
  macos:
    "Installs hosting-gpu to ~/.local/bin, then registers its MCP server with Claude Code, Codex and Antigravity if they're installed. Run it again to update.",
  windows:
    "Run it in PowerShell. Installs hosting-gpu to %LOCALAPPDATA%\\hosting-gpu, then registers its MCP server with Claude Code, Codex and Antigravity if they're installed. Run it again to update.",
}

/** The one-line install for the `hosting-gpu` CLI and MCP server, so AI agents can use this farm's GPUs. */
function McpInstall({ coordinatorUrl }: { coordinatorUrl: string }) {
  const { remote } = useJson<AgentBuild[]>("/api/cli/builds")
  const builds = remote.status === "ok" ? remote.data : []
  const first = initialOs(builds, detectedOs())

  return (
    <section className={cn(surface, "flex flex-col gap-4 p-5 lg:flex-row lg:gap-8")}>
      <div className="flex shrink-0 items-start gap-3 lg:w-72">
        <div className="grid size-10 shrink-0 place-items-center rounded-xl bg-muted text-foreground ring-1 ring-border ring-inset">
          <Bot aria-hidden className="size-5" />
        </div>
        <div className="min-w-0">
          <h2 className="text-[15px] font-semibold tracking-tight">AI agents (MCP)</h2>
          <p className="mt-0.5 text-[11px] font-medium text-muted-foreground">Claude Code, Codex, Antigravity</p>
          <p className="mt-2 text-xs leading-relaxed text-muted-foreground">
            Lets an agent list hosts, run scripts and containers, start sessions and render on this farm. After installing,
            start a new session and ask it which GPUs are free.
          </p>
        </div>
      </div>
      <div className="min-w-0 flex-1">
        {remote.status === "loading" ? (
          <div aria-busy className="h-24 animate-pulse rounded-lg bg-muted" />
        ) : first ? (
          <InstallTabs
            key={first}
            first={first}
            available={new Set(builds.map((build) => build.os))}
            command={(os) => mcpInstallCommand(os, coordinatorUrl)}
            notes={MCP_NOTES}
          />
        ) : (
          <p className="text-xs leading-relaxed text-muted-foreground">
            This coordinator has no prebuilt CLI yet. Its owner can offer a one-line install by running{" "}
            <code className="font-mono">scripts/build-agent.sh</code>, or build it from a checkout with{" "}
            <code className="font-mono">cargo install --path crates/cli</code> and register{" "}
            <code className="font-mono">hosting-gpu mcp</code> as a stdio MCP server.
          </p>
        )}
      </div>
    </section>
  )
}

const APK_PATH = "/download/android/hosting-gpu.apk"

function QrCodeSvg({ value, label }: { value: string; label: string }) {
  const { size, path } = useMemo(() => {
    const qr = encodeQr(value, { ecc: "M", border: 2 })
    const segments: string[] = []
    for (let y = 0; y < qr.size; y++) {
      for (let x = 0; x < qr.size; x++) {
        if (qr.data[y][x]) segments.push(`M${x},${y}h1v1h-1z`)
      }
    }
    return { size: qr.size, path: segments.join("") }
  }, [value])

  return (
    <div className="flex flex-col items-center gap-2 rounded-xl bg-white p-2.5 text-zinc-950 shadow-xs ring-1 ring-border">
      <svg
        role="img"
        aria-label={label}
        viewBox={`0 0 ${size} ${size}`}
        className="size-36"
        shapeRendering="crispEdges"
      >
        <path d={path} fill="currentColor" />
      </svg>
      <span className="text-[11px] font-medium text-zinc-600">Scan to download APK</span>
    </div>
  )
}

/** A value to type or paste on the phone, with a copy button. */
function CopyField({ value }: { value: string }) {
  return (
    <div className="mt-2 flex items-center justify-between gap-2 rounded-lg bg-muted/50 py-1 pr-1 pl-3 ring-1 ring-border ring-inset">
      <span className="min-w-0 truncate font-mono text-[11px] text-foreground">{value}</span>
      <CopyButton value={value} />
    </div>
  )
}

/** The Android app, sideloaded from this coordinator over the tailnet. */
function PhoneApp({ coordinatorUrl, phoneUrl }: { coordinatorUrl: string; phoneUrl: string }) {
  const { remote } = useJson<AndroidBuild | null>("/api/android/build")
  const apk = remote.status === "ok" ? remote.data : null
  const apkDownloadUrl = `${phoneUrl}${APK_PATH}`
  const steps = [
    {
      text: "On the phone, open Tailscale and connect to this tailnet. The app reaches the farm only while it is on.",
    },
    {
      text: "Scan the QR code with your phone camera, or tap Download APK if you are reading this on the phone.",
      copy: apkDownloadUrl,
    },
    { text: "Open hosting-gpu.apk. When Android asks, allow your browser to install unknown apps, then tap Install." },
    { text: "Open hosting-gpu, paste this into Coordinator URL, and tap Save.", copy: coordinatorUrl },
  ]

  return (
    <section className={cn(surface, "flex flex-col gap-4 p-5 lg:flex-row lg:gap-8")}>
      <div className="flex shrink-0 items-start gap-3 lg:w-72">
        <div className="grid size-10 shrink-0 place-items-center rounded-xl bg-muted text-foreground ring-1 ring-border ring-inset">
          <Smartphone aria-hidden className="size-5" />
        </div>
        <div className="min-w-0">
          <h2 className="text-[15px] font-semibold tracking-tight">Phone app</h2>
          <p className="mt-0.5 text-[11px] font-medium text-muted-foreground">Android 8.0+</p>
          <p className="mt-2 text-xs leading-relaxed text-muted-foreground">
            Watch hosts and jobs from your phone. Installed straight from this coordinator, not an app store.
          </p>
          {apk && (
            <div className="mt-4 flex flex-wrap items-center gap-x-3 gap-y-2">
              <a href={APK_PATH} download="hosting-gpu.apk" className={buttonVariants({ variant: "brand", size: "sm" })}>
                <Download data-icon="inline-start" />
                Download APK
              </a>
              <span className="font-mono text-[11px] text-muted-foreground tabular">
                {formatBytes(apk.size_bytes)}
                {apk.modified_at > 0 && ` · ${new Date(apk.modified_at).toLocaleDateString(undefined, { dateStyle: "medium" })}`}
              </span>
            </div>
          )}
        </div>
      </div>
      <div className="min-w-0 flex-1">
        {remote.status === "loading" ? (
          <div aria-busy className="h-24 animate-pulse rounded-lg bg-muted" />
        ) : apk ? (
          <div className="flex flex-col gap-5 sm:flex-row sm:items-start">
            <ol className="flex min-w-0 flex-1 flex-col gap-3 text-xs">
              {steps.map((step, index) => (
                <li key={step.text} className="relative flex items-start gap-2.5">
                  {index < steps.length - 1 && (
                    <span aria-hidden className="absolute top-5 bottom-[-0.75rem] left-[9px] w-px bg-border" />
                  )}
                  <span className="relative grid size-[19px] shrink-0 place-items-center rounded-full bg-card font-mono text-[10px] font-semibold text-muted-foreground ring-1 ring-border tabular">
                    {index + 1}
                  </span>
                  <div className="min-w-0 flex-1 pt-px">
                    <p className="leading-relaxed text-foreground/85">{step.text}</p>
                    {step.copy && <CopyField value={step.copy} />}
                  </div>
                </li>
              ))}
            </ol>
            <div className="shrink-0 self-start">
              <QrCodeSvg value={apkDownloadUrl} label={`QR code for ${apkDownloadUrl}`} />
            </div>
          </div>
        ) : (
          <p className="text-xs leading-relaxed text-muted-foreground">
            This coordinator has no Android app yet. Its owner can publish the latest build from CI by running{" "}
            <code className="font-mono">scripts/fetch-agent-builds.sh --android</code>.
          </p>
        )}
      </div>
    </section>
  )
}

export function ConnectorsPage() {
  const coordinator = useDashboard().coordinator
  const coordinatorUrl = coordinatorHttpUrl(coordinator)
  const phoneUrl = phoneCoordinatorHttpUrl(coordinator)

  return (
    <div className="flex flex-col gap-6">
      <div className="flex flex-col gap-3 sm:flex-row sm:items-end sm:justify-between">
        <div>
          <h1 className="text-2xl font-semibold tracking-tight">Connectors</h1>
          <p className="mt-1 text-sm text-muted-foreground">
            Native submitters for Blender, Unity, and Unreal Engine 5, an MCP server for AI agents, and an Android app
            for this farm.
          </p>
        </div>
        <Link to="/jobs/new" className={buttonVariants({ variant: "outline" })}>
          Open web submitter
        </Link>
      </div>

      <div className={cn(surface, "flex flex-col gap-3 p-4 sm:flex-row sm:items-center sm:justify-between")}>
        <div className="flex min-w-0 items-center gap-3">
          <div className="grid size-9 shrink-0 place-items-center rounded-lg bg-brand/12 text-brand">
            <Plug aria-hidden className="size-4" />
          </div>
          <div className="min-w-0">
            <p className="text-xs text-muted-foreground">Coordinator URL, paste into any connector</p>
            <p className="mt-0.5 truncate font-mono text-sm font-semibold">{coordinatorUrl}</p>
          </div>
        </div>
        <CopyButton value={coordinatorUrl} label="Copy URL" />
      </div>

      <div className="grid grid-cols-1 gap-4 lg:grid-cols-3">
        {CONNECTORS.map((connector) => {
          const snippetText = connector.snippet?.code(coordinatorUrl)
          return (
            <section key={connector.id} className={cn(surface, "flex flex-col overflow-hidden")}>
              <header className="flex items-start gap-3 p-5 pb-4">
                <div className="grid size-10 shrink-0 place-items-center rounded-xl bg-muted text-foreground ring-1 ring-border ring-inset">
                  <ConnectorIcon kind={connector.icon} />
                </div>
                <div className="min-w-0">
                  <h2 className="text-[15px] font-semibold tracking-tight">{connector.name}</h2>
                  <p className="mt-0.5 text-[11px] font-medium text-muted-foreground">{connector.compatibility}</p>
                </div>
              </header>
              <p className="px-5 text-xs leading-relaxed text-muted-foreground">{connector.subtitle}</p>

              <ol className="relative mx-5 mt-4 flex flex-1 flex-col gap-3 text-xs">
                {connector.steps.map((step, index) => (
                  <li key={step} className="relative flex items-start gap-2.5">
                    {index < connector.steps.length - 1 && (
                      <span aria-hidden className="absolute top-5 bottom-[-0.75rem] left-[9px] w-px bg-border" />
                    )}
                    <span className="relative grid size-[19px] shrink-0 place-items-center rounded-full bg-card font-mono text-[10px] font-semibold text-muted-foreground ring-1 ring-border tabular">
                      {index + 1}
                    </span>
                    <span className="pt-px leading-relaxed text-foreground/85">{step}</span>
                  </li>
                ))}
              </ol>

              {connector.snippet && snippetText && (
                <div className="mx-5 mt-4 overflow-hidden rounded-lg bg-terminal text-terminal-foreground ring-1 ring-border">
                  <div className="flex items-center justify-between gap-2 border-b border-white/8 py-1 pr-1 pl-3 text-[11px] text-terminal-foreground/60">
                    <span className="inline-flex items-center gap-1.5 font-medium">
                      <Terminal aria-hidden className="size-3.5" />
                      {connector.snippet.label}
                    </span>
                    <CopyButton value={snippetText} label="Copy" tone="terminal" />
                  </div>
                  <pre className="overflow-x-auto p-3 font-mono text-[11px] leading-relaxed">
                    <code>{snippetText}</code>
                  </pre>
                </div>
              )}

              <footer className="mt-5 flex items-center justify-between gap-2 border-t bg-muted/30 px-5 py-3">
                <span className="truncate font-mono text-[11px] text-muted-foreground">{connector.filename}</span>
                <a href={connector.href} download={connector.filename} className={buttonVariants({ variant: "brand", size: "sm" })}>
                  <Download data-icon="inline-start" />
                  Download
                </a>
              </footer>
            </section>
          )
        })}
      </div>

      <McpInstall coordinatorUrl={coordinatorUrl} />
      <PhoneApp coordinatorUrl={coordinatorUrl} phoneUrl={phoneUrl} />
    </div>
  )
}

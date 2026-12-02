import { Check, Clapperboard, Copy, Download, Film, Layers, Plug, Terminal } from "lucide-react"
import { useState } from "react"
import { Link } from "react-router"
import { Button, buttonVariants } from "@/components/ui/button"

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

function CopyButton({ value, label = "Copy" }: { value: string; label?: string }) {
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
    <Button type="button" variant="outline" size="sm" onClick={onCopy}>
      {copied ? <Check data-icon="inline-start" className="text-status-idle" /> : <Copy data-icon="inline-start" />}
      {copied ? "Copied" : label}
    </Button>
  )
}

export function ConnectorsPage() {
  const coordinatorUrl = typeof window !== "undefined" ? window.location.origin : "http://127.0.0.1:7420"

  return (
    <div className="flex flex-col gap-6">
      <div className="flex flex-col gap-3 sm:flex-row sm:items-end sm:justify-between">
        <div>
          <div className="flex items-center gap-2">
            <h1 className="text-2xl font-semibold tracking-tight">Engine Connectors</h1>
          </div>
          <p className="mt-1 text-sm text-muted-foreground">
            Install native submitters inside Blender, Unity, or Unreal Engine 5 to send jobs straight to this farm.
          </p>
        </div>
        <Link to="/jobs/new" className={buttonVariants({ variant: "outline" })}>
          Open Web Studio
        </Link>
      </div>

      {/* Coordinator URL banner */}
      <div className="flex flex-col gap-3 rounded-xl bg-card p-4 ring-1 ring-foreground/10 sm:flex-row sm:items-center sm:justify-between sm:p-5">
        <div className="flex items-start gap-3">
          <div className="grid size-10 shrink-0 place-items-center rounded-xl bg-brand/12 text-brand ring-1 ring-brand/25 ring-inset">
            <Plug aria-hidden className="size-5" />
          </div>
          <div className="min-w-0">
            <p className="text-xs font-medium tracking-wide text-muted-foreground uppercase">Coordinator URL</p>
            <p className="mt-0.5 truncate font-mono text-sm font-semibold">{coordinatorUrl}</p>
            <p className="mt-0.5 text-xs text-muted-foreground">
              Paste this address into any connector plugin or script so uploads and jobs target this coordinator.
            </p>
          </div>
        </div>
        <div className="shrink-0">
          <CopyButton value={coordinatorUrl} label="Copy URL" />
        </div>
      </div>

      {/* Connector cards */}
      <div className="grid grid-cols-1 gap-4 lg:grid-cols-3">
        {CONNECTORS.map((connector) => {
          const snippetText = connector.snippet?.code(coordinatorUrl)
          return (
            <section
              key={connector.id}
              className="flex flex-col gap-4 rounded-xl bg-card p-5 text-card-foreground ring-1 ring-foreground/10"
            >
              <div className="flex items-start justify-between gap-3">
                <div className="flex items-start gap-3">
                  <div className="grid size-10 shrink-0 place-items-center rounded-xl bg-muted text-foreground ring-1 ring-border ring-inset">
                    <ConnectorIcon kind={connector.icon} />
                  </div>
                  <div className="min-w-0">
                    <h2 className="text-base font-semibold tracking-tight">{connector.name}</h2>
                    <span className="mt-1 inline-flex items-center rounded-full bg-muted px-2 py-0.5 text-[11px] font-medium text-muted-foreground">
                      {connector.compatibility}
                    </span>
                  </div>
                </div>
              </div>

              <p className="text-xs leading-relaxed text-muted-foreground">{connector.subtitle}</p>

              <ol className="flex flex-1 flex-col gap-2 text-xs text-muted-foreground">
                {connector.steps.map((step, index) => (
                  <li key={step} className="flex items-start gap-2">
                    <span className="mt-0.5 grid size-4 shrink-0 place-items-center rounded-full bg-muted font-mono text-[10px] font-semibold text-foreground tabular">
                      {index + 1}
                    </span>
                    <span className="leading-relaxed">{step}</span>
                  </li>
                ))}
              </ol>

              {connector.snippet && snippetText && (
                <div className="flex flex-col gap-1.5 rounded-lg bg-zinc-950 p-3 text-zinc-100 ring-1 ring-foreground/15">
                  <div className="flex items-center justify-between gap-2 text-[11px] text-zinc-400">
                    <span className="inline-flex items-center gap-1.5 font-medium">
                      <Terminal aria-hidden className="size-3.5" />
                      {connector.snippet.label}
                    </span>
                    <CopyButton value={snippetText} label="Copy" />
                  </div>
                  <pre className="overflow-x-auto font-mono text-[11px] leading-relaxed text-zinc-200">
                    <code>{snippetText}</code>
                  </pre>
                </div>
              )}

              <div className="mt-auto flex items-center justify-between gap-2 border-t pt-3">
                <span className="truncate font-mono text-[11px] text-muted-foreground">{connector.filename}</span>
                <a
                  href={connector.href}
                  download={connector.filename}
                  className={buttonVariants({ size: "sm" })}
                >
                  <Download data-icon="inline-start" />
                  Download
                </a>
              </div>
            </section>
          )
        })}
      </div>
    </div>
  )
}

import type { AgentBuild } from "@/gen/AgentBuild"
import type { AgentOs } from "@/gen/AgentOs"

export const INSTALL_OSES: readonly { os: AgentOs; label: string }[] = [
  { os: "linux", label: "Linux" },
  { os: "macos", label: "macOS" },
  { os: "windows", label: "Windows" },
]

/** The one line that installs and starts the agent, run in a terminal (PowerShell on Windows). */
export function installCommand(os: AgentOs, coordinatorUrl: string): string {
  return os === "windows"
    ? `irm ${coordinatorUrl}/install.ps1 | iex`
    : `curl -fsSL ${coordinatorUrl}/install.sh | sh`
}

/** The one line that installs the `hosting-gpu` CLI and registers its MCP server with the AI agents it finds. */
export function mcpInstallCommand(os: AgentOs, coordinatorUrl: string): string {
  return os === "windows"
    ? `irm ${coordinatorUrl}/install-mcp.ps1 | iex`
    : `curl -fsSL ${coordinatorUrl}/install-mcp.sh | sh`
}

/**
 * The visitor's desktop OS, from `navigator.userAgentData.platform` when the browser has it, else the user agent.
 * Phones and tablets get null: the agent doesn't run there.
 */
export function visitorOs(userAgent: string, platform?: string): AgentOs | null {
  if (platform === "Windows") return "windows"
  if (platform === "macOS") return "macos"
  if (platform === "Linux" || platform === "Chrome OS") return "linux"
  if (/Android|iPhone|iPad|iPod/.test(userAgent)) return null
  if (/Windows/.test(userAgent)) return "windows"
  if (/Macintosh|Mac OS X/.test(userAgent)) return "macos"
  if (/Linux|X11|CrOS/.test(userAgent)) return "linux"
  return null
}

type NavigatorWithHints = Navigator & { userAgentData?: { platform?: string } }

/** This browser's desktop OS. */
export function detectedOs(): AgentOs | null {
  const nav = navigator as NavigatorWithHints
  return visitorOs(nav.userAgent, nav.userAgentData?.platform)
}

/** The tab to open: the visitor's OS when there is a build for it, else the first OS that has one. */
export function initialOs(builds: readonly AgentBuild[], visitor: AgentOs | null): AgentOs | null {
  const available = new Set(builds.map((build) => build.os))
  if (visitor && available.has(visitor)) return visitor
  return INSTALL_OSES.find(({ os }) => available.has(os))?.os ?? null
}

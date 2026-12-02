import type { CoordinatorInfo } from "@/gen/CoordinatorInfo"

type BrowserLocation = Pick<Location, "protocol" | "host" | "port">

/**
 * The coordinator's host and port as anyone on the tailnet, or with the machine shared to them, can reach it.
 * The browser may have used a short MagicDNS name like `renderbox` that only resolves on the owner's own tailnet,
 * so this prefers the coordinator's full DNS name, then its Tailscale IP, keeping the port the browser used.
 */
export function shareableHost(info: CoordinatorInfo | null, at: BrowserLocation = location): string {
  const name = info?.dns_name ?? info?.tailscale_ipv4
  if (!name) return at.host
  return at.port ? `${name}:${at.port}` : name
}

export function coordinatorHttpUrl(info: CoordinatorInfo | null, at: BrowserLocation = location): string {
  return `${at.protocol}//${shareableHost(info, at)}`
}

export function agentSocketUrl(info: CoordinatorInfo | null, at: BrowserLocation = location): string {
  return `${at.protocol === "https:" ? "wss" : "ws"}://${shareableHost(info, at)}/api/agent`
}

export const REPO_URL = "https://github.com/best2135/hosting-gpu.git"

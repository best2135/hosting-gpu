import type { Host } from "@/gen/Host"
import type { Job } from "@/gen/Job"
import type { Member } from "@/gen/Member"
import type { UserLogin } from "@/gen/UserLogin"
import { isJobActive } from "./jobs-store.ts"
import { shortGpuName } from "./telemetry.ts"

export type MemberRow = {
  member: Member
  isMe: boolean
  /** Online hosts first, then by hostname. */
  hosts: Host[]
  gpuModels: string[]
  gpuCount: number
  onlineHosts: number
  activeJobs: number
  totalJobs: number
}

const HOST_ORDER: Record<Host["status"], number> = { busy: 0, idle: 1, paused: 2, offline: 3 }

/** One row per member with what they share and run, the caller first, then most recently seen. */
export function memberRows(
  members: readonly Member[],
  hosts: Iterable<Host>,
  jobs: Iterable<Job>,
  me: UserLogin | null,
): MemberRow[] {
  const rows = new Map<UserLogin, MemberRow>()
  for (const member of members) {
    rows.set(member.login, {
      member,
      isMe: member.login === me,
      hosts: [],
      gpuModels: [],
      gpuCount: 0,
      onlineHosts: 0,
      activeJobs: 0,
      totalJobs: 0,
    })
  }
  for (const host of hosts) {
    rows.get(host.owner)?.hosts.push(host)
  }
  for (const job of jobs) {
    const row = rows.get(job.submitter)
    if (!row) continue
    row.totalJobs += 1
    if (isJobActive(job.status)) row.activeJobs += 1
  }
  for (const row of rows.values()) {
    row.hosts.sort(
      (a, b) => HOST_ORDER[a.status] - HOST_ORDER[b.status] || a.spec.hostname.localeCompare(b.spec.hostname),
    )
    for (const host of row.hosts) {
      row.gpuCount += host.spec.gpus.length
      if (host.status !== "offline") row.onlineHosts += 1
      for (const gpu of host.spec.gpus) {
        const model = shortGpuName(gpu.name)
        if (!row.gpuModels.includes(model)) row.gpuModels.push(model)
      }
    }
  }
  const ordered = [...rows.values()]
  return [...ordered.filter((row) => row.isMe), ...ordered.filter((row) => !row.isMe)]
}

/** Owners of `hosts` that `members` doesn't list yet, sorted, so a page can tell when its member list is behind. */
export function missingOwners(members: readonly Member[], hosts: Iterable<Host>): UserLogin[] {
  const known = new Set(members.map((member) => member.login))
  const missing = new Set<UserLogin>()
  for (const host of hosts) if (!known.has(host.owner)) missing.add(host.owner)
  return [...missing].sort()
}

/** Up to two letters for an avatar: "Maya Chen" → "MC", "you@example" → "Y". */
export function initials(name: string): string {
  const words = name.split("@")[0].split(/[\s._-]+/).filter(Boolean)
  if (words.length === 0) return "?"
  const letters = words.length === 1 ? words[0][0] : words[0][0] + words[words.length - 1][0]
  return letters.toUpperCase()
}

/** Someone who has neither shared a machine nor run anything yet. */
/** Offer onboarding to anyone with no machine sharing right now, including owners whose hosts are all offline. */
export function needsOnboarding(me: UserLogin, hosts: Iterable<Host>): boolean {
  for (const host of hosts) if (host.owner === me && host.status !== "offline") return false
  return true
}

export type ShareProgress = { state: "waiting" } | { state: "connected" | "offline"; host: Host }

/** Where sharing a GPU stands for `me`: any online host counts, else their most recently seen offline one. */
export function shareProgress(me: UserLogin, hosts: Iterable<Host>): ShareProgress {
  let offline: Host | undefined
  for (const host of hosts) {
    if (host.owner !== me) continue
    if (host.status !== "offline") return { state: "connected", host }
    if (!offline || host.last_seen > offline.last_seen) offline = host
  }
  return offline ? { state: "offline", host: offline } : { state: "waiting" }
}

export const TAILSCALE_LINKS = {
  machines: "https://login.tailscale.com/admin/machines",
  users: "https://login.tailscale.com/admin/users",
  download: "https://tailscale.com/download",
}

const ONBOARDING_KEY = "onboarding-dismissed"

/** Storage can be missing or throw (private windows, blocked site data); treat that as not dismissed. */
export function onboardingDismissed(): boolean {
  try {
    return localStorage.getItem(ONBOARDING_KEY) !== null
  } catch {
    return false
  }
}

export function dismissOnboarding(): void {
  try {
    localStorage.setItem(ONBOARDING_KEY, "1")
  } catch {
    // Without storage the banner returns next visit, which is harmless.
  }
}

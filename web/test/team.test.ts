import assert from "node:assert/strict"
import { test } from "node:test"
import type { Host } from "../src/gen/Host.ts"
import type { Job } from "../src/gen/Job.ts"
import type { Member } from "../src/gen/Member.ts"
import { initials, memberRows, needsOnboarding, missingOwners, shareProgress } from "../src/lib/team.ts"
import { sampleJob } from "../src/lib/samples.ts"
import { host } from "./fixtures.ts"

function member(login: string, last_seen_ms: number): Member {
  return { login, display_name: login, profile_pic_url: null, first_seen_ms: 0, last_seen_ms }
}

function ownedHost(id: string, owner: string, status: Host["status"], gpus: string[]): Host {
  const base = host(id, status)
  return {
    ...base,
    owner,
    spec: {
      ...base.spec,
      gpus: gpus.map((name, index) => ({
        index,
        uuid: `${id}-${index}`,
        name,
        vendor: "nvidia",
        vram_bytes: 0,
        driver_version: "",
        cuda_version: null,
        power_limit_w: null,
      })),
    },
  }
}

function job(id: string, submitter: string, status: Job["status"]): Job {
  return { ...sampleJob, id, submitter, status }
}

const members = [member("maya@github", 300), member("me@dev", 200), member("sam@github", 100)]

test("the caller comes first, then members in the order the coordinator sent", () => {
  const rows = memberRows(members, [], [], "me@dev")
  assert.deepEqual(
    rows.map((row) => [row.member.login, row.isMe]),
    [["me@dev", true], ["maya@github", false], ["sam@github", false]],
  )
})

test("each member gets their own hosts, GPU models and jobs", () => {
  const hosts = [
    ownedHost("zeta", "maya@github", "offline", ["NVIDIA GeForce RTX 3060"]),
    ownedHost("alpha", "maya@github", "busy", ["NVIDIA GeForce RTX 4090", "NVIDIA GeForce RTX 4090"]),
    ownedHost("stranger", "nobody@github", "idle", ["NVIDIA A4000"]),
  ]
  const jobs = [job("1", "maya@github", "running"), job("2", "maya@github", "succeeded"), job("3", "me@dev", "queued")]
  const [me, maya, sam] = memberRows(members, hosts, jobs, "me@dev")

  assert.deepEqual(maya.hosts.map((h) => h.id), ["alpha", "zeta"])
  assert.deepEqual(maya.gpuModels, ["RTX 4090", "RTX 3060"])
  assert.equal(maya.gpuCount, 3)
  assert.equal(maya.onlineHosts, 1)
  assert.deepEqual([maya.activeJobs, maya.totalJobs], [1, 2])
  assert.deepEqual([me.activeJobs, me.totalJobs, me.hosts.length], [1, 1, 0])
  assert.deepEqual([sam.hosts.length, sam.totalJobs], [0, 0])
})

test("initials come from the name, or the login's local part", () => {
  assert.equal(initials("Maya Chen"), "MC")
  assert.equal(initials("Ada Byron Lovelace"), "AL")
  assert.equal(initials("you@example"), "Y")
  assert.equal(initials("dhruv.k@github"), "DK")
  assert.equal(initials(""), "?")
})

test("onboarding is offered until one of your machines is sharing", () => {
  const hosts = [ownedHost("a", "maya@github", "idle", []), ownedHost("b", "me@dev", "offline", [])]
  assert.equal(needsOnboarding("me@dev", hosts), true)
  assert.equal(needsOnboarding("maya@github", hosts), false)
  assert.equal(needsOnboarding("me@dev", [...hosts, ownedHost("c", "me@dev", "paused", [])]), false)
})

test("missingOwners lists each host owner the member list doesn't know yet, once and sorted", () => {
  const members = [member("you@example", 0), member("maya@github", 0)]
  const hosts = [
    ownedHost("a", "you@example", "idle", []),
    ownedHost("b", "zoe@github", "busy", []),
    ownedHost("c", "ari@github", "offline", []),
    ownedHost("d", "zoe@github", "idle", []),
  ]
  assert.deepEqual(missingOwners(members, hosts), ["ari@github", "zoe@github"])
  assert.deepEqual(missingOwners([...members, member("ari@github", 0), member("zoe@github", 0)], hosts), [])
})

test("shareProgress counts only an online host as connected", () => {
  const me = "you@example"
  assert.deepEqual(shareProgress(me, [ownedHost("x", "maya@github", "idle", [])]), { state: "waiting" })

  const old = { ...ownedHost("old", me, "offline", []), last_seen: 1 }
  const recent = { ...ownedHost("recent", me, "offline", []), last_seen: 2 }
  assert.deepEqual(shareProgress(me, [old, recent]), { state: "offline", host: recent })

  const paused = ownedHost("paused", me, "paused", [])
  assert.deepEqual(shareProgress(me, [old, paused, recent]), { state: "connected", host: paused })
})

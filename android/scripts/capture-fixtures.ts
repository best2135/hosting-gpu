// Saves coordinator responses as unit-test fixtures and records what the web dashboard computes from them.
// Usage: node android/scripts/capture-fixtures.ts [base-url]   (default http://localhost:7492, the fake coordinator)
import { mkdirSync, writeFileSync } from "node:fs"
import path from "node:path"
import type { HostWithRecent } from "../../web/src/gen/HostWithRecent.ts"
import type { ImproveState } from "../../web/src/gen/ImproveState.ts"
import type { Job } from "../../web/src/gen/Job.ts"
import type { JobDetail } from "../../web/src/gen/JobDetail.ts"
import { fleetStats } from "../../web/src/lib/fleet.ts"
import { jobProgress, taskProgressPct, taskProgressText } from "../../web/src/lib/workloads.ts"

const base = process.argv[2] ?? "http://localhost:7492"
const out = path.join(import.meta.dirname, "../app/src/test/resources/fixtures")
mkdirSync(out, { recursive: true })

async function get<T>(route: string): Promise<T> {
  const response = await fetch(`${base}/api${route}`)
  if (!response.ok) throw new Error(`${route}: ${response.status}`)
  return (await response.json()) as T
}

// Session tokens look like secrets to scanners, so fixtures keep a placeholder instead.
function save(name: string, data: unknown) {
  const json = JSON.stringify(data, null, 2)
    .replace(/("auth_token": ")[0-9a-f]+"/g, '$1fixture-token"')
    .replace(/token=[0-9a-f]+/g, "token=fixture-token")
  writeFileSync(path.join(out, name), `${json}\n`)
}

// Only the latest sample feeds the fleet summary and host cards, so keep a short tail to keep fixtures small.
const hosts = (await get<HostWithRecent[]>("/hosts")).map((entry) => ({ ...entry, recent: entry.recent.slice(-3) }))
const jobs = await get<Job[]>("/jobs")
const details: Record<string, JobDetail> = {}
for (const job of jobs) details[job.id] = await get<JobDetail>(`/jobs/${encodeURIComponent(job.id)}`)
const improve = await get<ImproveState>("/improve")

save("hosts.json", hosts)
save("jobs.json", jobs)
save("job-details.json", details)
save("improve.json", improve)

const entries = hosts.map(({ host, recent }) => ({ host, ring: recent, heardAt: 0 }))
save("expected.json", {
  fleet: fleetStats(entries, jobs),
  jobs: Object.fromEntries(jobs.map((job) => [job.id, { pct: jobProgress(job).pct, shortLabel: jobProgress(job).shortLabel }])),
  details: Object.fromEntries(
    Object.values(details).map(({ job, tasks }) => [
      job.id,
      {
        pct: jobProgress(job, tasks).pct,
        label: jobProgress(job, tasks).label,
        tasks: tasks.map((task) => ({ id: task.id, pct: taskProgressPct(task), text: taskProgressText(task) })),
      },
    ]),
  ),
})
console.log(`wrote ${hosts.length} hosts, ${jobs.length} jobs to ${out}`)

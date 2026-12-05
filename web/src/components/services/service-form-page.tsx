import { ArrowLeft, Bot, LoaderCircle, Rocket, TriangleAlert } from "lucide-react"
import { useMemo, useState, type FormEvent } from "react"
import { Link, useNavigate, useParams } from "react-router"
import { coordinatorBlock, useDashboard } from "@/app/dashboard-context"
import { CoordinatorError } from "@/components/coordinator-error"
import { EnvEditor, ArgvPreview } from "@/components/new-job/fields"
import { FileDropzone } from "@/components/new-job/file-dropzone"
import { envRowsError, mergeCandidates, type EnvRow } from "@/components/new-job/model"
import { Button } from "@/components/ui/button"
import { Callout } from "@/components/ui/callout"
import { Field, SwitchField } from "@/components/ui/field"
import { Input, NativeSelect, Textarea } from "@/components/ui/input"
import { SectionCard } from "@/components/ui/section-card"
import type { HostId } from "@/gen/HostId"
import type { Service } from "@/gen/Service"
import { saveService } from "@/lib/services"
import { uploadInputs, type InputBlobCandidate } from "@/lib/upload"
import { parseShellArgs } from "@/lib/workloads"

type Draft = {
  name: string
  host: HostId | ""
  image: string
  command: string
  env: EnvRow[]
  useGpu: boolean
  persistData: boolean
}

function quote(arg: string): string {
  return /^[\w@%+=:,./-]+$/.test(arg) ? arg : `'${arg.replace(/'/g, `'"'"'`)}'`
}

function draftFrom(service: Service | undefined): Draft {
  if (!service) return { name: "", host: "", image: "", command: "", env: [], useGpu: false, persistData: true }
  return {
    name: service.name,
    host: service.host,
    image: service.spec.image,
    command: service.spec.command.map(quote).join(" "),
    env: service.spec.env.map((v, i) => ({ id: i + 1, key: v.key, value: v.value })),
    useGpu: service.spec.use_gpu,
    persistData: service.spec.persist_data,
  }
}

function ServiceForm({ existing }: { existing?: Service }) {
  const { hosts } = useDashboard()
  const navigate = useNavigate()
  const [draft, setDraft] = useState<Draft>(() => draftFrom(existing))
  const [files, setFiles] = useState<InputBlobCandidate[]>([])
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const patch = (next: Partial<Draft>) => setDraft((d) => ({ ...d, ...next }))

  const hostList = useMemo(
    () => [...(hosts?.values() ?? [])].map((e) => e.host).sort((a, b) => a.spec.hostname.localeCompare(b.spec.hostname)),
    [hosts],
  )
  const host = hostList.find((h) => h.id === draft.host)
  const problems = [
    !draft.name.trim() && "Give the service a name.",
    !draft.host && "Pick the host it runs on.",
    host && !host.spec.capabilities.docker && `${host.spec.hostname} has no Docker.`,
    draft.useGpu && host && !host.spec.capabilities.docker_gpu && `Docker on ${host.spec.hostname} cannot use GPUs.`,
    (!draft.image.trim() || /\s/.test(draft.image.trim())) && "Enter a Docker image.",
    envRowsError(draft.env),
  ].filter((p): p is string => typeof p === "string")

  const onSubmit = async (event: FormEvent) => {
    event.preventDefault()
    if (problems.length > 0 || !draft.host) return
    setBusy(true)
    setError(null)
    try {
      const inputs = files.length > 0 ? (await uploadInputs(files)).inputs : (existing?.spec.inputs ?? [])
      const service = await saveService(existing?.id ?? null, {
        name: draft.name.trim(),
        host: draft.host,
        spec: {
          image: draft.image.trim(),
          command: parseShellArgs(draft.command),
          env: draft.env.filter((r) => r.key.trim()).map((r) => ({ key: r.key.trim(), value: r.value })),
          inputs,
          use_gpu: draft.useGpu,
          persist_data: draft.persistData,
        },
      })
      navigate(`/services/${service.id}`)
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err))
      setBusy(false)
    }
  }

  const keptFiles = existing && files.length === 0 ? existing.spec.inputs.length : 0

  return (
    <form onSubmit={onSubmit} className="flex flex-col gap-6">
      <div>
        <Link
          to={existing ? `/services/${existing.id}` : "/services"}
          className="inline-flex items-center gap-1 text-sm text-muted-foreground hover:text-foreground"
        >
          <ArrowLeft className="size-4" />
          {existing ? existing.name : "Services"}
        </Link>
        <h1 className="mt-2 text-2xl font-semibold tracking-tight">{existing ? "Edit service" : "New service"}</h1>
        <p className="text-sm text-muted-foreground">
          {existing
            ? "Saving replaces the container with one built from these settings. Its /data volume is kept."
            : "One container on one host, kept running until you stop it. Docker restarts it when it exits and after reboots."}
        </p>
      </div>

      <div className="grid gap-6 lg:grid-cols-[minmax(0,1fr)_20rem]">
        <div className="flex flex-col gap-6">
          <SectionCard title="Service" icon={<Bot />} bodyClassName="gap-5">
            <Field label="Name" htmlFor="svc-name">
              <Input id="svc-name" value={draft.name} disabled={busy} placeholder="Jinx" onChange={(e) => patch({ name: e.target.value })} />
            </Field>
            <Field
              label="Host"
              htmlFor="svc-host"
              hint="Services need Docker. A host with no GPU is fine; pausing the host stops its services until it resumes."
            >
              <NativeSelect id="svc-host" value={draft.host} disabled={busy} onChange={(e) => patch({ host: e.target.value })}>
                <option value="">Choose a host…</option>
                {hostList.map((h) => (
                  <option key={h.id} value={h.id} disabled={!h.spec.capabilities.docker}>
                    {h.spec.hostname}
                    {h.spec.gpus.length === 0 ? " · no GPU" : ` · ${h.spec.gpus.length} GPU`}
                    {!h.spec.capabilities.docker ? " · no Docker" : h.status === "offline" ? " · offline" : ""}
                  </option>
                ))}
              </NativeSelect>
            </Field>
            <Field label="Docker image" htmlFor="svc-image">
              <Input
                id="svc-image"
                value={draft.image}
                disabled={busy}
                placeholder="node:22-alpine"
                onChange={(e) => patch({ image: e.target.value })}
                className="font-mono text-xs"
              />
            </Field>
            <Field label="Command" htmlFor="svc-cmd" aside="shell-quoted tokens" optional hint={<ArgvPreview raw={draft.command} />}>
              <Textarea
                id="svc-cmd"
                rows={2}
                value={draft.command}
                disabled={busy}
                placeholder="node bot.js"
                onChange={(e) => patch({ command: e.target.value })}
              />
            </Field>
            <div>
              <SwitchField
                id="svc-data"
                checked={draft.persistData}
                disabled={busy}
                onCheckedChange={(persistData) => patch({ persistData })}
                title="Keep /data"
                description="A Docker volume at /data that survives restarts and redeploys."
                className="border-t"
              />
              <SwitchField
                id="svc-gpu"
                checked={draft.useGpu}
                disabled={busy}
                onCheckedChange={(useGpu) => patch({ useGpu })}
                title="Use NVIDIA GPU (--gpus all)"
                description="Off for bots and small APIs. Needs the Docker GPU runtime on the host."
                className="border-t"
              />
            </div>
          </SectionCard>
          <SectionCard title="Environment variables" description="Plain values, visible to anyone on the dashboard's API.">
            <EnvEditor rows={draft.env} onChange={(env) => patch({ env })} disabled={busy} injected={["SERVICE_NAME"]} />
          </SectionCard>
          <FileDropzone
            title="Code and files"
            hint={
              keptFiles > 0
                ? `Keeps the ${keptFiles} current ${keptFiles === 1 ? "file" : "files"} unless you add new ones. Mounted at /work, the working directory.`
                : "Mounted at /work, the working directory. Drop your bot's folder here."
            }
            required={false}
            files={files}
            busy={busy}
            error={null}
            onAddFiles={(added) => setFiles((current) => mergeCandidates(current, added))}
            onRemoveFile={(relPath) => setFiles((current) => current.filter((f) => f.relPath !== relPath))}
            onClearAll={() => setFiles([])}
          />
        </div>

        <aside className="flex flex-col gap-3 lg:sticky lg:top-20 lg:self-start">
          {problems.length > 0 && (
            <Callout tone="neutral" icon={<TriangleAlert />}>
              {problems[0]}
            </Callout>
          )}
          {error && (
            <Callout role="alert" tone="danger" icon={<TriangleAlert />}>
              {error}
            </Callout>
          )}
          <Button type="submit" variant="brand" size="lg" disabled={busy || problems.length > 0}>
            {busy ? (
              <LoaderCircle data-icon="inline-start" className="animate-spin motion-reduce:animate-none" />
            ) : (
              <Rocket data-icon="inline-start" />
            )}
            {existing ? "Redeploy" : "Run service"}
          </Button>
        </aside>
      </div>
    </form>
  )
}

export function ServiceFormPage() {
  const dashboard = useDashboard()
  const { id } = useParams<{ id: string }>()
  const block = coordinatorBlock(dashboard)
  if (block) return <CoordinatorError block={block} onRetry={dashboard.retryNow} />
  if (id && dashboard.services === null) return null
  const existing = id ? dashboard.services?.get(id) : undefined
  if (id && !existing) return <p className="text-sm text-muted-foreground">No such service.</p>
  return <ServiceForm key={existing?.id ?? "new"} existing={existing} />
}

import { ArrowLeft, LoaderCircle, Pause, Pencil, Play, RotateCcw, SearchX, Square, Trash2, TriangleAlert } from "lucide-react"
import { useState } from "react"
import { Link, useNavigate, useParams } from "react-router"
import { coordinatorBlock, useDashboard } from "@/app/dashboard-context"
import { CoordinatorError } from "@/components/coordinator-error"
import { Button, buttonVariants } from "@/components/ui/button"
import { Callout } from "@/components/ui/callout"
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/dialog"
import { EmptyState, surface } from "@/components/ui/section-card"
import type { Service } from "@/gen/Service"
import { formatAgo } from "@/lib/format"
import { deleteService, serviceAction, type ServiceAction } from "@/lib/services"
import { useNow } from "@/lib/use-now"
import { cn } from "@/lib/utils"
import { ServiceLog } from "./service-log"
import { ServiceStateBadge } from "./service-state-badge"

function Meta({ label, children }: { label: string; children: React.ReactNode }) {
  return (
    <div className="min-w-0">
      <dt className="text-[11px] text-muted-foreground">{label}</dt>
      <dd className="mt-0.5 truncate text-xs font-medium tabular">{children}</dd>
    </div>
  )
}

function Actions({ service }: { service: Service }) {
  const navigate = useNavigate()
  const [pending, setPending] = useState<ServiceAction | "delete" | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [confirmDelete, setConfirmDelete] = useState(false)

  const run = (action: ServiceAction | "delete") => {
    setPending(action)
    setError(null)
    const done = action === "delete" ? deleteService(service.id).then(() => navigate("/services")) : serviceAction(service.id, action)
    done.then(
      () => setPending(null),
      (err: unknown) => {
        setPending(null)
        setError(err instanceof Error ? err.message : String(err))
      },
    )
  }
  const spin = (action: ServiceAction | "delete", icon: React.ReactNode) =>
    pending === action ? <LoaderCircle data-icon="inline-start" className="animate-spin motion-reduce:animate-none" /> : icon

  return (
    <div className="flex flex-col items-start gap-1 sm:items-end">
      <div className="flex flex-wrap gap-2">
        {service.running ? (
          <Button variant="outline" onClick={() => run("stop")} disabled={pending !== null}>
            {spin("stop", <Square data-icon="inline-start" />)}
            Stop
          </Button>
        ) : (
          <Button variant="brand" onClick={() => run("start")} disabled={pending !== null}>
            {spin("start", <Play data-icon="inline-start" />)}
            Start
          </Button>
        )}
        <Button variant="outline" onClick={() => run("restart")} disabled={pending !== null}>
          {spin("restart", <RotateCcw data-icon="inline-start" />)}
          Restart
        </Button>
        <Link to={`/services/${service.id}/edit`} className={buttonVariants({ variant: "outline" })}>
          <Pencil data-icon="inline-start" />
          Edit
        </Link>
        <Button variant="destructive" size="icon" aria-label="Delete service" onClick={() => setConfirmDelete(true)} disabled={pending !== null}>
          <Trash2 />
        </Button>
      </div>
      {error && (
        <p role="alert" className="flex items-center gap-1 text-xs text-destructive">
          <TriangleAlert aria-hidden className="size-3.5 shrink-0" />
          {error}
        </p>
      )}
      <Dialog open={confirmDelete} onOpenChange={setConfirmDelete}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>Delete {service.name}?</DialogTitle>
            <DialogDescription>
              The container is removed from its host. {service.spec.persist_data && "Its /data volume stays on the host."}
            </DialogDescription>
          </DialogHeader>
          <div className="flex justify-end gap-2">
            <Button variant="outline" onClick={() => setConfirmDelete(false)}>
              Keep it
            </Button>
            <Button
              variant="destructive"
              onClick={() => {
                setConfirmDelete(false)
                run("delete")
              }}
            >
              {spin("delete", <Trash2 data-icon="inline-start" />)}
              Delete
            </Button>
          </div>
        </DialogContent>
      </Dialog>
    </div>
  )
}

function ServiceHeader({ service }: { service: Service }) {
  const { hosts } = useDashboard()
  const now = useNow(15_000)
  const host = hosts?.get(service.host)?.host
  const command = service.spec.command.length > 0 ? service.spec.command.join(" ") : "image default"

  return (
    <div className={cn(surface, "flex flex-col gap-4 p-4 sm:p-5")}>
      <div className="flex flex-col gap-3 sm:flex-row sm:items-start sm:justify-between">
        <div className="min-w-0">
          <ServiceStateBadge state={service.state} className="h-5 px-2 text-[11px]" />
          <h1 className="mt-2 truncate text-2xl font-semibold tracking-tight">{service.name}</h1>
          <div className="mt-1.5 flex flex-wrap gap-1.5">
            {[service.spec.image, command, service.spec.use_gpu ? "GPU" : "CPU only", ...(service.spec.persist_data ? ["/data volume"] : [])].map(
              (part) => (
                <span key={part} className="max-w-full truncate rounded-md bg-muted px-1.5 py-0.5 font-mono text-[11px] text-muted-foreground">
                  {part}
                </span>
              ),
            )}
          </div>
        </div>
        <Actions service={service} />
      </div>

      <dl className="grid grid-cols-2 gap-3 border-t pt-3 sm:grid-cols-5">
        <Meta label="Host">
          <Link to={`/hosts/${service.host}`} className="hover:underline">
            {host?.spec.hostname ?? service.host.slice(0, 8)}
          </Link>
        </Meta>
        <Meta label="Started">{service.started_at != null ? formatAgo(service.started_at, now) : "Not yet"}</Meta>
        <Meta label="Restarts">{service.restart_count}</Meta>
        <Meta label="Last exit">{service.exit_code ?? "None"}</Meta>
        <Meta label="Owner">{service.owner}</Meta>
      </dl>

      {service.state === "host_paused" && (
        <Callout tone="warning" icon={<Pause />}>
          {host?.spec.hostname ?? "The host"}'s owner paused it, which stops its services. It starts again when they resume.
        </Callout>
      )}
      {service.state === "host_offline" && (
        <Callout tone="neutral" icon={<TriangleAlert />}>
          The host is offline. Docker keeps the container running there, and the dashboard catches up when the agent reconnects.
        </Callout>
      )}
      {service.error && (
        <Callout role="alert" tone="danger" icon={<TriangleAlert />} title="The agent could not start it">
          {service.error}
        </Callout>
      )}
      {service.spec.env.length > 0 && (
        <p className="text-xs text-muted-foreground">
          Environment:{" "}
          {service.spec.env.map((v, i) => (
            <span key={v.key}>
              {i > 0 && ", "}
              <code className="font-mono text-foreground/80">{v.key}</code>
            </span>
          ))}
        </p>
      )}
    </div>
  )
}

export function ServiceDetailPage() {
  const dashboard = useDashboard()
  const { id } = useParams<{ id: string }>()
  const block = coordinatorBlock(dashboard)
  if (block) return <CoordinatorError block={block} onRetry={dashboard.retryNow} />
  const service = id ? dashboard.services?.get(id) : undefined

  return (
    <div className="flex flex-col gap-6">
      <Link to="/services" className="inline-flex w-fit items-center gap-1 text-sm text-muted-foreground hover:text-foreground">
        <ArrowLeft className="size-4" />
        Services
      </Link>
      {dashboard.services === null ? null : service ? (
        <>
          <ServiceHeader service={service} />
          <ServiceLog service={service} />
        </>
      ) : (
        <EmptyState icon={<SearchX />} title="No such service" description="It may have been deleted." />
      )}
    </div>
  )
}

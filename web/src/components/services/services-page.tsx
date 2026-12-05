import { Bot, Plus, RotateCcw, Server, TriangleAlert } from "lucide-react"
import { useMemo } from "react"
import { Link } from "react-router"
import { Skeleton } from "skullet/react"
import { coordinatorBlock, useDashboard } from "@/app/dashboard-context"
import { CoordinatorError } from "@/components/coordinator-error"
import { buttonVariants } from "@/components/ui/button"
import { EmptyState, surface } from "@/components/ui/section-card"
import type { Service } from "@/gen/Service"
import { formatAgo } from "@/lib/format"
import { serviceCounts, sortedServices } from "@/lib/services"
import { useNow } from "@/lib/use-now"
import { cn } from "@/lib/utils"
import { ServiceStateBadge } from "./service-state-badge"

const SAMPLE_SERVICES: Service[] = [1, 2].map((n) => ({
  id: `sample-${n}`,
  name: "Loading service",
  owner: "someone@github",
  host: "sample",
  spec: { image: "node:22-alpine", command: [], env: [], inputs: [], use_gpu: false, persist_data: false },
  running: true,
  revision: 1,
  created_at: 0,
  updated_at: 0,
  state: "running",
  restart_count: 0,
  exit_code: null,
  started_at: null,
  error: null,
}))

function ServiceRow({ service }: { service: Service }) {
  const { hosts } = useDashboard()
  const now = useNow(15_000)
  const hostName = hosts?.get(service.host)?.host.spec.hostname ?? service.host.slice(0, 8)
  const up = service.state === "running" && service.started_at != null

  return (
    <Link
      to={`/services/${service.id}`}
      className={cn(
        surface,
        "group/service flex flex-col gap-3 p-4 outline-none",
        "animate-in duration-300 fade-in-0 slide-in-from-bottom-1",
        "transition-[box-shadow,background-color] hover:ring-foreground/20 focus-visible:ring-3 focus-visible:ring-ring/50",
        !service.running && "bg-card/60",
      )}
    >
      <div className="flex flex-wrap items-start justify-between gap-2">
        <div className="min-w-0 flex-1">
          <div className="flex flex-wrap items-center gap-2">
            <h2 className="truncate text-[15px] font-semibold tracking-tight">{service.name}</h2>
            <ServiceStateBadge state={service.state} />
          </div>
          <p className="mt-1 flex flex-wrap items-center gap-x-1.5 gap-y-0.5 text-xs text-muted-foreground">
            <span className="truncate font-mono">{service.spec.image}</span>
            {service.spec.use_gpu && (
              <>
                <span aria-hidden>·</span>
                <span>GPU</span>
              </>
            )}
            {service.spec.persist_data && (
              <>
                <span aria-hidden>·</span>
                <span>/data</span>
              </>
            )}
          </p>
        </div>
        <span className="inline-flex shrink-0 items-center gap-1 rounded-md bg-muted px-1.5 py-0.5 text-xs font-medium text-foreground/85">
          <Server aria-hidden className="size-3.5 text-muted-foreground" />
          {hostName}
        </span>
      </div>
      <div className="flex flex-wrap items-center justify-between gap-2 text-xs text-muted-foreground tabular">
        <span>
          {up ? `Up ${formatAgo(service.started_at!, now).replace(/ ago$/, "")}` : service.running ? "Waiting to run" : "Stopped by request"}
        </span>
        <span className="inline-flex items-center gap-3">
          <span className="inline-flex items-center gap-1">
            <RotateCcw aria-hidden className="size-3.5" />
            {service.restart_count} {service.restart_count === 1 ? "restart" : "restarts"}
          </span>
          {service.exit_code != null && <span>last exit {service.exit_code}</span>}
        </span>
      </div>
      {service.error && (
        <span className="inline-flex max-w-full items-center gap-1 truncate text-xs text-destructive" title={service.error}>
          <TriangleAlert aria-hidden className="size-3.5 shrink-0" />
          <span className="truncate">{service.error}</span>
        </span>
      )}
    </Link>
  )
}

function ServicesList({ services }: { services: Service[] }) {
  const counts = serviceCounts(services)
  return (
    <div className="flex flex-col gap-6">
      <div className="flex flex-wrap items-end justify-between gap-3">
        <div>
          <h1 className="text-2xl font-semibold tracking-tight">Services</h1>
          <p className="text-sm text-muted-foreground tabular">
            {services.length} {services.length === 1 ? "service" : "services"} · {counts.running} running
            {counts.attention > 0 && ` · ${counts.attention} not running`}
          </p>
        </div>
        <Link to="/services/new" className={buttonVariants({ variant: "outline" })}>
          <Plus data-icon="inline-start" />
          New service
        </Link>
      </div>
      <div className="flex flex-col gap-3">
        {services.map((service) => (
          <ServiceRow key={service.id} service={service} />
        ))}
      </div>
    </div>
  )
}

export function ServicesPage() {
  const dashboard = useDashboard()
  const list = useMemo(() => sortedServices(dashboard.services), [dashboard.services])
  const block = coordinatorBlock(dashboard)
  if (block) return <CoordinatorError block={block} onRetry={dashboard.retryNow} />

  return (
    <Skeleton data={list} sample={SAMPLE_SERVICES} label="Loading services">
      {(items) =>
        items.length === 0 ? (
          <EmptyState
            size="page"
            tone="brand"
            icon={<Bot />}
            title="No services yet"
            description="Keep a container running on one host until you stop it: a Discord bot, a small API, a worker. Docker restarts it when it exits and after reboots."
            action={
              <Link to="/services/new" className={buttonVariants({ variant: "brand", size: "lg" })}>
                <Plus data-icon="inline-start" />
                Run a service
              </Link>
            }
          />
        ) : (
          <ServicesList services={items} />
        )
      }
    </Skeleton>
  )
}

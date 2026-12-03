import { ArrowRight, Check, CircleAlert, CircleCheck, LoaderCircle, Plus, PowerOff, ShieldCheck } from "lucide-react"
import type { ReactNode } from "react"
import { Link, useNavigate } from "react-router"
import { Skeleton } from "skullet/react"
import { useDashboard } from "@/app/dashboard-context"
import { CopyCommand } from "@/components/copy-command"
import { MemberAvatar } from "@/components/team/member-avatar"
import { Button, buttonVariants } from "@/components/ui/button"
import { Callout } from "@/components/ui/callout"
import { surface } from "@/components/ui/section-card"
import { agentSocketUrl, coordinatorHttpUrl, REPO_URL } from "@/lib/coordinator-url"
import type { Me } from "@/gen/Me"
import { dismissOnboarding, shareProgress, type ShareProgress } from "@/lib/team"
import { gpuSummary } from "@/lib/telemetry"
import { cn } from "@/lib/utils"

function Step({
  number,
  done,
  last = false,
  title,
  description,
  children,
}: {
  number: number
  done: boolean
  last?: boolean
  title: ReactNode
  description: ReactNode
  children: ReactNode
}) {
  return (
    <li className="relative flex gap-3 sm:gap-4">
      <div className="flex flex-col items-center">
        <span
          className={cn(
            "z-10 grid size-8 shrink-0 place-items-center rounded-full text-sm font-semibold ring-1 ring-inset transition-colors duration-300 tabular",
            done ? "bg-status-idle text-white ring-status-idle" : "bg-card text-muted-foreground ring-border",
          )}
        >
          {done ? <Check className="size-4" aria-label="Done" /> : number}
        </span>
        {!last && <span aria-hidden className="w-px flex-1 bg-border" />}
      </div>
      <section className={cn("min-w-0 flex-1", !last && "pb-8")}>
        <h2 className="pt-1 text-base font-semibold tracking-tight">{title}</h2>
        <p className="mt-0.5 text-sm text-muted-foreground">{description}</p>
        <div className="mt-4">{children}</div>
      </section>
    </li>
  )
}

const sampleMe: Me = { login: "friend@github", display_name: "Friend Name", profile_pic_url: null }

function SignedIn({ me }: { me: Me }) {
  return (
    <div className={cn(surface, "flex items-center gap-3 p-4")}>
      <MemberAvatar login={me.login} name={me.display_name} src={me.profile_pic_url} className="size-11" />
      <div className="min-w-0 flex-1">
        <p className="truncate font-semibold">{me.display_name}</p>
        <p className="truncate text-sm text-muted-foreground">{me.login}</p>
      </div>
      <span className="inline-flex shrink-0 items-center gap-1 rounded-full bg-muted px-2 py-0.5 text-xs font-medium text-muted-foreground">
        <ShieldCheck className="size-3.5" aria-hidden />
        via Tailscale
      </span>
    </div>
  )
}

function ShareGpu({ progress }: { progress: ShareProgress }) {
  const { coordinator } = useDashboard()
  return (
    <div className="flex flex-col gap-3">
      <CopyCommand text={`git clone ${REPO_URL}`} />
      <CopyCommand text="cd hosting-gpu && cargo install --path crates/agent" />
      <CopyCommand text={`hosting-gpu-agent run --coordinator ${agentSocketUrl(coordinator)}`} />
      <p className="text-xs text-muted-foreground">
        Got in through a shared machine? Ask to be invited to the tailnet first. The coordinator can't reach back into a
        shared machine, so sessions on your host wouldn't open.
      </p>
      <div aria-live="polite">
        {progress.state === "connected" ? (
          <Callout tone="success" icon={<CircleCheck />} title={`${progress.host.spec.hostname} is connected`}>
            {gpuSummary(progress.host.spec)}.{" "}
            <Link to={`/hosts/${progress.host.id}`} className="font-medium underline underline-offset-4">
              Open host
            </Link>
          </Callout>
        ) : progress.state === "offline" ? (
          <Callout tone="warning" icon={<PowerOff />} title={`${progress.host.spec.hostname} is offline`}>
            Start the agent on it with the command above. This turns green once it reconnects.
          </Callout>
        ) : (
          <div className="flex items-center gap-2 rounded-lg px-3 py-2.5 text-xs text-muted-foreground ring-1 ring-border ring-inset">
            <LoaderCircle className="size-4 animate-spin text-brand" aria-hidden />
            Waiting for your machine…
          </div>
        )}
      </div>
    </div>
  )
}

export function WelcomePage() {
  const { me, hosts, jobs, coordinator, retryNow } = useDashboard()
  const navigate = useNavigate()
  const login = me.status === "ok" ? me.data.login : null
  const progress: ShareProgress =
    hosts && login ? shareProgress(login, [...hosts.values()].map((entry) => entry.host)) : { state: "waiting" }
  const ranSomething = !!login && !!jobs.jobs && [...jobs.jobs.values()].some((job) => job.submitter === login)

  return (
    <div className="mx-auto flex max-w-2xl flex-col gap-8">
      <div>
        <h1 className="text-2xl font-semibold tracking-tight">Welcome to hosting-gpu</h1>
        <p className="text-sm text-muted-foreground">Friends pool their GPUs here. Three steps, about two minutes.</p>
      </div>
      <ol>
        <Step
          number={1}
          done={me.status === "ok"}
          title={me.status === "error" ? "Couldn't check your sign-in" : me.status === "ok" ? "You're signed in" : "Signing you in…"}
          description={
            me.status === "error"
              ? "The coordinator asks Tailscale who you are, and that failed. It retries on its own."
              : "Your Tailscale account is your login. There's nothing else to set up."
          }
        >
          {me.status === "error" ? (
            <Callout tone="danger" icon={<CircleAlert />} title="The coordinator didn't say who you are">
              <p>{me.message}</p>
              <Button variant="outline" size="sm" className="mt-2" onClick={retryNow}>
                Try again
              </Button>
            </Callout>
          ) : (
            <Skeleton data={me.status === "ok" ? me.data : null} sample={sampleMe} label="Checking your sign-in">
              {(me) => <SignedIn me={me} />}
            </Skeleton>
          )}
        </Step>
        <Step
          number={2}
          done={progress.state === "connected"}
          title={
            <>
              Share your GPU <span className="font-normal text-muted-foreground">(optional)</span>
            </>
          }
          description="On any machine signed in to Tailscale as you, install the agent and start it. Skip this if you only want to use friends' GPUs."
        >
          <ShareGpu progress={progress} />
        </Step>
        <Step
          number={3}
          done={ranSomething}
          last
          title="Run something"
          description="Submit a render, script, container or notebook from the dashboard, or let your coding agent do it."
        >
          <div className="flex flex-col gap-3">
            <Link to="/jobs/new" className={cn(buttonVariants({ variant: "outline" }), "self-start")}>
              <Plus data-icon="inline-start" />
              New job
            </Link>
            <p className="text-xs text-muted-foreground">
              For Claude Code, Codex and Antigravity, run this from the same checkout:
            </p>
            <CopyCommand text={`./scripts/install-agent-tools.sh --coordinator ${coordinatorHttpUrl(coordinator)}`} />
          </div>
        </Step>
      </ol>
      <div className="flex justify-end border-t pt-6">
        <Button
          variant="brand"
          size="lg"
          onClick={() => {
            dismissOnboarding()
            navigate("/")
          }}
        >
          Done
          <ArrowRight data-icon="inline-end" />
        </Button>
      </div>
    </div>
  )
}

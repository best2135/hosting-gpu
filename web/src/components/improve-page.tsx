import { ArrowUp, Bot, ExternalLink, LoaderCircle, MessageSquarePlus, ServerOff } from "lucide-react"
import { useEffect, useLayoutEffect, useRef, useState, type FormEvent } from "react"
import { useDashboard } from "@/app/dashboard-context"
import { MemberAvatar } from "@/components/team/member-avatar"
import { Button, buttonVariants } from "@/components/ui/button"
import { EmptyState, surface } from "@/components/ui/section-card"
import type { ImproveMessage } from "@/gen/ImproveMessage"
import type { ImproveState } from "@/gen/ImproveState"
import type { Member } from "@/gen/Member"
import { fetchImproveState, HttpError, sendImproveMessage, useJson } from "@/lib/api"
import { cn } from "@/lib/utils"

const NO_MESSAGES: ImproveMessage[] = []

type PendingMessage = {
  message: ImproveMessage
  occurrence: number
}

function countPrompt(messages: ImproveMessage[], text: string) {
  return messages.filter((message) => message.role === "user" && message.text === text).length
}

function threadStatus(status?: string) {
  switch (status) {
    case undefined:
    case "idle":
    case "completed":
      return "Idle"
    case "waiting":
      return "Waiting"
    case "interrupted":
      return "Interrupted"
    case "failed":
      return "Failed"
    case "cancelled":
      return "Cancelled"
    case "rolled_back":
      return "Rolled back"
    default:
      return "Working"
  }
}

function Message({ message, members, pending }: {
  message: ImproveMessage
  members: Member[]
  pending?: boolean
}) {
  const user = message.role === "user"
  const sender = user ? /^\[from ([^\]\r\n]+)\]\s+/.exec(message.text) : null
  const login = sender?.[1] ?? "Unknown sender"
  const member = members.find((entry) => entry.login === login)
  const text = sender ? message.text.slice(sender[0].length) : message.text

  return (
    <li className="flex gap-3">
      {user ? (
        <MemberAvatar login={login} name={member?.display_name ?? login} src={member?.profile_pic_url ?? null}
          className="size-8 text-xs" />
      ) : (
        <span aria-hidden className="grid size-8 shrink-0 place-items-center rounded-lg bg-brand/12 text-brand">
          <Bot className="size-4" />
        </span>
      )}
      <div className="min-w-0 flex-1 pt-0.5">
        <div className="mb-1 flex flex-wrap items-center gap-x-2 gap-y-1 text-xs">
          <span className="font-semibold break-all">{user ? login : message.role === "system" ? "System" : "T3 Code"}</span>
          {pending && <span className="text-muted-foreground">Pending</span>}
        </div>
        <p className={cn(
          "text-sm/6 whitespace-pre-wrap wrap-anywhere",
          user && "w-fit rounded-lg bg-muted px-3 py-1.5",
        )}>{text}</p>
      </div>
    </li>
  )
}

export function ImprovePage() {
  const { me } = useDashboard()
  const { remote: members, refresh: refreshMembers } = useJson<Member[]>("/api/members")
  const [state, setState] = useState<ImproveState>()
  const [loadError, setLoadError] = useState<string>()
  const [sendError, setSendError] = useState<string>()
  const [refresh, setRefresh] = useState(0)
  const [draft, setDraft] = useState("")
  const [posting, setPosting] = useState(false)
  const [pending, setPending] = useState<PendingMessage[]>([])
  const log = useRef<HTMLDivElement>(null)
  const follow = useRef(true)
  const lastThreadId = useRef<string | undefined>(undefined)
  // T3 may still report idle right after a send, so keep polling fast for a while.
  const fastUntil = useRef(0)
  const thread = state?.thread
  const status = posting ? "Working" : threadStatus(thread?.status)
  const busy = status === "Working"
  const history = thread?.messages ?? NO_MESSAGES

  useEffect(() => {
    const controller = new AbortController()
    let timer: ReturnType<typeof setTimeout>
    async function poll() {
      let delay = 15_000
      try {
        const next = await fetchImproveState(controller.signal)
        if (controller.signal.aborted) return
        setState(next)
        setLoadError(undefined)
        const nextThreadId = next.thread?.thread_id
        const messages = next.thread?.messages ?? NO_MESSAGES
        if (lastThreadId.current && lastThreadId.current !== nextThreadId) {
          setPending([])
        } else {
          setPending((current) => current.filter(({ message, occurrence }) => countPrompt(messages, message.text) < occurrence))
        }
        lastThreadId.current = nextThreadId
        if (threadStatus(next.thread?.status) === "Working" || Date.now() < fastUntil.current) delay = 3_000
      } catch (error) {
        if (controller.signal.aborted) return
        setLoadError(error instanceof Error ? error.message : String(error))
      }
      timer = setTimeout(() => void poll(), delay)
    }
    void poll()
    return () => {
      controller.abort()
      clearTimeout(timer)
    }
  }, [refresh])

  useEffect(() => {
    const timer = setInterval(refreshMembers, 30_000)
    return () => clearInterval(timer)
  }, [refreshMembers])

  useLayoutEffect(() => {
    if (log.current && follow.current) log.current.scrollTop = log.current.scrollHeight
  }, [history, pending])

  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault()
    const text = draft.trim()
    if (!text || posting || !state?.available || me.status !== "ok") return

    const tagged = `[from ${me.data.login}] ${text}`
    const occurrence = countPrompt(history, tagged) + pending.filter(({ message }) => message.text === tagged).length + 1
    const entry: PendingMessage = { message: { role: "user", text: tagged, created_at: null }, occurrence }
    follow.current = true
    setPending((current) => [...current, entry])
    setDraft("")
    setSendError(undefined)
    setPosting(true)
    try {
      await sendImproveMessage(text)
      fastUntil.current = Date.now() + 30_000
    } catch (error) {
      setPending((current) => current.filter((item) => item !== entry))
      setDraft(text)
      setSendError(error instanceof Error ? error.message : String(error))
      if (error instanceof HttpError && error.status === 503) {
        setState({ available: false, thread: null })
      }
    } finally {
      setPosting(false)
      setRefresh((value) => value + 1)
    }
  }

  const roster = members.status === "ok" ? members.data : []
  const disabled = !state?.available || posting || me.status !== "ok"

  return (
    <div className="mx-auto flex max-w-3xl flex-col gap-5">
      <header className="flex flex-wrap items-end justify-between gap-3">
        <div>
          <h1 className="text-2xl font-semibold tracking-tight">Improve</h1>
          <p className="text-sm text-muted-foreground">Shared T3 Code thread for hosting-gpu.</p>
        </div>
        {thread && (
          <a className={cn(buttonVariants({ variant: "outline" }), "text-muted-foreground")}
            href={thread.link} target="_blank" rel="noreferrer">
            Open in T3 (owner only) <ExternalLink data-icon="inline-end" />
          </a>
        )}
      </header>

      <section aria-label="Shared conversation" className={cn(surface, "flex min-w-0 flex-col")}>
        <div className="flex items-center justify-between gap-3 border-b px-4 py-3 sm:px-5">
          <h2 className="min-w-0 truncate text-sm font-semibold">{thread?.title ?? "Improve hosting-gpu"}</h2>
          {state?.available && (
            <span role="status" className={cn(
              "inline-flex shrink-0 items-center gap-1.5 rounded-full px-2 py-1 text-xs font-medium",
              busy ? "bg-status-busy/15 text-status-busy-fg" : "bg-muted text-muted-foreground",
            )}>
              <span aria-hidden className={cn("size-1.5 rounded-full", busy ? "bg-status-busy" : "bg-current")} />
              {status}
            </span>
          )}
        </div>

        {history.length > 0 || pending.length > 0 ? (
          <div ref={log} aria-label="Messages" role="log" tabIndex={0}
            className="min-h-40 max-h-[min(52dvh,34rem)] overflow-y-auto overscroll-contain outline-ring"
            onScroll={(event) => {
              const area = event.currentTarget
              follow.current = area.scrollHeight - area.scrollTop - area.clientHeight < 40
            }}>
            <ol className="space-y-5 px-4 py-4 sm:px-5">
              {history.map((message, index) => <Message key={index} message={message} members={roster} />)}
              {pending.map(({ message, occurrence }) => (
                <Message key={`${occurrence}:${message.text}`} message={message} members={roster} pending />
              ))}
            </ol>
          </div>
        ) : state?.available ? (
          <EmptyState tone="brand" icon={<MessageSquarePlus />} title="Suggest an improvement"
            className="px-4"
            description="Ask T3 Code to fix a bug or improve the dashboard. Everyone on the tailnet can follow the conversation. Changes land through pull requests the project owner merges." />
        ) : state ? (
          <EmptyState icon={<ServerOff />} title="Improve isn’t set up on this coordinator" className="px-4" />
        ) : !loadError && (
          <p role="status" className="flex items-center gap-2 p-5 text-sm text-muted-foreground">
            <LoaderCircle aria-hidden className="size-4 animate-spin motion-reduce:animate-none" /> Loading conversation…
          </p>
        )}

        {loadError && (
          <div role="alert" className="flex flex-wrap items-center justify-between gap-2 px-4 py-3 sm:px-5">
            <p className="text-sm text-destructive">Couldn’t load the thread. {loadError}</p>
            <Button variant="outline" onClick={() => setRefresh((value) => value + 1)}>Try again</Button>
          </div>
        )}

        {state?.available && (
          <form onSubmit={(event) => void submit(event)} className="border-t p-4 sm:px-5">
            <label htmlFor="improve-message" className="sr-only">Message</label>
            <div className="flex flex-wrap items-end gap-2 rounded-lg border border-input bg-background p-2 focus-within:ring-2 focus-within:ring-ring/40">
              <textarea id="improve-message" rows={2} value={draft} disabled={disabled}
                onChange={(event) => setDraft(event.target.value)}
                onKeyDown={(event) => {
                  if (event.key === "Enter" && !event.shiftKey && !event.nativeEvent.isComposing) {
                    event.preventDefault()
                    event.currentTarget.form?.requestSubmit()
                  }
                }}
                placeholder="Suggest a fix or improvement…"
                className="min-w-0 flex-1 resize-y px-1 py-0.5 text-base outline-none placeholder:text-muted-foreground sm:text-sm"
              />
              <Button type="submit" variant="brand" disabled={disabled || !draft.trim()}>
                {posting ? <LoaderCircle className="animate-spin motion-reduce:animate-none" /> : <ArrowUp />}
                {posting ? "Sending" : "Send"}
              </Button>
            </div>
            <p className="mt-2 hidden text-xs text-muted-foreground sm:block">Enter to send · Shift+Enter for a new line</p>
            {sendError && <p role="alert" className="mt-2 text-sm text-destructive">{sendError}</p>}
          </form>
        )}
        {!state?.available && sendError && (
          <p role="alert" className="px-4 pb-4 text-sm text-destructive sm:px-5">{sendError}</p>
        )}
      </section>
    </div>
  )
}

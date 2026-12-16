import { ArrowUp, Bot, Copy, LoaderCircle, MessagesSquare, SmilePlus } from "lucide-react"
import { useEffect, useId, useLayoutEffect, useRef, useState, type ReactNode } from "react"
import { useDashboard } from "@/app/dashboard-context"
import { MemberAvatar } from "@/components/team/member-avatar"
import { Button } from "@/components/ui/button"
import { EmptyState, surface } from "@/components/ui/section-card"
import type { ChatBot } from "@/gen/ChatBot"
import type { ChatMessage } from "@/gen/ChatMessage"
import type { ChatReaction } from "@/gen/ChatReaction"
import type { Member } from "@/gen/Member"
import { fetchChat, sendChatMessage, toggleChatReaction, useJson } from "@/lib/api"
import {
  BOT_HANDLE,
  completeMention,
  formatChatTime,
  mentionStart,
  mergeMessages,
  QUICK_REACTIONS,
  reactionsByMessage,
  segments,
  startsGroup,
  addressing,
} from "@/lib/chat"
import { cn } from "@/lib/utils"

const POLL_MS = 2_000
const BOT_NAME = "T3 Code"
const LONG_PRESS_MS = 450

/** What a message needs to show and change its reactions. */
type Reacting = {
  reactions: ChatReaction[]
  login: string | undefined
  nameOf: (login: string) => string
  picking: boolean
  onPick: (open: boolean) => void
  onReact: (emoji: string) => void
}

type Pending = { key: number; text: string }

/** `@t3` styled as a chip, without changing the width of its letters so the composer's overlay lines up. */
function Mention({ children, own }: { children: ReactNode; own?: boolean }) {
  return (
    <mark className={cn(
      "rounded-[3px] font-medium ring-2",
      own
        ? "bg-primary-foreground/20 text-primary-foreground ring-primary-foreground/20"
        : "bg-status-busy/15 text-status-busy-fg ring-status-busy/15",
    )}>{children}</mark>
  )
}

function RichText({ text, own }: { text: string; own?: boolean }) {
  return segments(text, { links: true }).map((segment, index) => {
    if (segment.kind === "mention") return <Mention key={index} own={own}>{segment.text}</Mention>
    if (segment.kind === "link") {
      return (
        <a key={index} href={segment.text} target="_blank" rel="noreferrer"
          className="underline decoration-current/40 underline-offset-2 hover:decoration-current">{segment.text}</a>
      )
    }
    return segment.text
  })
}

/** The bot's tile, or the member's Tailscale picture with initials as the fallback. */
function ChatAvatar({ message, member }: { message: ChatMessage; member: Member | undefined }) {
  if (message.author === null) {
    return (
      <span aria-hidden className="grid size-8 shrink-0 place-items-center rounded-full bg-status-busy/15 text-status-busy-fg ring-1 ring-status-busy/25">
        <Bot className="size-4" />
      </span>
    )
  }
  return (
    <MemberAvatar login={message.author} name={member?.display_name ?? message.display_name}
      src={member?.profile_pic_url ?? null} className="size-8 text-xs" />
  )
}

/** The bubble, opening the reaction picker on a long press, a right click or the hover button. */
function Reactable({ text, own, reacting, children }: { text: string; own?: boolean; reacting: Reacting; children: ReactNode }) {
  const timer = useRef<ReturnType<typeof setTimeout>>(undefined)
  const cancel = () => clearTimeout(timer.current)
  const { picking, onPick, onReact } = reacting
  useEffect(() => cancel, [])

  return (
    <div className={cn("group/bubble relative flex max-w-full items-center gap-1", own && "flex-row-reverse")}>
      <div
        className="max-w-full [-webkit-touch-callout:none]"
        onPointerDown={(event) => {
          if (event.pointerType === "mouse") return
          cancel()
          timer.current = setTimeout(() => onPick(true), LONG_PRESS_MS)
        }}
        onPointerUp={cancel}
        onPointerMove={cancel}
        onPointerCancel={cancel}
        onContextMenu={(event) => {
          event.preventDefault()
          cancel()
          onPick(true)
        }}
      >{children}</div>
      <button type="button" aria-label="Add reaction" onClick={() => onPick(!picking)}
        className="shrink-0 rounded-full p-1 text-muted-foreground opacity-0 transition-opacity group-hover/bubble:opacity-100 hover:bg-muted hover:text-foreground focus-visible:opacity-100 pointer-coarse:hidden">
        <SmilePlus className="size-4" />
      </button>
      {picking && (
        <>
          <div aria-hidden className="fixed inset-0 z-20" onClick={() => onPick(false)} />
          <div role="menu" aria-label="React"
            className={cn("absolute bottom-full z-30 mb-1.5 flex items-center gap-0.5 rounded-full border bg-popover p-1 text-popover-foreground shadow-lg", own ? "right-0" : "left-0")}
            onKeyDown={(event) => {
              if (event.key === "Escape") onPick(false)
            }}>
            {QUICK_REACTIONS.map((emoji, index) => (
              <button key={emoji} type="button" role="menuitem" autoFocus={index === 0} aria-label={`React ${emoji}`}
                onClick={() => {
                  onReact(emoji)
                  onPick(false)
                }}
                className="grid size-9 place-items-center rounded-full text-lg transition-transform hover:scale-115 hover:bg-muted focus-visible:bg-muted focus-visible:outline-none">
                {emoji}
              </button>
            ))}
            <span aria-hidden className="mx-0.5 h-6 w-px bg-border" />
            <button type="button" role="menuitem" aria-label="Copy text"
              onClick={() => {
                void navigator.clipboard?.writeText(text)
                onPick(false)
              }}
              className="grid size-9 place-items-center rounded-full text-muted-foreground hover:bg-muted hover:text-foreground focus-visible:bg-muted focus-visible:outline-none">
              <Copy className="size-4" />
            </button>
          </div>
        </>
      )}
    </div>
  )
}

/** One chip per emoji, with its count, that adds or takes back the viewer's own. */
function ReactionChips({ reacting, own }: { reacting: Reacting; own?: boolean }) {
  const { reactions, login, nameOf, onReact } = reacting
  if (reactions.length === 0) return null
  return (
    <div className={cn("flex flex-wrap gap-1 px-1", own && "justify-end")}>
      {reactions.map((reaction) => {
        const mine = login !== undefined && reaction.logins.includes(login)
        const names = reaction.logins.map(nameOf).join(", ")
        return (
          <button key={reaction.emoji} type="button" aria-pressed={mine} title={`${names} reacted with ${reaction.emoji}`}
            aria-label={`${reaction.emoji} ${reaction.logins.length}, from ${names}`}
            onClick={() => onReact(reaction.emoji)}
            className={cn(
              "inline-flex h-6 items-center gap-1 rounded-full border px-2 text-xs tabular-nums transition-colors",
              mine ? "border-primary/50 bg-primary/10 font-medium text-foreground" : "bg-card text-muted-foreground hover:bg-muted",
            )}>
            <span className="text-sm/none">{reaction.emoji}</span>{reaction.logins.length}
          </button>
        )
      })}
    </div>
  )
}

function OwnBubble({ text, time, header, pending, reacting, note }: {
  text: string
  time?: string
  header: boolean
  pending?: boolean
  reacting?: Reacting
  note?: string | null
}) {
  const bubble = (
    <p className={cn(
      "rounded-2xl rounded-br-md bg-primary px-3.5 py-2 text-sm/6 whitespace-pre-wrap text-primary-foreground wrap-anywhere",
      pending && "opacity-60",
    )}><RichText text={text} own /></p>
  )
  return (
    <li className={cn("flex flex-col items-end gap-1", header && "pt-3")}>
      {header && (
        <span className="px-1 text-xs text-muted-foreground">{pending ? "Sending…" : time}</span>
      )}
      <div className="flex max-w-[85%] flex-col items-end gap-1 sm:max-w-[75%]">
        {reacting ? <Reactable text={text} own reacting={reacting}>{bubble}</Reactable> : bubble}
        {note && <span className="px-1 text-xs text-muted-foreground">{note}</span>}
        {reacting && <ReactionChips reacting={reacting} own />}
      </div>
    </li>
  )
}

function OtherBubble({ message, member, header, reacting }: {
  message: ChatMessage
  member: Member | undefined
  header: boolean
  reacting: Reacting
}) {
  const bot = message.author === null
  const name = bot ? BOT_NAME : message.from_agent ? message.display_name : member?.display_name ?? message.display_name
  const note = addressing(message, reacting.nameOf)
  return (
    <li className={cn("flex gap-2.5", header && "pt-3")}>
      <div className="w-8 shrink-0">{header && <ChatAvatar message={message} member={member} />}</div>
      <div className="flex min-w-0 max-w-[85%] flex-col items-start gap-1 sm:max-w-[75%]">
        {header && (
          <span className="flex items-baseline gap-2 px-1 text-xs">
            <span className="font-semibold">{name}</span>
            <span className="text-muted-foreground">{formatChatTime(message.created_at_ms)}</span>
          </span>
        )}
        <Reactable text={message.text} reacting={reacting}>
          <p className={cn(
            "max-w-full rounded-2xl px-3.5 py-2 text-sm/6 whitespace-pre-wrap wrap-anywhere",
            header && "rounded-tl-md",
            bot ? "border bg-card" : "bg-muted",
          )}><RichText text={message.text} /></p>
        </Reactable>
        {note && <span className="px-1 text-xs text-muted-foreground">{note}</span>}
        <ReactionChips reacting={reacting} />
      </div>
    </li>
  )
}

function WorkingRow() {
  return (
    <li className="flex items-center gap-2.5 pt-3" role="status">
      <span aria-hidden className="grid size-8 shrink-0 place-items-center rounded-full bg-status-busy/15 text-status-busy-fg ring-1 ring-status-busy/25">
        <Bot className="size-4" />
      </span>
      <span className="inline-flex items-center gap-2 rounded-2xl border bg-card px-3.5 py-2 text-sm text-muted-foreground">
        <span aria-hidden className="flex gap-1">
          {[0, 150, 300].map((delay) => (
            <span key={delay} className="size-1.5 animate-bounce rounded-full bg-status-busy motion-reduce:animate-none"
              style={{ animationDelay: `${delay}ms` }} />
          ))}
        </span>
        {BOT_NAME} is working…
      </span>
    </li>
  )
}

function Composer({ onSend, offerMention, disabled }: {
  onSend: (text: string) => void
  offerMention: boolean
  disabled: boolean
}) {
  const [draft, setDraft] = useState("")
  const [caret, setCaret] = useState(0)
  const [dismissed, setDismissed] = useState<number | null>(null)
  const field = useRef<HTMLTextAreaElement>(null)
  const mirror = useRef<HTMLDivElement>(null)
  // Where to put the caret once a completed mention renders.
  const placeCaret = useRef<number | null>(null)
  const listId = useId()
  const start = offerMention ? mentionStart(draft, caret) : null
  const suggesting = start !== null && start !== dismissed

  useLayoutEffect(() => {
    const element = field.current
    if (!element) return
    element.style.height = "auto"
    element.style.height = `${Math.min(element.scrollHeight, 176)}px`
    if (placeCaret.current !== null) {
      element.setSelectionRange(placeCaret.current, placeCaret.current)
      placeCaret.current = null
    }
    if (mirror.current) mirror.current.scrollTop = element.scrollTop
  }, [draft])

  function update(text: string, at: number) {
    setDraft(text)
    setCaret(at)
  }

  function accept() {
    if (start === null) return
    const next = completeMention(draft, start, caret)
    placeCaret.current = next.caret
    update(next.text, next.caret)
  }

  function send() {
    const text = draft.trim()
    if (!text || disabled) return
    onSend(text)
    update("", 0)
  }

  return (
    <div className="relative">
      {suggesting && (
        <div id={listId} role="listbox" aria-label="Mention"
          className="absolute bottom-full left-0 z-20 mb-2 w-72 max-w-full rounded-xl border bg-popover p-1 text-popover-foreground shadow-lg">
          <button type="button" role="option" aria-selected id={`${listId}-bot`} tabIndex={-1}
            onMouseDown={(event) => event.preventDefault()} onClick={accept}
            className="flex w-full items-center gap-2.5 rounded-lg bg-muted px-2.5 py-2 text-left text-sm">
            <span aria-hidden className="grid size-7 shrink-0 place-items-center rounded-full bg-status-busy/15 text-status-busy-fg">
              <Bot className="size-3.5" />
            </span>
            <span className="min-w-0">
              <span className="block font-medium"><Mention>{BOT_HANDLE}</Mention></span>
              <span className="block text-xs text-muted-foreground">Ask the bot to work on something</span>
            </span>
          </button>
        </div>
      )}
      <div className="flex items-end gap-2 rounded-2xl border bg-card p-1.5 pl-0 shadow-xs transition-colors focus-within:border-ring/70">
        <div className="relative min-w-0 flex-1">
          <div ref={mirror} aria-hidden
            className="pointer-events-none absolute inset-0 overflow-hidden px-3.5 py-1.5 text-base/6 whitespace-pre-wrap wrap-break-word [scrollbar-gutter:stable] sm:text-sm/6">
            {segments(draft).map((segment, index) =>
              segment.kind === "mention" ? <Mention key={index}>{segment.text}</Mention> : segment.text)}
            {"​"}
          </div>
          <textarea
            ref={field}
            rows={1}
            value={draft}
            aria-label="Message"
            aria-autocomplete="list"
            aria-expanded={suggesting}
            aria-controls={suggesting ? listId : undefined}
            aria-activedescendant={suggesting ? `${listId}-bot` : undefined}
            placeholder="Message everyone…"
            className="relative block w-full resize-none bg-transparent px-3.5 py-1.5 text-base/6 wrap-break-word text-transparent caret-foreground outline-none [scrollbar-gutter:stable] placeholder:text-muted-foreground sm:text-sm/6"
            onChange={(event) => {
              update(event.target.value, event.target.selectionStart)
              setDismissed(null)
            }}
            onSelect={(event) => setCaret(event.currentTarget.selectionStart)}
            onScroll={(event) => {
              if (mirror.current) mirror.current.scrollTop = event.currentTarget.scrollTop
            }}
            onKeyDown={(event) => {
              if (event.nativeEvent.isComposing) return
              if (suggesting && (event.key === "Enter" || event.key === "Tab")) {
                event.preventDefault()
                accept()
              } else if (suggesting && event.key === "Escape") {
                event.preventDefault()
                setDismissed(start)
              } else if (event.key === "Enter" && !event.shiftKey) {
                event.preventDefault()
                send()
              }
            }}
          />
        </div>
        <Button size="icon" variant="brand" aria-label="Send" className="rounded-full"
          disabled={disabled || !draft.trim()} onClick={send}>
          <ArrowUp />
        </Button>
      </div>
    </div>
  )
}

function BotStatus({ bot }: { bot: ChatBot }) {
  const working = bot === "working"
  return (
    <span role="status" className={cn(
      "inline-flex shrink-0 items-center gap-1.5 rounded-full px-2.5 py-1 text-xs font-medium",
      working ? "bg-status-busy/15 text-status-busy-fg" : "bg-muted text-muted-foreground",
    )}>
      <Bot aria-hidden className="size-3.5" />
      {bot === "unavailable" ? "Bot not set up" : working ? `${BOT_NAME} is working` : `${BOT_NAME} is idle`}
    </span>
  )
}

export function ChatPage() {
  const { me } = useDashboard()
  const { remote: members, refresh: refreshMembers } = useJson<Member[]>("/api/members")
  const [messages, setMessages] = useState<ChatMessage[]>([])
  const [reactions, setReactions] = useState<Map<number, ChatReaction[]>>(new Map())
  const [picking, setPicking] = useState<number | null>(null)
  const [bot, setBot] = useState<ChatBot>()
  const [loadError, setLoadError] = useState<string>()
  const [sendError, setSendError] = useState<string>()
  const [pending, setPending] = useState<Pending[]>([])
  const [restart, setRestart] = useState(0)
  // Only polls move the cursor: a message this page sent can be newer than ones it has not fetched yet.
  const cursor = useRef<number | undefined>(undefined)
  const nextKey = useRef(0)
  const log = useRef<HTMLDivElement>(null)
  const follow = useRef(true)
  const login = me.status === "ok" ? me.data.login : undefined
  const roster = new Map((members.status === "ok" ? members.data : []).map((member) => [member.login, member]))

  useEffect(() => {
    const controller = new AbortController()
    let timer: ReturnType<typeof setTimeout>
    async function poll() {
      try {
        const state = await fetchChat(cursor.current, controller.signal)
        const last = state.messages.at(-1)
        if (last) cursor.current = Math.max(cursor.current ?? 0, last.id)
        setMessages((current) => mergeMessages(current, state.messages))
        setReactions(reactionsByMessage(state.reactions))
        setBot(state.bot)
        setLoadError(undefined)
      } catch (error) {
        if (controller.signal.aborted) return
        setLoadError(error instanceof Error ? error.message : String(error))
      }
      timer = setTimeout(() => void poll(), POLL_MS)
    }
    void poll()
    return () => {
      controller.abort()
      clearTimeout(timer)
    }
  }, [restart])

  useEffect(() => {
    const timer = setInterval(refreshMembers, 30_000)
    return () => clearInterval(timer)
  }, [refreshMembers])

  useLayoutEffect(() => {
    if (log.current && follow.current) log.current.scrollTop = log.current.scrollHeight
  }, [messages, pending, bot])

  async function send(text: string) {
    const entry = { key: nextKey.current++, text }
    follow.current = true
    setPending((current) => [...current, entry])
    setSendError(undefined)
    try {
      const message = await sendChatMessage(text)
      setMessages((current) => mergeMessages(current, [message]))
    } catch (error) {
      setSendError(`Couldn’t send “${text}”. ${error instanceof Error ? error.message : String(error)}`)
    } finally {
      setPending((current) => current.filter((item) => item !== entry))
    }
  }

  async function react(id: number, emoji: string) {
    setSendError(undefined)
    try {
      const updated = await toggleChatReaction(id, emoji)
      setReactions((current) => new Map(current).set(id, updated))
    } catch (error) {
      setSendError(`Couldn’t react with ${emoji}. ${error instanceof Error ? error.message : String(error)}`)
    }
  }

  const nameOf = (author: string) => author === login
    ? "You"
    : roster.get(author)?.display_name ?? messages.find((message) => message.author === author)?.display_name ?? author
  const reactingTo = (message: ChatMessage): Reacting => ({
    reactions: reactions.get(message.id) ?? [],
    login,
    nameOf,
    picking: picking === message.id,
    onPick: (open) => setPicking(open ? message.id : null),
    onReact: (emoji) => void react(message.id, emoji),
  })

  const loaded = bot !== undefined
  const lastOwn = messages.at(-1)?.author === login && login !== undefined

  return (
    <div className="mx-auto flex h-[calc(100dvh-7.5rem)] min-h-[28rem] max-w-3xl flex-col gap-4 sm:h-[calc(100dvh-9.5rem)]">
      <header className="flex flex-wrap items-end justify-between gap-3">
        <div>
          <h1 className="text-2xl font-semibold tracking-tight">Chat</h1>
          <p className="text-sm text-muted-foreground">Everyone on the tailnet, plus the {BOT_NAME} bot.</p>
        </div>
        {bot && <BotStatus bot={bot} />}
      </header>

      <section aria-label="Group chat" className={cn(surface, "flex min-h-0 flex-1 flex-col overflow-hidden")}>
        <div ref={log} aria-label="Messages" role="log" tabIndex={0}
          className="min-h-0 flex-1 overflow-y-auto overscroll-contain outline-ring"
          onScroll={(event) => {
            const area = event.currentTarget
            follow.current = area.scrollHeight - area.scrollTop - area.clientHeight < 40
          }}>
          {messages.length > 0 || pending.length > 0 ? (
            <ol className="flex flex-col gap-1 px-3 pt-1 pb-4 sm:px-5">
              {messages.map((message, index) => {
                const header = startsGroup(message, messages[index - 1])
                // Your agent's messages are its own, not yours.
                return message.author !== null && message.author === login && !message.from_agent ? (
                  <OwnBubble key={message.id} text={message.text} header={header}
                    time={formatChatTime(message.created_at_ms)} reacting={reactingTo(message)}
                    note={addressing(message, nameOf)} />
                ) : (
                  <OtherBubble key={message.id} message={message} header={header} reacting={reactingTo(message)}
                    member={message.author === null ? undefined : roster.get(message.author)} />
                )
              })}
              {pending.map((entry, index) => (
                <OwnBubble key={`pending-${entry.key}`} text={entry.text} header={index === 0 && !lastOwn} pending />
              ))}
              {bot === "working" && <WorkingRow />}
            </ol>
          ) : loaded ? (
            <EmptyState tone="brand" icon={<MessagesSquare />} title="Say hello" className="h-full px-4"
              description={`Chat with everyone on the tailnet. Tag ${BOT_HANDLE} when you want ${BOT_NAME} to fix a bug or build something; it opens pull requests the project owner merges.`} />
          ) : !loadError && (
            <p role="status" className="flex items-center gap-2 p-5 text-sm text-muted-foreground">
              <LoaderCircle aria-hidden className="size-4 animate-spin motion-reduce:animate-none" /> Loading chat…
            </p>
          )}
        </div>

        {loadError && (
          <div role="alert" className="flex flex-wrap items-center justify-between gap-2 border-t px-4 py-3 sm:px-5">
            <p className="text-sm text-destructive">Couldn’t load the chat. {loadError}</p>
            <Button variant="outline" onClick={() => setRestart((value) => value + 1)}>Try again</Button>
          </div>
        )}

        <div className="border-t p-3 sm:px-5 sm:py-4">
          <Composer onSend={(text) => void send(text)} offerMention={bot !== "unavailable"} disabled={!login || !loaded} />
          <p className="mt-2 flex flex-wrap justify-between gap-x-3 gap-y-1 px-1 text-xs text-muted-foreground">
            {bot === "unavailable" ? (
              <span>The bot isn’t set up on this coordinator, so <Mention>{BOT_HANDLE}</Mention> only reaches people.</span>
            ) : (
              <span>Tag <Mention>{BOT_HANDLE}</Mention> to ask the bot to build something.</span>
            )}
            <span className="hidden sm:inline">Enter to send · Shift+Enter for a new line</span>
          </p>
          {sendError && <p role="alert" className="mt-2 px-1 text-sm text-destructive">{sendError}</p>}
        </div>
      </section>
    </div>
  )
}

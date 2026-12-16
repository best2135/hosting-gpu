import type { ChatMessage } from "../gen/ChatMessage.ts"
import type { ChatReaction } from "../gen/ChatReaction.ts"

/** Tagging the bot with this sends a chat message to T3 Code. Mirrors `HANDLE` in crates/coordinator/src/chat.rs. */
export const BOT_HANDLE = "@t3"

const WORD = String.raw`[\p{L}\p{N}_]`
/** The handle in any case, not inside a word or an email address, as the coordinator matches it. */
const MENTION = new RegExp(String.raw`(?<!${WORD})${BOT_HANDLE}(?!${WORD})`, "giu")
const LINK = /https?:\/\/[^\s<>]*[^\s<>.,;:!?)'"]/g

export type Segment = { kind: "text" | "mention" | "link"; text: string }

export function mentionsBot(text: string): boolean {
  return new RegExp(MENTION).test(text)
}

/** Splits `text` into plain runs, bot mentions and, when `links` is set, web links. */
export function segments(text: string, { links = false } = {}): Segment[] {
  const found = (pattern: RegExp, kind: Segment["kind"]) => [...text.matchAll(pattern)].map((match) => ({ kind, match }))
  const matches = [...found(MENTION, "mention"), ...(links ? found(LINK, "link") : [])]
  matches.sort((a, b) => a.match.index - b.match.index)

  const result: Segment[] = []
  let at = 0
  for (const { kind, match } of matches) {
    if (match.index < at) continue
    if (match.index > at) result.push({ kind: "text", text: text.slice(at, match.index) })
    result.push({ kind, text: match[0] })
    at = match.index + match[0].length
  }
  if (at < text.length) result.push({ kind: "text", text: text.slice(at) })
  return result
}

/** `messages` with `incoming` added, oldest first, one copy of each. */
export function mergeMessages(messages: ChatMessage[], incoming: ChatMessage[]): ChatMessage[] {
  if (incoming.length === 0) return messages
  const byId = new Map(messages.map((message) => [message.id, message]))
  for (const message of incoming) byId.set(message.id, message)
  return [...byId.values()].sort((a, b) => a.id - b.id)
}

/** Where the `@` word that ends at `caret` starts, if it could still become the bot's handle. */
export function mentionStart(text: string, caret: number): number | null {
  const word = new RegExp(String.raw`(?:^|\s)(@${WORD}*)$`, "u").exec(text.slice(0, caret))?.[1]
  if (word === undefined || !BOT_HANDLE.startsWith(word.toLowerCase())) return null
  return caret - word.length
}

/** Replaces the `@` word from `start` to `caret` with the handle and a space. */
export function completeMention(text: string, start: number, caret: number): { text: string; caret: number } {
  const after = text.slice(caret).replace(/^ /, "")
  const before = `${text.slice(0, start)}${BOT_HANDLE} `
  return { text: before + after, caret: before.length }
}

/** Whether `message` starts a new run, rather than continuing the previous sender's recent one. */
export function startsGroup(message: ChatMessage, previous: ChatMessage | undefined): boolean {
  return previous === undefined
    || previous.author !== message.author
    || previous.from_agent !== message.from_agent
    || message.created_at_ms - previous.created_at_ms > 5 * 60_000
}

/** Who a message addressed to one member's agent is for, and whether it still waits. */
export function addressing(message: ChatMessage, nameOf: (login: string) => string): string | null {
  if (message.to === null) return null
  const waiting = message.delivered_at_ms === null ? " · waiting for one of their machines" : ""
  return `To ${nameOf(message.to)}’s agent${waiting}`
}

export function formatChatTime(ms: number, now = Date.now()): string {
  const at = new Date(ms)
  const time = at.toLocaleTimeString(undefined, { hour: "numeric", minute: "2-digit" })
  if (at.toDateString() === new Date(now).toDateString()) return time
  return `${at.toLocaleDateString(undefined, { month: "short", day: "numeric" })}, ${time}`
}

/** The emoji offered when someone long-presses a message. Mirrored in the Android app's ChatScreen.kt. */
export const QUICK_REACTIONS = ["👍", "❤️", "😂", "😮", "😢", "🔥", "🎉", "👀"]

/** `reactions` by message ID, each message's in the order the coordinator sent them. */
export function reactionsByMessage(reactions: ChatReaction[]): Map<number, ChatReaction[]> {
  const byMessage = new Map<number, ChatReaction[]>()
  for (const reaction of reactions) {
    const list = byMessage.get(reaction.message_id)
    if (list) list.push(reaction)
    else byMessage.set(reaction.message_id, [reaction])
  }
  return byMessage
}

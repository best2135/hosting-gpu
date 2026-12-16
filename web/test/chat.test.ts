import assert from "node:assert/strict"
import { test } from "node:test"
import type { ChatMessage } from "../src/gen/ChatMessage.ts"
import { addressing, completeMention, mentionStart, mentionsBot, mergeMessages, reactionsByMessage, segments, startsGroup } from "../src/lib/chat.ts"

function message(id: number, author: string | null, minutes = 0): ChatMessage {
  return {
    id, author, display_name: author ?? "T3 Code", text: `m${id}`, created_at_ms: minutes * 60_000, to_bot: false,
    to: null, reply_to: null, from_agent: false, delivered_at_ms: null,
  }
}

test("a member's agent is its own speaker, and addressed messages say whether they wait", () => {
  const human = message(1, "dhruv@github")
  const agent = { ...message(2, "dhruv@github"), from_agent: true, to: "joshua@github" }
  assert.ok(startsGroup(agent, human))
  const nameOf = (login: string) => login.split("@")[0]
  assert.equal(addressing(human, nameOf), null)
  assert.equal(addressing(agent, nameOf), "To joshua’s agent · waiting for one of their machines")
  assert.equal(addressing({ ...agent, delivered_at_ms: 5 }, nameOf), "To joshua’s agent")
})

test("mentionsBot matches the handle as a whole word, like the coordinator", () => {
  for (const text of ["@t3 sort hosts", "hey @T3, sort hosts", "(@t3)", "ok @t3"]) assert.ok(mentionsBot(text), text)
  for (const text of ["sort hosts", "mail me@t3.dev", "@t3x", "@t3_bot", "t3 sort hosts"]) assert.ok(!mentionsBot(text), text)
})

test("segments marks mentions and, when asked, links", () => {
  assert.deepEqual(segments("hi @T3 see https://github.com/x/y/pull/4."), [
    { kind: "text", text: "hi " },
    { kind: "mention", text: "@T3" },
    { kind: "text", text: " see https://github.com/x/y/pull/4." },
  ])
  assert.deepEqual(segments("see https://github.com/x/y/pull/4.", { links: true }), [
    { kind: "text", text: "see " },
    { kind: "link", text: "https://github.com/x/y/pull/4" },
    { kind: "text", text: "." },
  ])
})

test("mentionStart offers the handle only while an @ word could still become it", () => {
  assert.equal(mentionStart("@", 1), 0)
  assert.equal(mentionStart("hey @T", 6), 4)
  assert.equal(mentionStart("hey @t3", 7), 4)
  assert.equal(mentionStart("hey @x", 6), null)
  assert.equal(mentionStart("me@t", 4), null)
  assert.equal(mentionStart("@t3 ", 4), null)
})

test("completeMention replaces the partial handle and places the caret after it", () => {
  assert.deepEqual(completeMention("hey @t fix it", 4, 6), { text: "hey @t3 fix it", caret: 8 })
  assert.deepEqual(completeMention("@", 0, 1), { text: "@t3 ", caret: 4 })
})

test("mergeMessages keeps one copy of each message in id order", () => {
  const merged = mergeMessages([message(1, "a"), message(3, "a")], [message(2, "b"), message(3, "a")])
  assert.deepEqual(merged.map((entry) => entry.id), [1, 2, 3])
})

test("startsGroup breaks on a new sender or a five-minute gap", () => {
  assert.ok(startsGroup(message(1, "a"), undefined))
  assert.ok(!startsGroup(message(2, "a", 4), message(1, "a")))
  assert.ok(startsGroup(message(2, "a", 6), message(1, "a")))
  assert.ok(startsGroup(message(2, null), message(1, "a")))
})

test("reactionsByMessage groups by message and keeps the coordinator's order", () => {
  const byMessage = reactionsByMessage([
    { message_id: 1, emoji: "🎉", logins: ["a"] },
    { message_id: 1, emoji: "👍", logins: ["b", "a"] },
    { message_id: 3, emoji: "❤️", logins: ["c"] },
  ])
  assert.deepEqual([...byMessage.keys()], [1, 3])
  assert.deepEqual(byMessage.get(1)?.map((r) => r.emoji), ["🎉", "👍"])
  assert.equal(byMessage.get(2), undefined)
})

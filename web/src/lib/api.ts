import { useCallback, useEffect, useState } from "react"
import type { Engine } from "@/gen/Engine"
import type { EngineInstall } from "@/gen/EngineInstall"
import type { HostId } from "@/gen/HostId"
import type { ChatMessage } from "@/gen/ChatMessage"
import type { ChatReaction } from "@/gen/ChatReaction"
import type { ChatState } from "@/gen/ChatState"
import type { JobDetail } from "@/gen/JobDetail"
import type { JobId } from "@/gen/JobId"
import type { TaskId } from "@/gen/TaskId"

export type Remote<T> =
  | { status: "loading" }
  | { status: "ok"; data: T; fetchedAt: number }
  /** `httpStatus` is set when the server answered; a network failure leaves it out. */
  | { status: "error"; message: string; httpStatus?: number }

export class HttpError extends Error {
  readonly status: number
  constructor(response: Response, detail?: string) {
    super(detail || `${response.status} ${response.statusText}`)
    this.status = response.status
  }
}

export async function fetchJson<T>(url: string, signal?: AbortSignal): Promise<T> {
  const response = await fetch(url, { signal })
  if (!response.ok) throw new HttpError(response)
  return (await response.json()) as T
}

/**
 * GETs `url` whenever it changes, or stays loading while it is null. `retry` refetches the same url and shows loading
 * meanwhile. `refresh` refetches in the background: the last answer stays until a new one arrives, and good data
 * survives a failed refresh.
 */
export function useJson<T>(url: string | null): { remote: Remote<T>; retry: () => void; refresh: () => void } {
  const [result, setResult] = useState<{ url: string; nonce: number; remote: Remote<T> }>()
  const [nonce, setNonce] = useState(0)
  const [refreshes, setRefreshes] = useState(0)

  useEffect(() => {
    if (url === null) return
    const controller = new AbortController()
    fetchJson<T>(url, controller.signal).then(
      (data) => setResult({ url, nonce, remote: { status: "ok", data, fetchedAt: Date.now() } }),
      (error: unknown) => {
        if (controller.signal.aborted) return
        const httpStatus = error instanceof HttpError ? error.status : undefined
        setResult((previous) =>
          previous?.url === url && previous.nonce === nonce && previous.remote.status === "ok"
            ? previous
            : { url, nonce, remote: { status: "error", message: String(error), httpStatus } },
        )
      },
    )
    return () => controller.abort()
  }, [url, nonce, refreshes])

  const retry = useCallback(() => setNonce((n) => n + 1), [])
  const refresh = useCallback(() => setRefreshes((n) => n + 1), [])
  const current = result && result.url === url && result.nonce === nonce ? result.remote : undefined
  return { remote: current ?? { status: "loading" }, retry, refresh }
}

const PAUSE_ERRORS: Record<number, string> = {
  403: "Only the host's owner can pause it.",
  404: "This host no longer exists.",
  409: "The host is offline.",
  503: "The host's agent isn't responding. Try again in a few seconds.",
}

export async function setHostPaused(id: HostId, paused: boolean): Promise<void> {
  const response = await fetch(`/api/hosts/${encodeURIComponent(id)}/pause`, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ paused }),
  })
  if (!response.ok) {
    throw new Error(PAUSE_ERRORS[response.status] ?? `${response.status} ${response.statusText}`)
  }
}

/** The coordinator's plain-text reason, which for engine changes is the agent's own words. */
async function failure(response: Response): Promise<HttpError> {
  const body = (await response.text()).trim()
  return new HttpError(response, body || undefined)
}

/** The latest chat messages, or only those after `after`. */
export async function fetchChat(after: number | undefined, signal: AbortSignal): Promise<ChatState> {
  const response = await fetch(after === undefined ? "/api/chat" : `/api/chat?after=${after}`, { signal })
  if (!response.ok) throw await failure(response)
  return response.json()
}

export async function sendChatMessage(text: string): Promise<ChatMessage> {
  const response = await fetch("/api/chat", {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ text }),
  })
  if (!response.ok) throw await failure(response)
  return response.json()
}

/** Adds the caller's `emoji` to message `id`, or takes it back. Answers with the message's reactions. */
export async function toggleChatReaction(id: number, emoji: string): Promise<ChatReaction[]> {
  const response = await fetch(`/api/chat/${id}/reactions`, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ emoji }),
  })
  if (!response.ok) throw await failure(response)
  return response.json()
}

/** Resolves once the host's agent has checked and saved the path. */
export async function addEngine(
  id: HostId,
  engine: Engine,
  path: string,
  version?: string,
): Promise<EngineInstall> {
  const response = await fetch(`/api/hosts/${encodeURIComponent(id)}/engines`, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ engine, path, version }),
  })
  if (!response.ok) throw await failure(response)
  return (await response.json()) as EngineInstall
}

export async function removeEngine(id: HostId, path: string): Promise<void> {
  const query = new URLSearchParams({ path })
  const response = await fetch(`/api/hosts/${encodeURIComponent(id)}/engines?${query}`, { method: "DELETE" })
  if (!response.ok) throw await failure(response)
}

export async function fetchJobDetail(id: JobId, signal?: AbortSignal): Promise<JobDetail> {
  return fetchJson<JobDetail>(`/api/jobs/${encodeURIComponent(id)}`, signal)
}

const CANCEL_ERRORS: Record<number, string> = {
  403: "Only the job's submitter can cancel it.",
  404: "This job no longer exists.",
  409: "This job has already ended.",
}

export async function cancelJob(id: JobId): Promise<void> {
  const response = await fetch(`/api/jobs/${encodeURIComponent(id)}/cancel`, { method: "POST" })
  if (!response.ok) {
    const body = (await response.text()).trim()
    throw new HttpError(response, CANCEL_ERRORS[response.status] ?? (body || `${response.status} ${response.statusText}`))
  }
}

export async function fetchTaskLog(id: TaskId, signal?: AbortSignal): Promise<string[]> {
  const response = await fetch(`/api/tasks/${encodeURIComponent(id)}/log`, { signal })
  if (!response.ok) throw new HttpError(response)
  const text = await response.text()
  if (text.length === 0) return []
  const lines = text.split(/\r?\n/)
  if (lines.at(-1) === "") lines.pop()
  return lines
}

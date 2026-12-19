import type { AgentSession } from '@waku/client'
import { proxy, readonly } from 'onyxia/valtio'

const key = 'goddard.one.unseen-replies.v1'
type State = {
  watermarks: Record<string, number>
  manualVersions: Record<string, number>
  setDaemon(address: string, reset?: boolean): void
  seed(sessions: readonly AgentSession[]): void
  markAllSeen(sessions: readonly AgentSession[]): void
  markSeen(session: AgentSession): void
  markManyUnread(sessions: readonly AgentSession[]): void
  markUnread(session: AgentSession): void
}

/** Per-daemon reply watermarks; history present on first connection is read. */
export function createUnseenReplies() {
  let address = ''
  let firstContact = true
  function readAll(
    fallback: Record<string, Record<string, number>> = {},
  ): Record<string, Record<string, number>> {
    try {
      const raw = globalThis.localStorage?.getItem(key)
      if (raw == null) return fallback
      const parsed = JSON.parse(raw)
      if (parsed && typeof parsed === 'object' && !Array.isArray(parsed)) return parsed
    } catch {
      /* Disposable local preferences may be malformed. */
    }
    return fallback
  }
  let all = readAll()
  const state$ = proxy<State>({
    watermarks: {},
    manualVersions: {},
    setDaemon,
    seed,
    markAllSeen,
    markSeen,
    markManyUnread,
    markUnread,
  })
  function persist() {
    try {
      const latest = readAll(all)
      latest[address] = { ...state$.watermarks }
      globalThis.localStorage?.setItem(key, JSON.stringify(latest))
      all = latest
    } catch {
      /* Keep the in-memory state. */
    }
  }
  function setDaemon(next: string, reset = false) {
    if (address === next) return
    address = next
    all = readAll(all)
    state$.manualVersions = {}
    firstContact = reset || !Object.prototype.hasOwnProperty.call(all, next)
    const stored = reset ? undefined : all[next]
    state$.watermarks =
      stored && typeof stored === 'object' && !Array.isArray(stored) ? { ...stored } : {}
  }
  function seed(sessions: readonly AgentSession[]) {
    if (!address) return
    let changed = firstContact
    for (const session of sessions) {
      if (typeof state$.watermarks[session.id] === 'number') continue
      state$.watermarks[session.id] = firstContact ? (session.last_reply_at ?? 0) : 0
      changed = true
    }
    firstContact = false
    if (!changed) return
    all[address] = { ...state$.watermarks }
    persist()
  }
  function markSeen(session: AgentSession) {
    markAllSeen([session])
  }
  function markAllSeen(sessions: readonly AgentSession[]) {
    if (!address) return
    let changed = false
    for (const session of sessions) {
      const seen = state$.watermarks[session.id] ?? 0
      const reply = session.last_reply_at ?? 0
      if (seen >= reply) continue
      state$.watermarks[session.id] = reply
      changed = true
    }
    if (!changed) return
    all[address] = { ...state$.watermarks }
    persist()
  }
  function markUnread(session: AgentSession) {
    markManyUnread([session])
  }
  function markManyUnread(sessions: readonly AgentSession[]) {
    if (!address || !sessions.length) return
    for (const session of sessions) {
      state$.watermarks[session.id] = -1
      state$.manualVersions[session.id] = (state$.manualVersions[session.id] ?? 0) + 1
    }
    all[address] = { ...state$.watermarks }
    persist()
  }
  return readonly(state$)
}

export function hasUnseenReply(
  session: AgentSession,
  watermarks: Readonly<Record<string, number>>,
) {
  const seen = watermarks[session.id]
  return (
    seen === -1 ||
    (seen !== undefined && session.last_reply_at != null && session.last_reply_at > seen)
  )
}

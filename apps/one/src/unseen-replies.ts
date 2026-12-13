import type { AgentSession } from '@waku/client'
import { proxy, readonly } from 'onyxia/valtio'

const key = 'goddard.one.unseen-replies.v1'
type State = {
  watermarks: Record<string, number>
  manualVersions: Record<string, number>
  setDaemon(address: string): void
  seed(sessions: readonly AgentSession[]): void
  markSeen(session: AgentSession): void
  markUnread(session: AgentSession): void
}

/** Per-daemon reply watermarks; history present on first connection is read. */
export function createUnseenReplies() {
  let address = ''
  let firstContact = true
  let all: Record<string, Record<string, number>> = {}
  try {
    const parsed = JSON.parse(globalThis.localStorage?.getItem(key) ?? '{}')
    if (parsed && typeof parsed === 'object' && !Array.isArray(parsed)) all = parsed
  } catch {
    /* Disposable local preferences may be malformed. */
  }
  const state$ = proxy<State>({
    watermarks: {},
    manualVersions: {},
    setDaemon,
    seed,
    markSeen,
    markUnread,
  })
  function persist() {
    try {
      globalThis.localStorage?.setItem(key, JSON.stringify(all))
    } catch {
      /* Keep the in-memory state. */
    }
  }
  function setDaemon(next: string) {
    if (address === next) return
    address = next
    state$.manualVersions = {}
    firstContact = !Object.prototype.hasOwnProperty.call(all, next)
    const stored = all[next]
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
    if (!address) return
    const seen = state$.watermarks[session.id] ?? 0
    const reply = session.last_reply_at ?? 0
    if (seen >= reply) return
    state$.watermarks[session.id] = reply
    all[address] = { ...state$.watermarks }
    persist()
  }
  function markUnread(session: AgentSession) {
    if (!address) return
    state$.watermarks[session.id] = -1
    state$.manualVersions[session.id] = (state$.manualVersions[session.id] ?? 0) + 1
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

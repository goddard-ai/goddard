import type { AgentSession } from '@waku/client'
import { proxy, readonly } from 'onyxia/valtio'

const key = 'goddard.one.unseen-replies.v1'
type State = {
  watermarks: Record<string, number>
  manualVersions: Record<string, number>
  setDaemon(address: string | null, legacy?: ReadonlySet<string>): void
  seed(sessions: readonly AgentSession[]): void
  markAllSeen(sessions: readonly AgentSession[]): void
  markSeen(session: AgentSession): void
  markManyUnread(sessions: readonly AgentSession[]): void
  markUnread(session: AgentSession): void
}

// GPUI stores the time a task was marked unread, not a last-read
// watermark. Import membership only, including manual marks without a reply.
export function legacyUnseenCompletions(value: unknown): ReadonlySet<string> | undefined {
  if (!value || typeof value !== 'object') return
  const { app_state_version, unseen_completions } = value as Record<string, unknown>
  if (
    app_state_version !== 1 ||
    !unseen_completions ||
    typeof unseen_completions !== 'object' ||
    Array.isArray(unseen_completions)
  )
    return
  const ids = new Set<string>()
  for (const [id, time] of Object.entries(unseen_completions)) {
    if (typeof time === 'number' && Number.isSafeInteger(time) && time >= 0) ids.add(id)
  }
  return ids
}

/** Per-daemon reply watermarks; history present on first connection is read. */
export function createUnseenReplies() {
  // Unbound stores ignore events. A connection without a persistent
  // identity keeps its marks in memory for this connection only.
  let address: string | null | undefined
  let imported: ReadonlySet<string> | undefined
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
  function persist(changed: string[], seeding = false) {
    if (!address) return
    // Another window can mark a different task while this catalog is open.
    // Merge just this action, and let an existing mark win over initial seeding.
    all = readAll(all)
    const latest = { ...all[address] }
    for (const id of changed) {
      if (seeding && typeof latest[id] === 'number') state$.watermarks[id] = latest[id]!
      else latest[id] = state$.watermarks[id]!
    }
    all[address] = latest
    try {
      globalThis.localStorage?.setItem(key, JSON.stringify(all))
    } catch {
      /* Keep the in-memory state. */
    }
  }
  function setDaemon(next: string | null, legacy?: ReadonlySet<string>) {
    if (address === next) return
    address = next
    all = readAll(all)
    state$.manualVersions = {}
    firstContact = next === null || !Object.prototype.hasOwnProperty.call(all, next)
    imported = firstContact ? legacy : undefined
    const stored = next === null ? undefined : all[next]
    state$.watermarks =
      stored && typeof stored === 'object' && !Array.isArray(stored) ? { ...stored } : {}
  }
  function seed(sessions: readonly AgentSession[]) {
    if (address === undefined) return
    const changed: string[] = []
    for (const session of sessions) {
      if (typeof state$.watermarks[session.id] === 'number') continue
      state$.watermarks[session.id] = imported?.has(session.id)
        ? -1
        : firstContact
          ? (session.last_reply_at ?? 0)
          : 0
      changed.push(session.id)
    }
    imported = undefined
    if (firstContact || changed.length) persist(changed, true)
    firstContact = false
  }
  function markSeen(session: AgentSession) {
    markAllSeen([session])
  }
  function markAllSeen(sessions: readonly AgentSession[]) {
    if (address === undefined) return
    const changed: string[] = []
    for (const session of sessions) {
      const seen = state$.watermarks[session.id] ?? 0
      const reply = session.last_reply_at ?? 0
      if (seen >= reply) continue
      state$.watermarks[session.id] = reply
      changed.push(session.id)
    }
    if (changed.length) persist(changed)
  }
  function markUnread(session: AgentSession) {
    markManyUnread([session])
  }
  function markManyUnread(sessions: readonly AgentSession[]) {
    if (address === undefined || !sessions.length) return
    for (const session of sessions) {
      state$.watermarks[session.id] = -1
      state$.manualVersions[session.id] = (state$.manualVersions[session.id] ?? 0) + 1
    }
    persist(sessions.map((session) => session.id))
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

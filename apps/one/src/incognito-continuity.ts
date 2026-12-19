import type {
  AgentSession,
  Project,
  ResponsePayload,
  WakuClient,
} from '@waku/client'

type Catalog = Extract<ResponsePayload, { type: 'taskState' }>
type Clock = { schedule(callback: () => void, delay: number): () => void }
const defaultClock: Clock = {
  schedule(callback, delay) {
    const timer = setTimeout(callback, delay)
    return () => clearTimeout(timer)
  },
}

// Runtime views and catalogs have different owners, so route activity through
// the connection itself. Weak keys cannot keep a retired client alive.
const activityListeners = new WeakMap<
  WakuClient,
  Set<(taskId: string) => void>
>()
export function noteIncognitoActivity(client: WakuClient, taskId: string) {
  for (const listener of activityListeners.get(client) ?? []) listener(taskId)
}

/** Memory-only recovery for private tasks belonging to one daemon identity. */
export function createIncognitoContinuity(clock: Clock = defaultClock) {
  const snapshots = new Map<string, AgentSession>()
  const projects = new Map<string, Project>()
  let revision = 0
  let unbind: (() => void) | undefined

  function invalidate() {
    revision++
    unbind?.()
    unbind = undefined
  }

  async function reconcile(
    client: WakuClient,
    catalog: Catalog,
    fresh: boolean,
    current: () => boolean,
  ): Promise<Catalog> {
    invalidate()
    const generation = revision
    const valid = () => current() && revision === generation
    const ids = new Set(catalog.sessions.map((session) => session.id))
    for (const session of catalog.sessions) {
      if (!session.incognito) snapshots.delete(session.id)
      else {
        const project = catalog.projects.find(
          (item) => item.id === session.project_id,
        )
        if (project) projects.set(project.id, project)
      }
    }
    if (!fresh) {
      for (const id of snapshots.keys()) if (!ids.has(id)) snapshots.delete(id)
    } else {
      const missing = [...snapshots.values()].filter(
        (session) => !ids.has(session.id),
      )
      if (missing.length) {
        if (!valid()) return catalog
        const saved = await client.request({
          type: 'saveTaskState',
          projects: [...new Set(missing.map((session) => session.project_id))]
            .filter(
              (id) => !catalog.projects.some((project) => project.id === id),
            )
            .flatMap((id) => (projects.get(id) ? [projects.get(id)!] : [])),
          liveSessionIds: [...ids, ...missing.map((session) => session.id)],
          sessions: missing,
          sessionTails: [],
        })
        if (!valid()) return catalog
        if (saved.type !== 'taskStateSaved')
          throw new Error('Could not restore temporary tasks.')
        const loaded = await client.request({ type: 'loadTaskState' })
        if (!valid()) return catalog
        if (loaded.type !== 'taskState')
          throw new Error('Could not reload temporary tasks.')
        catalog = loaded
      }
    }
    if (!valid()) return catalog

    const privateIds = new Set(
      catalog.sessions.filter((task) => task.incognito).map((task) => task.id),
    )
    const pending = new Set<string>()
    const inFlight = new Set<string>()
    let cancelTimer: (() => void) | undefined

    async function capture(id: string) {
      inFlight.add(id)
      try {
        const reply = await client.request({
          type: 'hydrateSession',
          sessionId: id,
        })
        if (!valid() || reply.type !== 'session') return
        const session = reply.session
        if (
          session?.id === id &&
          session.incognito &&
          session.detail_loaded !== false &&
          (session.messages.length > 0 ||
            session.turns.length > 0 ||
            session.provider_cursor != null)
        )
          snapshots.set(id, session)
      } catch {
        // The next catalog refresh or runtime activity retries a failed capture.
      } finally {
        inFlight.delete(id)
        if (valid() && pending.has(id)) schedule()
      }
    }
    function schedule() {
      if (cancelTimer || !valid()) return
      cancelTimer = clock.schedule(() => {
        cancelTimer = undefined
        if (!valid()) return
        for (const id of pending) {
          if (inFlight.has(id)) continue
          pending.delete(id)
          void capture(id)
        }
      }, 2000)
    }
    const listener = (id: string) => {
      if (!valid() || !privateIds.has(id)) return
      pending.add(id)
      schedule()
    }
    let listeners = activityListeners.get(client)
    if (!listeners) {
      listeners = new Set()
      activityListeners.set(client, listeners)
    }
    listeners.add(listener)
    unbind = () => {
      cancelTimer?.()
      listeners.delete(listener)
      if (!listeners.size) activityListeners.delete(client)
    }
    // A list row and a bounded transcript window are not complete sessions.
    // Hydration runs off the catalog path; late replies cannot revive deletions.
    for (const id of privateIds) void capture(id)
    return catalog
  }

  return { reconcile, invalidate }
}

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
    onSettled: () => void = () => {},
  ): Promise<Catalog> {
    invalidate()
    const generation = revision
    const valid = () => current() && revision === generation
    const ids = new Set(catalog.sessions.map((session) => session.id))
    let restored: AgentSession[] = []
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
        const savedIds = new Set(saved.sessions.map((session) => session.id))
        restored = missing.filter(
          (session) =>
            savedIds.has(session.id) &&
            catalog.sessions.some(
              (item) => item.id === session.id && item.incognito,
            ),
        )
      }
    }
    if (!valid()) return catalog

    const privateIds = new Set(
      catalog.sessions.filter((task) => task.incognito).map((task) => task.id),
    )
    const pending = new Set<string>()
    const inFlight = new Set<string>()
    const captureVersions = new Map<string, number>()
    const busy = new Set(
      catalog.sessions
        .filter((task) => task.incognito && isBusy(task.status))
        .map((task) => task.id),
    )
    const pollTimers = new Map<string, () => void>()
    const failures = new Map<string, number>()
    let cancelTimer: (() => void) | undefined

    function isBusy(status: AgentSession['status']) {
      return (
        status === 'connecting' ||
        status === 'working' ||
        status === 'waiting' ||
        status === 'background'
      )
    }
    function pollLater(id: string) {
      pollTimers.get(id)?.()
      pollTimers.delete(id)
      const attempts = failures.get(id) ?? 0
      if (!valid() || (!busy.has(id) && attempts === 0)) return
      const delay =
        attempts > 0
          ? Math.min(30_000, 2000 * 2 ** Math.min(attempts - 1, 4))
          : 10_000
      pollTimers.set(
        id,
        clock.schedule(() => {
          pollTimers.delete(id)
          if (!valid() || (!busy.has(id) && !failures.has(id))) return
          if (inFlight.has(id)) pending.add(id)
          else void capture(id)
        }, delay),
      )
    }
    async function capture(id: string) {
      pollTimers.get(id)?.()
      pollTimers.delete(id)
      inFlight.add(id)
      const captureVersion = captureVersions.get(id) ?? 0
      try {
        const reply = await client.request({
          type: 'hydrateSession',
          sessionId: id,
        })
        if (!valid() || (captureVersions.get(id) ?? 0) !== captureVersion)
          return
        if (reply.type !== 'session')
          throw new Error('Invalid temporary task response.')
        const session = reply.session
        if (session && (session.id !== id || session.detail_loaded === false))
          throw new Error('Incomplete temporary task response.')
        failures.delete(id)
        if (
          session?.id === id &&
          session.incognito &&
          session.detail_loaded !== false &&
          (session.messages.length > 0 ||
            session.turns.length > 0 ||
            session.provider_cursor != null)
        ) {
          snapshots.set(id, session)
          if (isBusy(session.status)) busy.add(id)
          else busy.delete(id)
        } else if (!session || session.id !== id || !session.incognito) {
          busy.delete(id)
          snapshots.delete(id)
        }
      } catch {
        if (valid()) failures.set(id, (failures.get(id) ?? 0) + 1)
      } finally {
        inFlight.delete(id)
        if (valid() && pending.has(id)) schedule()
        else pollLater(id)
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
      for (const cancel of pollTimers.values()) cancel()
      pollTimers.clear()
      listeners.delete(listener)
      if (!listeners.size) activityListeners.delete(client)
    }
    // A list row and a bounded transcript window are not complete sessions.
    // Hydration runs off the catalog path; late replies cannot revive deletions.
    for (const id of privateIds) void capture(id)
    // A restarted daemon has no provider runtime. Settle only the exact
    // restored turn; the daemon checks runtime absence and task revisions
    // atomically so another client's newly started work is not interrupted.
    for (const session of restored) {
      const turn = session.turns.at(-1)
      if (!isBusy(session.status) || !turn || turn.status !== 'running')
        continue
      void client
        .request(
          {
            type: 'settleLostTurn',
            turnId: turn.id,
            historyGeneration: session.history_generation ?? 0,
            metadataRevision: session.metadata_revision ?? 0,
          },
          session.id,
          undefined,
          { timeoutMs: 5000 },
        )
        .then((response) => {
          if (
            response.type !== 'session' ||
            response.session?.id !== session.id
          )
            return
          if (valid()) {
            captureVersions.set(
              session.id,
              (captureVersions.get(session.id) ?? 0) + 1,
            )
            snapshots.set(session.id, response.session)
          }
          onSettled()
        })
        .catch(() => {})
    }
    return catalog
  }

  return { reconcile, invalidate }
}

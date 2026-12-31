import type { AgentSession, WakuClient } from '@waku/client'
import { observeRetainedTask } from './task-observer'
import { readSavedTranscript, type SavedTranscript } from './transcript-data'

export const defaultRecentLimit = 3

export function recentLimit(value: unknown) {
  return typeof value === 'number' && Number.isSafeInteger(value) && value >= 0
    ? Math.min(100, value)
    : defaultRecentLimit
}

type TaskSummary = Pick<
  AgentSession,
  'id' | 'status' | 'archived_at' | 'updated_at' | 'last_reply_at' | 'runtime_event_cursor'
>

type Visit = {
  client: WakuClient
  id: string
  active: boolean
  data: SavedTranscript | null
  revision?: string
  subscription?: { stop(): void; runtime?: string }
  timer?: ReturnType<typeof setTimeout>
}

// Only the latest window belongs here. Search and parked landing windows
// have different anchors and must never satisfy a request for the tail.
export function createRecentTranscripts(initial = defaultRecentLimit, refreshDelay = 500) {
  let limit = recentLimit(initial)
  const visits = new Set<Visit>()
  const pending = new Set<Visit>()
  let refreshing = false

  function stopWatching(entry: Visit) {
    if (entry.timer !== undefined) clearTimeout(entry.timer)
    entry.timer = undefined
    entry.subscription?.stop()
    entry.subscription = undefined
  }

  function drop(visit: Visit) {
    stopWatching(visit)
    visits.delete(visit)
    pending.delete(visit)
  }

  function resize(value: number) {
    limit = recentLimit(value)
    while (visits.size > limit) drop(visits.values().next().value!)
  }

  function visit(client: WakuClient, id: string) {
    const previous = Array.from(visits).find((entry) => entry.client === client && entry.id === id)
    if (previous) drop(previous)
    const entry: Visit = { client, id, data: previous?.data ?? null, active: true }
    visits.add(entry)
    resize(limit)
    return {
      data: entry.data,
      leave(data: SavedTranscript | null) {
        entry.active = false
        if (data) entry.data = data
        if (!entry.data || client.connected === false) drop(entry)
      },
    }
  }

  // Revalidate changed background windows one at a time. The active runtime
  // remains the sole owner of interactive events and tool approvals.
  async function refresh() {
    if (refreshing) return
    refreshing = true
    try {
      for (const entry of pending) {
        pending.delete(entry)
        const { client, id, data } = entry
        if (!client.connected || data?.kind !== 'window') continue
        try {
          const next = await readSavedTranscript(client, id, data.window.revision)
          if (!visits.has(entry) || !client.connected || next.kind !== 'window') continue
          if (next.window.unchanged) {
            entry.data = {
              kind: 'window',
              window: {
                ...data.window,
                sessionHeader: next.window.sessionHeader,
                queuedMessages: next.window.queuedMessages,
                eventCursor: next.window.eventCursor,
              },
            }
          } else entry.data = next
        } catch {
          // Foreground opens always revalidate and surface any persistent error.
        }
      }
    } finally {
      refreshing = false
    }
  }

  function scheduleRefresh(entry: Visit) {
    if (entry.timer !== undefined || !visits.has(entry) || pending.has(entry)) return
    entry.timer = setTimeout(() => {
      entry.timer = undefined
      if (!visits.has(entry) || !entry.subscription) return
      pending.add(entry)
      void refresh()
    }, refreshDelay)
  }

  // Treat runtime events as invalidations only. The daemon flushes its
  // projection for latest-window reads, including events not yet on disk.
  function watch(entry: Visit, task: TaskSummary) {
    const runtime = task.runtime_event_cursor?.runtime_id
    if (!['connecting', 'working', 'waiting', 'background'].includes(task.status)) {
      stopWatching(entry)
      return
    }
    if (entry.subscription && (!runtime || runtime === entry.subscription.runtime)) return
    stopWatching(entry)
    const { client, id } = entry
    const observer = observeRetainedTask(client, id, () => scheduleRefresh(entry))
    if (!observer) return
    const unsubscribe = client.subscribeConnectionState((state) => {
      if (state !== 'connected') drop(entry)
    })
    const subscription = {
      runtime,
      stop() {
        unsubscribe()
        observer.stop()
      },
    }
    entry.subscription = subscription
    void observer.ready
      .catch(() => 'failed')
      .then((result) => {
        if (result !== 'attached' && entry.subscription === subscription) stopWatching(entry)
      })
  }

  function observe(client: WakuClient, tasks: readonly TaskSummary[]) {
    const recent = new Map<string, Visit>()
    for (const entry of visits) {
      if (entry.client.connected === false) drop(entry)
      else if (entry.client === client && !entry.active) recent.set(entry.id, entry)
    }
    if (!recent.size) return
    for (const task of tasks) {
      const entry = recent.get(task.id)
      if (!entry) continue
      recent.delete(task.id)
      if (task.archived_at != null) {
        drop(entry)
        continue
      }
      watch(entry, task)
      const revision = JSON.stringify([
        task.status,
        task.updated_at,
        task.last_reply_at,
        task.runtime_event_cursor,
      ])
      if (revision !== entry.revision) {
        if (entry.subscription && entry.revision !== undefined) scheduleRefresh(entry)
        else pending.add(entry)
        entry.revision = revision
      }
    }
    // Catalogs are complete for this client. Removed tasks must not reappear
    // from the cache if an ID is subsequently reused.
    for (const entry of recent.values()) drop(entry)
    return refresh()
  }

  function clear() {
    for (const entry of visits) drop(entry)
  }

  return { resize, visit, observe, clear }
}

export type RecentTranscripts = ReturnType<typeof createRecentTranscripts>

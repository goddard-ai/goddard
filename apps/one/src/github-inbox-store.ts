import type {
  GitHubAvailability,
  NotificationThread,
  WakuClient,
  WorkspaceOperation,
} from '@waku/client'

export type InboxSnapshot = {
  threads: readonly NotificationThread[]
  subjects: ReadonlySet<string>
  availability: GitHubAvailability | null
  loaded: boolean
  showRead: boolean
  mutating: boolean
  error: string | null
}

export function unreadNotificationSubjects(
  threads: readonly NotificationThread[],
): ReadonlySet<string> {
  const subjects = new Set<string>()
  for (const thread of threads)
    if (thread.unread && thread.number != null)
      subjects.add(`${thread.repo.toLowerCase()}#${thread.number}`)
  return subjects
}

/** Owns the local inbox and rejects poll results overtaken by a write. */
export function createGithubInboxStore(
  client: WakuClient,
  onChanged: (threads: readonly NotificationThread[]) => void = () => {},
) {
  let snapshot: InboxSnapshot = {
    threads: [],
    subjects: new Set(),
    availability: null,
    loaded: false,
    showRead: false,
    mutating: false,
    error: null,
  }
  const listeners = new Set<() => void>()
  let running = false
  let generation = 0
  let revision = 0
  let etag: string | null = null
  let modified: string | null = null
  let interval = 60_000
  let timer: ReturnType<typeof setTimeout> | undefined
  let pollInFlight = false
  let writeInFlight = false
  let refreshPending = false
  function update(next: Partial<InboxSnapshot>) {
    snapshot = {
      ...snapshot,
      ...next,
      subjects: next.threads ? unreadNotificationSubjects(next.threads) : snapshot.subjects,
    }
    for (const listener of listeners) listener()
  }
  function clearTimer() {
    if (timer) clearTimeout(timer)
    timer = undefined
  }
  function schedule(ms: number) {
    clearTimer()
    if (running)
      timer = setTimeout(() => {
        void poll()
      }, ms)
  }
  async function poll() {
    if (!running) return
    if (pollInFlight || snapshot.mutating) {
      refreshPending = true
      return
    }
    pollInFlight = true
    refreshPending = false
    const currentGeneration = generation
    const currentRevision = revision
    try {
      const response = await client.request(
        {
          type: 'workspace',
          operation: {
            type: 'listNotifications',
            all: snapshot.showRead,
            etag,
            if_modified_since: modified,
          },
        },
        undefined,
        undefined,
        { timeoutMs: 15000 },
      )
      if (!running || generation !== currentGeneration || revision !== currentRevision) return
      if (response.type !== 'workspace' || response.result.type !== 'notifications')
        throw new Error('Invalid inbox response.')
      const result = response.result.poll
      if (result.status === 'unavailable') update({ availability: result.availability })
      else {
        interval = Math.min(600, Math.max(30, result.poll_interval_seconds ?? 60)) * 1000
        if (result.status === 'changed') {
          etag = result.etag ?? etag
          modified = result.last_modified ?? modified
          update({ threads: result.threads, availability: 'ready', loaded: true, error: null })
          onChanged(result.threads)
        } else update({ availability: 'ready', loaded: true, error: null })
      }
    } catch {
      if (running && generation === currentGeneration && revision === currentRevision)
        update({ error: 'Could not refresh notifications.' })
    } finally {
      pollInFlight = false
      if (running) schedule(refreshPending ? 0 : interval)
    }
  }
  function refresh(unconditional = false) {
    if (unconditional) {
      etag = null
      modified = null
    }
    clearTimer()
    if (pollInFlight || snapshot.mutating) refreshPending = true
    else void poll()
  }
  async function mutate(
    operation: WorkspaceOperation,
    transform: (threads: readonly NotificationThread[]) => readonly NotificationThread[],
  ) {
    if (!running || snapshot.mutating) return false
    const currentGeneration = generation
    const before = snapshot.threads
    revision++
    writeInFlight = true
    update({ threads: transform(before), mutating: true, error: null })
    try {
      const response = await client.request(
        { type: 'workspace', operation },
        undefined,
        undefined,
        { timeoutMs: 15000 },
      )
      if (response.type !== 'workspace' || response.result.type !== 'ack')
        throw new Error('Inbox update was not confirmed.')
      return true
    } catch {
      if (running && generation === currentGeneration)
        update({ threads: before, error: 'Could not update notifications.' })
      return false
    } finally {
      writeInFlight = false
      update({ mutating: false })
      if (running) refresh(true)
    }
  }
  return {
    subscribe(listener: () => void) {
      listeners.add(listener)
      return () => listeners.delete(listener)
    },
    getSnapshot() {
      return snapshot
    },
    start() {
      if (!running) {
        running = true
        generation++
        refresh()
      }
    },
    stop() {
      running = false
      generation++
      clearTimer()
      revision++
      etag = null
      modified = null
      update({
        threads: [],
        availability: null,
        loaded: false,
        showRead: false,
        mutating: writeInFlight,
        error: null,
      })
    },
    refresh,
    setShowRead(showRead: boolean) {
      if (snapshot.showRead === showRead) return
      revision++
      update({ showRead })
      refresh(true)
    },
    markRead(id: string) {
      return mutate({ type: 'markNotificationRead', thread_id: id }, (threads) =>
        threads.map((thread) => (thread.id === id ? { ...thread, unread: false } : thread)),
      )
    },
    markDone(id: string) {
      return mutate({ type: 'markNotificationDone', thread_id: id }, (threads) =>
        threads.filter((thread) => thread.id !== id),
      )
    },
    markRepoRead(repo: string) {
      return mutate({ type: 'markRepoNotificationsRead', repo }, (threads) =>
        threads.map((thread) => (thread.repo === repo ? { ...thread, unread: false } : thread)),
      )
    },
    markAllRead() {
      return mutate({ type: 'markAllNotificationsRead' }, (threads) =>
        threads.map((thread) => ({ ...thread, unread: false })),
      )
    },
  }
}

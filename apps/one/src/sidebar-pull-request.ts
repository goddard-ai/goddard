import type { AgentSession, PullRequestSummary, WakuClient } from '@waku/client'

export type SidebarPullRequestState = 'open' | 'draft' | 'merged' | 'closed'
export type SidebarPullRequestBadge = {
  state: SidebarPullRequestState
  number: number
  others: number
  title: string
  checkStatus: PullRequestSummary['checkStatus']
  reviewDecision: PullRequestSummary['reviewDecision']
}

function requestClass(entry: PullRequestSummary): SidebarPullRequestState {
  return entry.state === 'open' && entry.isDraft ? 'draft' : entry.state
}

/** Attribute pull requests to the first-to-last turn window, as the desktop does. */
export function sidebarPullRequestBadge(
  entries: readonly PullRequestSummary[],
  task: Pick<AgentSession, 'turns' | 'created_at'>,
): SidebarPullRequestBadge | null {
  const since = task.turns[0]?.started_at ?? task.created_at
  const until = task.turns.at(-1)?.completed_at ?? null
  const owned = entries.filter(
    (entry) =>
      entry.createdAt == null ||
      (entry.createdAt >= since && (until == null || entry.createdAt <= until)),
  )
  if (!owned.length) return null
  const state: SidebarPullRequestState = owned.every((entry) => requestClass(entry) === 'draft')
    ? 'draft'
    : owned.some((entry) => entry.state === 'open')
      ? 'open'
      : owned.every((entry) => entry.state === 'merged')
        ? 'merged'
        : 'closed'
  const candidates = owned.filter(
    (entry) => requestClass(entry) === state || (state === 'open' && entry.state === 'open'),
  )
  const primary = (candidates.length ? candidates : owned).reduce((first, entry) =>
    entry.number < first.number ? entry : first,
  )
  return {
    state,
    number: primary.number,
    others: owned.length - 1,
    title: primary.title,
    checkStatus: primary.checkStatus,
    reviewDecision: primary.reviewDecision,
  }
}

type Entry = {
  expires: number
  pending: boolean
  interests: Set<() => boolean>
  promise: Promise<unknown>
}
const caches = new WeakMap<WakuClient, Map<string, Entry>>()
const queues = new WeakMap<WakuClient, Promise<void>>()

/** Serialize host reads and share each checkout query across its task rows. */
function cached<T>(
  client: WakuClient,
  key: string,
  active: () => boolean,
  read: () => Promise<T>,
): Promise<T> {
  let cache = caches.get(client)
  if (!cache) caches.set(client, (cache = new Map()))
  for (const [savedKey, saved] of cache)
    if (!saved.pending && saved.expires <= Date.now()) cache.delete(savedKey)
  const previousEntry = cache.get(key)
  if (previousEntry && (previousEntry.pending || previousEntry.expires > Date.now())) {
    if (previousEntry.pending) previousEntry.interests.add(active)
    return previousEntry.promise as Promise<T>
  }
  const interests = new Set([active])
  const previous = queues.get(client) ?? Promise.resolve()
  const promise = previous.then(() => {
    if (!client.connected || ![...interests].some((interest) => interest()))
      throw new Error('Sidebar lookup cancelled.')
    return read()
  })
  const entry: Entry = { expires: 0, pending: true, interests, promise }
  cache.set(key, entry)
  const tail = promise.then(
    () => {
      entry.pending = false
      entry.expires = Date.now() + 300_000
      interests.clear()
    },
    () => {
      entry.pending = false
      interests.clear()
      if (cache?.get(key) === entry) cache.delete(key)
    },
  )
  queues.set(client, tail)
  void tail.then(() => {
    if (queues.get(client) === tail) queues.delete(client)
  })
  return promise
}

export function invalidateSidebarPullRequests(client: WakuClient, cwd: string) {
  const cache = caches.get(client)
  if (!cache) return
  for (const key of cache.keys())
    if (key.startsWith(JSON.stringify(['pr', cwd]).slice(0, -1))) cache.delete(key)
  cache.delete(JSON.stringify(['branch', cwd]))
}

export async function readSidebarPullRequest(
  client: WakuClient,
  task: AgentSession,
  cwd: string,
  active: () => boolean,
) {
  const branch = task.workspace?.kind === 'worktree' ? task.workspace.branch : null
  const current =
    branch ||
    (await cached(client, JSON.stringify(['branch', cwd]), active, async () => {
      const response = await client.request(
        {
          type: 'workspace',
          operation: { type: 'inspectBranchMetadata', cwd, identity_only: true },
        },
        undefined,
        undefined,
        { timeoutMs: 8000 },
      )
      if (response.type !== 'workspace' || response.result.type !== 'branchMetadata')
        throw new Error('Could not read the checkout branch.')
      return response.result.snapshot?.current ?? null
    }))
  if (!current || !active() || !client.connected) return null
  const entries = await cached(client, JSON.stringify(['pr', cwd, current]), active, async () => {
    const response = await client.request(
      { type: 'workspace', operation: { type: 'listPullRequests', cwd, head_branch: current } },
      undefined,
      undefined,
      { timeoutMs: 15000 },
    )
    if (
      response.type !== 'workspace' ||
      response.result.type !== 'pullRequests' ||
      !response.result.entries
    )
      throw new Error('Could not read pull requests.')
    return response.result.entries
  })
  if (!entries.length || !active() || !client.connected) return null
  let currentTask = task
  if (task.detail_loaded === false) {
    currentTask = await cached(
      client,
      JSON.stringify([
        'turns',
        task.id,
        task.project_id,
        cwd,
        task.history_generation ?? 0,
        task.last_reply_at,
        task.status,
      ]),
      active,
      async () => {
        const response = await client.request(
          { type: 'hydrateSession', sessionId: task.id },
          undefined,
          undefined,
          { timeoutMs: 15000 },
        )
        if (
          response.type !== 'session' ||
          !response.session ||
          response.session.id !== task.id ||
          response.session.detail_loaded === false ||
          response.session.project_id !== task.project_id ||
          JSON.stringify(response.session.workspace) !== JSON.stringify(task.workspace) ||
          (response.session.history_generation ?? 0) !== (task.history_generation ?? 0)
        )
          throw new Error('Task history changed.')
        return response.session
      },
    )
  }
  if (!active() || !client.connected) return null
  return sidebarPullRequestBadge(entries, currentTask)
}

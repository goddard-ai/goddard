import { actionJournal } from './action-journal'
import { proxy } from 'onyxia/valtio'
import type { AgentSession, PullRequestSummary, WakuClient } from '@waku/client'

export type SidebarPullRequestState = 'open' | 'draft' | 'merged' | 'closed'
export type SidebarPullRequestBadge = {
  state: SidebarPullRequestState
  number: number
  primary: PullRequestSummary
  additional: PullRequestSummary[]
  others: number
  title: string
  urls: readonly string[]
  checkStatus: PullRequestSummary['checkStatus']
  reviewDecision: PullRequestSummary['reviewDecision']
}

/** The desktop's full badge description, including optional status and inbox activity. */
export function sidebarPullRequestTooltip(badge: SidebarPullRequestBadge, unread: boolean) {
  const state = {
    open: 'Open',
    draft: 'Draft',
    merged: 'Merged',
    closed: 'Closed',
  }[badge.state]
  let text = `PR #${badge.number} — ${state}: ${badge.title}`
  if (badge.others) text += ` (+${badge.others} more)`
  if (badge.checkStatus) text += ` · checks ${badge.checkStatus}`
  if (badge.reviewDecision) {
    const review = {
      approved: 'approved',
      changesRequested: 'changes requested',
      reviewRequired: 'review required',
    }[badge.reviewDecision]
    text += ` · ${review}`
  }
  if (unread) text += ' · new activity'
  return text
}

export function requestClass(entry: PullRequestSummary): SidebarPullRequestState {
  return entry.state === 'open' && entry.isDraft ? 'draft' : entry.state
}

/** Attribute pull requests to the first-to-last turn window, as the desktop does. */
export function sidebarPullRequestBadge(
  entries: readonly PullRequestSummary[],
  task: Pick<AgentSession, 'turns' | 'created_at'>,
): SidebarPullRequestBadge | null {
  const since = task.turns[0]?.started_at ?? task.created_at
  const until = task.turns.at(-1)?.completed_at ?? null
  return badgeInWindow(entries, since, until)
}

function badgeInWindow(
  entries: readonly PullRequestSummary[],
  since: number,
  until: number | null,
): SidebarPullRequestBadge | null {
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
    primary,
    additional: owned
      .filter((entry) => entry.number !== primary.number)
      .sort((a, b) => a.number - b.number),
    others: owned.length - 1,
    title: primary.title,
    urls: owned.map((entry) => entry.url),
    checkStatus: primary.checkStatus,
    reviewDecision: primary.reviewDecision,
  }
}

const revisions = new WeakMap<WakuClient, ReturnType<typeof createRevision>>()
function createRevision() {
  return proxy({ value: 0 })
}
const disconnected = createRevision()
export function pullRequestRevision(client: WakuClient | null) {
  if (!client) return disconnected
  let revision = revisions.get(client)
  if (!revision) {
    revision = createRevision()
    revisions.set(client, revision)
  }
  return revision
}
export function hasOpenPullRequest(client: WakuClient, cwd: string, branch: string | null) {
  if (!branch) return false
  const entry = caches.get(client)?.get(JSON.stringify(['pr', cwd, branch]))
  return !!entry?.open && entry.expires > Date.now()
}
// Retain the task-window attribution only as long as the shared PR cache entry.
// Inbox polling must not make a fresh GitHub query for each sidebar task.
type Attribution = {
  key: string
  entry: Entry
  scope: string
  badge: SidebarPullRequestBadge
  cwd: string
  branch: string
}
const known = new WeakMap<WakuClient, Map<string, Attribution>>()
function scope(task: AgentSession) {
  return JSON.stringify([
    task.project_id,
    task.history_generation ?? 0,
    task.workspace,
    task.last_reply_at,
  ])
}
export function cachedTaskPullRequests(client: WakuClient, task: AgentSession) {
  const saved = known.get(client)?.get(task.id)
  if (
    !saved ||
    saved.entry.expires <= Date.now() ||
    caches.get(client)?.get(saved.key) !== saved.entry ||
    saved.scope !== scope(task)
  )
    return
  return saved
}
type Entry = {
  attributed?: Set<string>
  open?: boolean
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
  read: (wanted: () => boolean) => Promise<T>,
  isOpen?: (value: T) => boolean,
): Promise<T> {
  let cache = caches.get(client)
  if (!cache) caches.set(client, (cache = new Map()))
  for (const [savedKey, saved] of cache) {
    if (saved.pending || saved.expires > Date.now()) continue
    cache.delete(savedKey)
    const map = known.get(client)
    for (const id of saved.attributed ?? []) if (map?.get(id)?.entry === saved) map.delete(id)
  }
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
    return read(() => client.connected && [...interests].some((interest) => interest()))
  })
  const entry: Entry = { expires: 0, pending: true, interests, promise }
  cache.set(key, entry)
  const tail = promise.then(
    (value) => {
      entry.pending = false
      entry.expires = Date.now() + 300_000
      if (isOpen && cache?.get(key) === entry) {
        entry.open = isOpen(value)
        pullRequestRevision(client).value++
      }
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
  for (const [id, saved] of known.get(client) ?? [])
    if (saved.cwd === cwd) known.get(client)?.delete(id)
  pullRequestRevision(client).value++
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
          operation: {
            type: 'inspectBranchMetadata',
            cwd,
            identity_only: true,
          },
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
  const key = JSON.stringify(['pr', cwd, current])
  const request = cached(
    client,
    key,
    active,
    async () => {
      const response = await client.request(
        {
          type: 'workspace',
          operation: { type: 'listPullRequests', cwd, head_branch: current },
        },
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
    },
    (entries) => entries.some((entry) => entry.state === 'open'),
  )
  const entry = caches.get(client)?.get(key)
  const entries = await request
  if (!entries.length || !active() || !client.connected) return null
  let bounds: { since: number; until: number | null } | null = null
  if (task.detail_loaded === false) {
    bounds = await cached(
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
      async (wanted) => {
        if (client.transcriptWindowsAvailable) {
          const bounded = await client.request(
            {
              type: 'readTranscriptWindow',
              request: {
                sessionId: task.id,
                target: { kind: 'latest' },
                maxEntries: 1,
                maxBytes: 4096,
                deferNavigation: true,
                includeTurnBounds: true,
              },
            },
            undefined,
            undefined,
            { timeoutMs: 15000 },
          )
          if (
            bounded.type !== 'transcriptWindow' ||
            bounded.window.sessionId !== task.id ||
            bounded.window.invalidCursor
          )
            throw new Error('Could not read task history.')
          const header = bounded.window.sessionHeader
          if (
            header &&
            (header.id !== task.id ||
              header.project_id !== task.project_id ||
              JSON.stringify(header.workspace) !== JSON.stringify(task.workspace) ||
              (header.history_generation ?? 0) !== (task.history_generation ?? 0))
          )
            throw new Error('Task history changed.')
          const turns = bounded.window.turnBounds
          if (turns && header) {
            if (
              (turns.firstStartedAt !== null &&
                (!Number.isSafeInteger(turns.firstStartedAt) || turns.firstStartedAt < 0)) ||
              (turns.lastCompletedAt !== null &&
                (!Number.isSafeInteger(turns.lastCompletedAt) || turns.lastCompletedAt < 0)) ||
              (turns.firstStartedAt === null && turns.lastCompletedAt !== null)
            )
              throw new Error('Invalid task turn times.')
            return {
              since: turns.firstStartedAt ?? task.created_at,
              until: turns.lastCompletedAt ?? null,
            }
          }
        }
        if (!wanted()) throw new Error('Sidebar lookup cancelled.')
        // Daemons without turn bounds retain the established compatibility path.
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
        return {
          since: response.session.turns[0]?.started_at ?? response.session.created_at,
          until: response.session.turns.at(-1)?.completed_at ?? null,
        }
      },
    )
  }
  if (!active() || !client.connected) return null
  const badge = bounds
    ? badgeInWindow(entries, bounds.since, bounds.until)
    : sidebarPullRequestBadge(entries, task)
  if (badge && entry && caches.get(client)?.get(key) === entry && !task.incognito) {
    let map = known.get(client)
    if (!map) known.set(client, (map = new Map()))
    const previous = map.get(task.id)
    if (previous?.entry !== entry || previous.scope !== scope(task)) {
      previous?.entry.attributed?.delete(task.id)
      entry.attributed ??= new Set()
      entry.attributed.add(task.id)
      if (badge.state === 'open' || badge.state === 'draft') actionJournal(client).observeOpenPR(task.id)
      map.set(task.id, { key, entry, scope: scope(task), badge, cwd, branch: current })
      pullRequestRevision(client).value++
    }
  }
  return badge
}

import { expect, test } from 'bun:test'
import type { AgentSession, PullRequestSummary, WakuClient } from '@waku/client'
import {
  readSidebarPullRequest,
  sidebarPullRequestBadge,
  sidebarPullRequestTooltip,
} from './sidebar-pull-request'

const entry = (
  number: number,
  state: PullRequestSummary['state'],
  isDraft = false,
  createdAt: number | null = 150,
): PullRequestSummary => ({
  number,
  state,
  isDraft,
  createdAt,
  title: `PR ${number}`,
  url: `https://example.com/${number}`,
  baseBranch: 'main',
})
const task = {
  id: 'task',
  project_id: 'p',
  created_at: 50,
  status: 'idle',
  detail_loaded: true,
  turns: [{ started_at: 100, completed_at: 200 }],
} as AgentSession

test('pull request tooltip includes desktop state, aggregate, checks, review and unread details', () => {
  const badge = sidebarPullRequestBadge(
    [
      { ...entry(3, 'open'), checkStatus: 'failing', reviewDecision: 'changesRequested' },
      entry(4, 'merged'),
    ],
    task,
  )!
  expect(sidebarPullRequestTooltip(badge, true)).toBe(
    'PR #3 — Open: PR 3 (+1 more) · checks failing · changes requested · new activity',
  )
  expect(
    sidebarPullRequestTooltip(
      { ...badge, state: 'draft', others: 0, checkStatus: null, reviewDecision: null },
      false,
    ),
  ).toBe('PR #3 — Draft: PR 3')
})

test('badge attributes only requests created during task turns and aggregates state', () => {
  expect(
    sidebarPullRequestBadge([entry(1, 'open', false, 99), entry(2, 'open', false, 201)], task),
  ).toBeNull()
  expect(
    sidebarPullRequestBadge([entry(8, 'merged'), entry(9, 'open'), entry(5, 'open', true)], task),
  ).toMatchObject({ state: 'open', number: 5, others: 2 })
  expect(
    sidebarPullRequestBadge([entry(2, 'open', true), entry(1, 'open', true)], task),
  ).toMatchObject({ state: 'draft', number: 1 })
  expect(sidebarPullRequestBadge([entry(8, 'merged'), entry(2, 'closed')], task)).toMatchObject({
    state: 'closed',
    number: 2,
  })
  expect(sidebarPullRequestBadge([entry(8, 'merged'), entry(9, 'open')], task)?.urls).toEqual([
    'https://example.com/8',
    'https://example.com/9',
  ])
  expect(sidebarPullRequestBadge([entry(3, 'merged', false, null)], task)).toMatchObject({
    state: 'merged',
    number: 3,
  })
})

test('shared checkout reads are host-scoped and compact rows hydrate only when a request exists', async () => {
  const calls: string[] = []
  const client = {
    connected: true,
    request: async (command: any) => {
      const kind = command.operation?.type ?? command.type
      calls.push(kind)
      if (kind === 'inspectBranchMetadata')
        return {
          type: 'workspace',
          result: { type: 'branchMetadata', snapshot: { current: 'feature' } },
        }
      if (kind === 'listPullRequests')
        return { type: 'workspace', result: { type: 'pullRequests', entries: [entry(4, 'open')] } }
      if (kind === 'hydrateSession')
        return { type: 'session', session: { ...task, id: command.sessionId, detail_loaded: true } }
      throw new Error(kind)
    },
  } as unknown as WakuClient
  const compact = { ...task, detail_loaded: false, turns: [] }
  const [a, b] = await Promise.all([
    readSidebarPullRequest(client, compact, '/repo', () => true),
    readSidebarPullRequest(client, { ...compact, id: 'other' }, '/repo', () => true),
  ])
  expect(a?.number).toBe(4)
  expect(b?.number).toBe(4)
  expect(calls.filter((kind) => kind === 'inspectBranchMetadata')).toHaveLength(1)
  expect(calls.filter((kind) => kind === 'listPullRequests')).toHaveLength(1)
  expect(calls.filter((kind) => kind === 'hydrateSession')).toHaveLength(2)
})

test('empty or unavailable remote results do not hydrate task history or cross hosts', async () => {
  const calls: string[] = []
  const makeClient = (name: string, entries: PullRequestSummary[] | null) =>
    ({
      connected: true,
      request: async (command: any) => {
        const kind = command.operation?.type ?? command.type
        calls.push(name + ':' + kind)
        if (kind === 'listPullRequests')
          return { type: 'workspace', result: { type: 'pullRequests', entries } }
        throw new Error(kind)
      },
    }) as unknown as WakuClient
  const row = {
    ...task,
    detail_loaded: false,
    turns: [],
    workspace: { kind: 'worktree', path: '/work', name: 'w', branch: 'feature' },
  } as AgentSession
  expect(await readSidebarPullRequest(makeClient('empty', []), row, '/work', () => true)).toBeNull()
  await expect(
    readSidebarPullRequest(makeClient('offline', null), row, '/work', () => true),
  ).rejects.toThrow('pull requests')
  expect(calls).toEqual(['empty:listPullRequests', 'offline:listPullRequests'])
})

test('cancelled queued rows never start another host query', async () => {
  const gate = Promise.withResolvers<void>()
  const started = Promise.withResolvers<void>()
  const calls: string[] = []
  const client = {
    connected: true,
    request: async (command: any) => {
      calls.push(command.operation.cwd)
      started.resolve()
      await gate.promise
      return { type: 'workspace', result: { type: 'pullRequests', entries: [] } }
    },
  } as unknown as WakuClient
  const row = {
    ...task,
    workspace: { kind: 'worktree', path: '/first', name: 'first', branch: 'feature' },
  } as AgentSession
  const first = readSidebarPullRequest(client, row, '/first', () => true)
  await started.promise
  let active = true
  const next = readSidebarPullRequest(client, row, '/second', () => active)
  active = false
  gate.resolve()
  await first
  await expect(next).rejects.toThrow('cancelled')
  expect(calls).toEqual(['/first'])
})

test('modern daemons attribute requests from bounded first and last turn times', async () => {
  const calls: string[] = []
  const compact = {
    ...task,
    detail_loaded: false,
    turns: [],
    workspace: { kind: 'worktree', path: '/work', name: 'work', branch: 'feature' },
  } as AgentSession
  const client = {
    connected: true,
    transcriptWindowsAvailable: true,
    request: async (command: any) => {
      const kind = command.operation?.type ?? command.type
      calls.push(kind)
      if (kind === 'listPullRequests')
        return {
          type: 'workspace',
          result: {
            type: 'pullRequests',
            entries: [
              entry(1, 'open', false, 90),
              entry(2, 'open', false, 150),
              entry(3, 'open', false, 210),
            ],
          },
        }
      if (kind === 'readTranscriptWindow') {
        expect(command.request).toEqual({
          sessionId: task.id,
          target: { kind: 'latest' },
          maxEntries: 1,
          maxBytes: 4096,
          deferNavigation: true,
          includeTurnBounds: true,
        })
        return {
          type: 'transcriptWindow',
          window: {
            sessionId: task.id,
            sessionHeader: compact,
            turnBounds: { firstStartedAt: 100, lastCompletedAt: 200 },
          },
        }
      }
      throw new Error(kind)
    },
  } as unknown as WakuClient
  expect(await readSidebarPullRequest(client, compact, '/work', () => true)).toMatchObject({
    number: 2,
    others: 0,
  })
  expect(calls).toEqual(['listPullRequests', 'readTranscriptWindow'])
})

test('a daemon without turn bounds falls back to full hydration', async () => {
  const calls: string[] = []
  const compact = {
    ...task,
    detail_loaded: false,
    turns: [],
    workspace: { kind: 'worktree', path: '/work', name: 'work', branch: 'feature' },
  } as AgentSession
  const client = {
    connected: true,
    transcriptWindowsAvailable: true,
    request: async (command: any) => {
      const kind = command.operation?.type ?? command.type
      calls.push(kind)
      if (kind === 'listPullRequests')
        return { type: 'workspace', result: { type: 'pullRequests', entries: [entry(2, 'open')] } }
      if (kind === 'readTranscriptWindow')
        return { type: 'transcriptWindow', window: { sessionId: task.id, sessionHeader: compact } }
      if (kind === 'hydrateSession')
        return { type: 'session', session: { ...task, workspace: compact.workspace } }
      throw new Error(kind)
    },
  } as unknown as WakuClient
  expect((await readSidebarPullRequest(client, compact, '/work', () => true))?.number).toBe(2)
  expect(calls).toEqual(['listPullRequests', 'readTranscriptWindow', 'hydrateSession'])
})

test('leaving a row while waiting for an older daemon skips its full-history fallback', async () => {
  const gate = Promise.withResolvers<void>()
  const started = Promise.withResolvers<void>()
  const calls: string[] = []
  const compact = {
    ...task,
    detail_loaded: false,
    turns: [],
    workspace: { kind: 'worktree', path: '/work', name: 'work', branch: 'feature' },
  } as AgentSession
  const client = {
    connected: true,
    transcriptWindowsAvailable: true,
    request: async (command: any) => {
      const kind = command.operation?.type ?? command.type
      calls.push(kind)
      if (kind === 'listPullRequests')
        return { type: 'workspace', result: { type: 'pullRequests', entries: [entry(2, 'open')] } }
      if (kind === 'readTranscriptWindow') {
        started.resolve()
        await gate.promise
        return { type: 'transcriptWindow', window: { sessionId: task.id, sessionHeader: compact } }
      }
      throw new Error(kind)
    },
  } as unknown as WakuClient
  let active = true
  const request = readSidebarPullRequest(client, compact, '/work', () => active)
  await started.promise
  active = false
  gate.resolve()
  await expect(request).rejects.toThrow('cancelled')
  expect(calls).toEqual(['listPullRequests', 'readTranscriptWindow'])
})

test('the task header lists only secondary PRs in the task window in numeric order', () => {
  const badge = sidebarPullRequestBadge(
    [
      entry(10, 'closed'),
      entry(8, 'open'),
      entry(3, 'merged'),
      entry(1, 'open', false, 99),
      entry(12, 'open', false, 201),
    ],
    task,
  )!
  expect(badge.primary.number).toBe(8)
  expect(badge.additional.map((item) => item.number)).toEqual([3, 10])
})

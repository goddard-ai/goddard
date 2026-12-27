import { afterEach, beforeEach, expect, test } from 'bun:test'
import type {
  AgentSession,
  BranchSnapshot,
  Command,
  NotificationThread,
  PullRequestSummary,
  WakuClient,
} from '@waku/client'
import { checkoutPublisher } from './git-suggestions'
import { inboxActions, inboxCandidate } from './inbox-action'
import { predictionQueue, recordPrompt } from './next-action'
import { readSidebarPullRequest, invalidateSidebarPullRequests } from './sidebar-pull-request'
import { suggestions, importedSuggestions } from './suggestion-settings'

const thread = {
  id: 'notification',
  number: 7,
  repo: 'Org/Test',
  reason: 'comment',
  title: 'Review',
  updatedAt: 100,
  subjectType: 'pullRequest',
  unread: true,
} as NotificationThread
const summary = {
  url: 'https://github.com/org/test/pull/7',
  title: 'Change',
  number: 7,
  createdAt: 12,
  state: 'open',
  isDraft: false,
} as PullRequestSummary
function fixture() {
  const task = {
    id: 'task',
    project_id: 'p',
    status: 'idle',
    title: 'New task',
    auto_title: 'Patch',
    workspace: { kind: 'worktree', branch: 'topic', path: '/work' },
    turns: [{ id: 't', started_at: 10, completed_at: 20 }],
    messages: [],
  } as unknown as AgentSession
  const state = {
    tasks: [task],
    threads: [{ ...thread }],
    prs: [{ ...summary }],
    current: true,
    branch: 'topic',
    answer: 'address-review',
    confidence: 0.96,
    onEvaluate: () => {},
  }
  const calls: Command[] = []
  const client = {
    connected: true,
    async request(c: Command, session?: string) {
      calls.push(c)
      if (c.type === 'workspace') {
        if (c.operation.type === 'listPullRequests')
          return { type: 'workspace', result: { type: 'pullRequests', entries: state.prs } }
        if (c.operation.type === 'inspectBranchMetadata')
          return {
            type: 'workspace',
            result: { type: 'branchMetadata', snapshot: { current: state.branch } },
          }
      }
      if (c.type === 'getSettings')
        return {
          type: 'settings',
          settings: {
            eval: { provider: 'typeSafe' },
            inference: { typeSafe: { credentialConfigured: true } },
          },
        }
      if (c.type === 'hydrateSession') return { type: 'session', session: task }
      if (c.type === 'evaluate') {
        if (session !== task.id) throw Error('wrong session')
        state.onEvaluate()
        const choice = state.answer
        return {
          type: 'evaluation',
          evaluation: {
            answers: {
              suggestion: {
                type: 'choice',
                choice,
                probabilities: { ignore: 1 - state.confidence, [choice]: state.confidence },
              },
            },
          },
        }
      }
      throw Error('unexpected request')
    },
  } as unknown as WakuClient
  const controller = inboxActions(
    client,
    () => state.tasks,
    () => state.threads,
  )
  const dispatch: string[] = []
  const claim = () =>
    controller.claim(
      task,
      () => state.current,
      (id, turn) => {
        dispatch.push(id + ':' + turn)
        return true
      },
    )
  const load = (row = task) => readSidebarPullRequest(client, row, '/work', () => true)
  const ticket = () => predictionQueue(client)[task.id]
  return { client, state, task, claim, calls, ticket, dispatch, load, controller }
}
beforeEach(() => suggestions.restore('test', importedSuggestions({}), null))
afterEach(() =>
  suggestions.restore(
    'test',
    importedSuggestions({ action_predictions_enabled: false, status_markers_enabled: false }),
    null,
  ),
)
test('only unread pull request events with an actionable reason are eligible', () => {
  for (const reason of ['author', 'subscribed', 'mention', 'comment'] as const)
    expect(inboxCandidate({ ...thread, reason })).toBe('address-review')
  expect(inboxCandidate({ ...thread, reason: 'ciActivity' })).toBe('fix-ci')
  expect(inboxCandidate({ ...thread, unread: false })).toBeUndefined()
  expect(inboxCandidate({ ...thread, subjectType: 'issue' })).toBeUndefined()
  expect(inboxCandidate({ ...thread, reason: 'reviewRequested' })).toBeUndefined()
})
test('reuses the sidebar window without scanning repositories, and sends one bounded question per revision', async () => {
  const f = fixture()
  await f.claim()
  expect(f.calls).toEqual([])
  await f.load()
  await Promise.all([f.claim(), f.claim()])
  await f.claim()
  expect(f.calls.map((c) => c.type)).toEqual([
    'workspace',
    'getSettings',
    'evaluate',
    'hydrateSession',
  ])
  expect(f.calls[2]).toMatchObject({
    type: 'evaluate',
    feature: 'inbox-action',
    state: {
      session: { title: 'Patch' },
      notification: { repo: 'Org/Test', updatedAt: 100 },
      pullRequest: { number: 7, title: 'Change' },
    },
    questions: { suggestion: { type: 'choice' } },
  })
  expect(f.ticket()?.pick).toBe('address-review')
  expect(f.dispatch).toEqual([])
  f.state.threads.unshift({ ...thread, updatedAt: 105, reason: 'ciActivity' })
  f.state.answer = 'fix-ci'
  await f.claim()
  expect(f.ticket()?.pick).toBe('fix-ci')
  expect(f.calls.filter((c) => c.type === 'evaluate')).toHaveLength(2)
  f.state.threads = []
  await f.claim()
  expect(f.ticket()).toBeUndefined()
})
test('first matching task wins, excluding other windows, private tasks and wrong hosts', async () => {
  const f = fixture()
  const sibling = { ...f.task, id: 'sibling' }
  f.state.tasks.unshift(sibling)
  await f.load(sibling)
  await f.load()
  await f.claim()
  expect(f.ticket()).toBeUndefined()
  sibling.archived_at = 1
  f.task.incognito = true
  await f.claim()
  expect(f.ticket()).toBeUndefined()
  f.task.incognito = false
  f.state.threads = [{ ...thread, repo: 'Other/Test' }]
  await f.claim()
  expect(f.ticket()).toBeUndefined()
  f.state.threads = [thread]
  await f.claim()
  expect(f.ticket()?.pick).toBe('address-review')
  const g = fixture()
  g.state.prs[0]!.createdAt = 1
  await g.load()
  await g.claim()
  expect(g.ticket()).toBeUndefined()
})
test('late, weak, ignored and mismatched answers never create a chip or auto-send', async () => {
  for (const mode of [
    'read',
    'leave',
    'stale',
    'checkout',
    'disabled',
    'clear',
    'ignore',
    'weak',
    'different',
    'sent',
    'busy',
  ]) {
    const f = fixture()
    suggestions.state.disabled = []
    suggestions.state.automatic = { 'address-review': 90 }
    await f.load()
    const check = checkoutPublisher(f.client, f.task.id, '/work')
    check.publish({ current: 'topic' } as BranchSnapshot)
    f.state.onEvaluate = () => {
      if (mode === 'checkout') check.clear()
      if (mode === 'read') f.state.threads[0]!.unread = false
      if (mode === 'leave') f.state.current = false
      if (mode === 'stale') invalidateSidebarPullRequests(f.client, '/work')
      if (mode === 'disabled') suggestions.state.disabled = ['address-review']
      if (mode === 'clear') f.controller.clear()
      if (mode === 'ignore') f.state.answer = 'ignore'
      if (mode === 'weak') f.state.confidence = 0.54
      if (mode === 'different') f.state.answer = 'fix-ci'
      if (mode === 'sent') recordPrompt(f.client, f.task.id)
      if (mode === 'busy') f.task.status = 'working'
    }
    await f.claim()
    expect(f.ticket()).toBeUndefined()
    expect(f.dispatch).toEqual([])
  }
})
test('automation requires the same branch and an open PR and skips newer task activity', async () => {
  for (const mode of ['ok', 'branch', 'closed', 'newer', 'queued']) {
    const f = fixture()
    suggestions.state.automatic = { 'address-review': 95 }
    await f.load()
    if (mode === 'newer') recordPrompt(f.client, f.task.id)
    f.state.onEvaluate = () => {
      if (mode === 'branch') f.state.branch = 'moved'
      if (mode === 'closed') f.state.prs = []
      if (mode === 'queued') f.task.queued_messages = [{} as never]
    }
    await f.claim()
    await f.claim()
    expect(f.dispatch).toEqual(mode === 'ok' ? ['address-review:t'] : [])
    if (mode === 'newer') expect(f.ticket()?.pick).toBe('address-review')
    else expect(f.ticket()).toBeUndefined()
  }
})

test('a rolled-back Mark Done cannot trigger a second automatic submission', async () => {
  const f = fixture()
  suggestions.state.automatic = { 'address-review': 95 }
  await f.load()
  await f.claim()
  f.state.threads = []
  await f.claim()
  f.state.threads = [thread]
  await f.claim()
  expect(f.dispatch).toEqual(['address-review:t'])
  expect(f.calls.filter((c) => c.type === 'evaluate')).toHaveLength(1)
})

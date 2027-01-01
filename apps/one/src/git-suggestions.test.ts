import { expect, test } from 'bun:test'
import type { AgentSession, BranchSnapshot, Command, WakuClient } from '@waku/client'
import {
  acceptGitOffer,
  cachedCommitSummary,
  checkoutPublisher,
  checkoutSignals,
  suggestedGitAction,
  type GitOffer,
} from './git-suggestions'
import { beginGitOperation } from './git-operation'
import { runPaletteGit, type PaletteGit } from './palette-git'
import { canSuggestPR, nextQuestions } from './next-action'
import { readSidebarPullRequest, invalidateSidebarPullRequests } from './sidebar-pull-request'
import { watchTaskChangeCounts } from './task-change-counts'
import { invalidateCheckout } from './workspace-invalidation'

const snapshot = (can_pull = true, current = 'topic') =>
  ({ can_pull, current, remote_default: 'main', additions: 0, deletions: 0 }) as BranchSnapshot
function fixture() {
  const client = { connected: true } as WakuClient
  const checkout = JSON.stringify(['daemon', '/tree'])
  const publisher = checkoutPublisher(client, 's', '/tree')
  publisher.publish(snapshot())
  const branch = checkoutSignals(client).s!
  const offer: GitOffer = {
    client,
    checkout,
    taskId: 's',
    revision: branch.revision,
    action: 'sync',
  }
  const calls: string[] = []
  const git = {
    client,
    cwd: '/tree',
    commit: {
      task: { id: 's' },
      checkout,
      available: () => true,
      current: () => true,
      pendingCommit: null,
    },
    run: (action: string, expected: string) => calls.push(action + ' ' + expected),
  } as unknown as PaletteGit
  const accept = (next: GitOffer = offer) => acceptGitOffer(next, git, () => calls.push('dialog'))
  return { client, checkout, publisher, branch, offer, calls, git, accept }
}
test('clean pull outranks regular suggestions, honors opt-outs and keeps Git separate from prompts', () => {
  const { branch, offer, accept, calls } = fixture()
  expect(suggestedGitAction(branch, [], 'push')).toBe('sync')
  expect(suggestedGitAction(branch, ['sync'], 'push')).toBe('push')
  expect(suggestedGitAction(branch, ['sync', 'push'], 'push')).toBeUndefined()
  expect(suggestedGitAction({ ...branch, canPull: false }, [], 'commit-changes')).toBeUndefined()
  expect(suggestedGitAction({ ...branch, branch: null }, [], 'push')).toBeUndefined()
  expect(accept()).toBe(true)
  expect(accept({ ...offer, action: 'push' })).toBe(true)
  expect(accept({ ...offer, action: 'commit' })).toBe(true)
  expect(calls).toEqual(['pull topic', 'push topic', 'dialog'])
})
test('changed checkout, operation, recovery, selection and daemon block old clicks', () => {
  const { accept, checkout, git, offer, publisher, calls } = fixture()
  expect(accept({ ...offer, client: { connected: true } as WakuClient })).toBe(false)
  expect(accept({ ...offer, taskId: 'other' })).toBe(false)
  expect(accept({ ...offer, checkout: 'different' })).toBe(false)
  const finish = beginGitOperation(checkout)!
  try {
    expect(accept()).toBe(false)
  } finally {
    finish()
  }
  git.commit!.pendingCommit = 'pending'
  expect(accept()).toBe(false)
  git.commit!.pendingCommit = null
  git.commit!.current = () => false
  expect(accept()).toBe(false)
  git.commit!.current = () => true
  publisher.publish(snapshot(true, 'other'))
  expect(accept()).toBe(false)
  expect(calls).toEqual([])
})
test('toolbar inspection supplies clean checkout hints without extra reads and clears on invalidation', async () => {
  let reads = 0
  const client = {
    connected: true,
    subscribeConnectionState(f: (state: string) => void) {
      f('connected')
      return () => {}
    },
    async request() {
      reads++
      return { type: 'workspace', result: { type: 'branches', snapshot: snapshot() } }
    },
  } as unknown as WakuClient
  const watcher = watchTaskChangeCounts(client, 's', '/tree', (counts) => expect(counts).toBeNull())
  await Bun.sleep(0)
  expect(checkoutSignals(client).s?.canPull).toBe(true)
  expect(reads).toBe(1)
  invalidateCheckout(client, '/tree')
  expect(checkoutSignals(client).s).toBeUndefined()
  await Bun.sleep(0)
  expect(reads).toBe(2)
  watcher.dispose()
  expect(checkoutSignals(client).s).toBeUndefined()
})
test('a suggested pull rechecks branch and eligibility, and requests only fast forward', async () => {
  const operations: unknown[] = []
  let current = snapshot()
  const client = {
    connected: true,
    async request(c: Command) {
      if (c.type !== 'workspace') throw Error()
      operations.push(c.operation)
      if (c.operation.type === 'inspectBranches')
        return { type: 'workspace', result: { type: 'branches', snapshot: current } }
      if (c.operation.type === 'inspectGitPanel')
        return {
          type: 'workspace',
          result: { type: 'gitPanel', snapshot: { branch: current.current } },
        }
      return { type: 'workspace', result: { type: 'pull', outcome: 'clean' } }
    },
  } as unknown as WakuClient
  const run = (action: 'pull' | 'push') =>
    runPaletteGit(
      client,
      '/tree',
      null,
      action,
      { getItem: () => null } as unknown as Storage,
      'key',
      () => true,
      undefined,
      'topic',
    )
  expect(await run('pull')).toBe('Changes pulled')
  expect(operations.pop()).toEqual({
    type: 'pullUpstream',
    cwd: '/tree',
    strategy: 'merge',
    fast_forward_only: true,
  })
  current = snapshot(false)
  await expect(run('pull')).rejects.toThrow()
  current = snapshot(true, 'other')
  await expect(run('pull')).rejects.toThrow()
  await expect(run('push')).rejects.toThrow()
  expect(operations).toHaveLength(4)
})
test('default branch and open PR evidence suppress the open PR prompt on only that checkout', async () => {
  const client = {
    connected: true,
    async request() {
      return {
        type: 'workspace',
        result: { type: 'pullRequests', entries: [{ state: 'open', isDraft: true, number: 1 }] },
      }
    },
  } as unknown as WakuClient
  const task = {
    id: 's',
    workspace: { kind: 'worktree', branch: 'topic' },
    turns: [{ id: 't', checkpoint: { files: [{}] } }],
    transcript_blocks: [],
  } as unknown as AgentSession
  const branch = checkoutPublisher(client, 's', '/tree')
  branch.publish(snapshot(false, 'main'))
  expect(canSuggestPR(client, 's')).toBe(false)
  branch.publish(snapshot(false))
  expect(canSuggestPR(client, 's')).toBe(true)
  await readSidebarPullRequest(client, task, '/tree', () => true)
  expect(canSuggestPR(client, 's')).toBe(false)
  expect(
    nextQuestions(task, 't', false, 1, canSuggestPR(client, 's')).nextAction.criteria['open-pr'],
  ).toBeUndefined()
  branch.publish(snapshot(false, 'other'))
  expect(canSuggestPR(client, 's')).toBe(true)
  invalidateSidebarPullRequests(client, '/tree')
  branch.publish(snapshot(false))
  expect(canSuggestPR(client, 's')).toBe(true)
})

test('the commit dialog starts with only the matching toolbar branch and change totals', () => {
  const { client, publisher } = fixture()
  publisher.publish({ ...snapshot(), additions: 1200, deletions: 17 })
  const initial = cachedCommitSummary(client, 's', '/tree')
  expect(initial).toEqual({
    branch: 'topic', additions: 1200, deletions: 17, staged_additions: 0, staged_deletions: 0,
  })
  const empty = {
    branch: 'HEAD', additions: 0, deletions: 0, staged_additions: 0, staged_deletions: 0,
  }
  expect(cachedCommitSummary(client, 's', '/other')).toEqual(empty)
  expect(cachedCommitSummary(client, 'other', '/tree')).toEqual(empty)
  expect(cachedCommitSummary(client, undefined, '/tree')).toEqual(empty)
  expect(cachedCommitSummary(fixture().client, 's', '/tree').additions).toBe(0)
  publisher.publish({ ...snapshot(), current: null, detached_head: 'abc1234' })
  expect(cachedCommitSummary(client, 's', '/tree').branch).toBe('abc1234')
  expect(suggestedGitAction(checkoutSignals(client).s, [], 'push')).toBeUndefined()
  expect(initial.branch).toBe('topic')
  publisher.clear()
  expect(cachedCommitSummary(client, 's', '/tree')).toEqual(empty)
})

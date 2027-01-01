import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { cachedCommitSummary } from './git-suggestions'
import { invalidateCheckout, invalidateTaskWorkspace } from './workspace-invalidation'
import { readTaskChangeCounts, watchTaskChangeCounts, type ChangeCounts } from './task-change-counts'
import { matchesTaskReview, type TaskReviewRequest } from './workspace-review-data'

function response(additions: number, deletions: number) {
  return { type: 'workspace', result: { type: 'branches', snapshot: { additions, deletions } } }
}

function fixture() {
  let connected = true
  let notify: ((state: string) => void) | undefined
  const requests: ReturnType<typeof Promise.withResolvers<ReturnType<typeof response>>>[] = []
  const client = {
    get connected() { return connected },
    subscribeConnectionState(listener: (state: string) => void) {
      notify = listener
      listener('connected')
      return () => { notify = undefined }
    },
    request(command: unknown) {
      expect(command).toEqual({ type: 'workspace', operation: { type: 'inspectBranches', cwd: '/tree' } })
      const pending = Promise.withResolvers<ReturnType<typeof response>>()
      requests.push(pending)
      return pending.promise
    },
  } as unknown as WakuClient
  return {
    client, requests,
    connect(value: boolean) {
      connected = value
      notify?.(connected ? 'connected' : 'disconnected')
    },
  }
}

test('change counts hide clean checkouts and preserve one-sided changes', async () => {
  const { client, requests } = fixture()
  for (const [added, removed] of [[0, 0], [7, 0], [0, 11]] as const) {
    const result = readTaskChangeCounts(client, '/tree')
    requests.at(-1)!.resolve(response(added, removed))
    expect(await result).toEqual(added || removed ? { additions: added, deletions: removed } : null)
  }
})

test('a busy checkout coalesces refreshes and drops late, disconnected and unmounted results', async () => {
  const { client, requests, connect } = fixture()
  const values: (ChangeCounts | null)[] = []
  const watcher = watchTaskChangeCounts(client, 'task', '/tree', value => values.push(value))
  expect(requests).toHaveLength(1)
  invalidateTaskWorkspace(client, 'task')
  invalidateCheckout(client, '/tree')
  requests[0]!.resolve(response(1, 2))
  await Bun.sleep(0)
  expect(requests).toHaveLength(2)
  const summary = () => cachedCommitSummary(client, 'task', '/tree')
  expect(summary().additions).toBe(0)
  expect(values).toEqual([])
  requests[1]!.resolve(response(3, 4))
  await Bun.sleep(0)
  expect(values).toEqual([{ additions: 3, deletions: 4 }])
  expect(summary()).toMatchObject({ additions: 3, deletions: 4 })
  invalidateCheckout(client, '/other')
  expect(requests).toHaveLength(2)
  invalidateCheckout(client, '/tree')
  expect(summary().additions).toBe(0)
  connect(false)
  connect(true)
  requests[2]!.resolve(response(5, 6))
  await Bun.sleep(0)
  expect(values.at(-1)).toBeNull()
  expect(summary().deletions).toBe(0)
  requests[3]!.reject(new Error('not a repository'))
  await Bun.sleep(0)
  expect(values).toEqual([{ additions: 3, deletions: 4 }, null, null])
  invalidateCheckout(client, '/tree')
  watcher.dispose()
  requests[4]!.resolve(response(10, 10))
  invalidateTaskWorkspace(client, 'task')
  connect(true)
  await Bun.sleep(0)
  expect(values).toHaveLength(3)
  expect(requests).toHaveLength(5)
})

test('header and turn reviews are scoped to the exact daemon, task and checkout', () => {
  const { client } = fixture()
  const owner = { client, cwd: '/tree', id: 'visit' }
  const requests: TaskReviewRequest[] = [
    { ...owner, taskId: 'task', source: 'uncommitted' },
    { ...owner, taskId: 'task', source: 'branch' },
    { ...owner, source: { lastTurn: { session_id: 'task', turn_id: 'turn', turn_count: 1 } } },
  ]
  for (const request of requests) {
    expect(matchesTaskReview(request, client, '/tree', 'task')).toBe(true)
    expect(matchesTaskReview(request, fixture().client, '/tree', 'task')).toBe(false)
    expect(matchesTaskReview(request, client, '/other', 'task')).toBe(false)
    expect(matchesTaskReview(request, client, '/tree', 'other')).toBe(false)
  }
})

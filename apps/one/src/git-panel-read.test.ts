import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { createGitPanelReader } from './git-panel-read'
import { invalidateTaskWorkspace, subscribeWorkspaceInvalidation } from './workspace-invalidation'

function status(head: string | null) {
  return {
    type: 'workspace',
    result: {
      type: 'gitPanel',
      snapshot: { branch: 'topic', head, staged: [], unstaged: [], can_push: true },
    },
  }
}

test('workspace changes retire the pre-stage read before another panel inspection starts', async () => {
  const reader = createGitPanelReader()
  const pending = Promise.withResolvers<unknown>()
  const calls: string[] = []
  const client = {
    request({ operation }: { operation: { type: string } }) {
      calls.push(operation.type)
      return pending.promise
    },
  } as unknown as WakuClient
  const stop = subscribeWorkspaceInvalidation(client, 'task', reader.invalidate)
  const old = reader.read(client, '/repo', null, false)
  invalidateTaskWorkspace(client, 'task')
  pending.resolve(status(null))
  expect(await old).toBeUndefined()
  expect(calls).toEqual(['inspectGitPanel'])
  stop()
})

test('a late legacy history read cannot replace a newer checkout snapshot', async () => {
  const reader = createGitPanelReader()
  const started = Promise.withResolvers<void>()
  const history = Promise.withResolvers<unknown>()
  let legacy = true
  const client = {
    async request({ operation }: { operation: { type: string } }) {
      if (operation.type === 'inspectGitPanel') return status(legacy ? null : 'new')
      started.resolve()
      return history.promise
    },
  } as unknown as WakuClient
  const first = reader.read(client, '/repo', null, false)
  await started.promise
  legacy = false
  const next = await reader.read(client, '/repo', null, false)
  history.resolve({ type: 'workspace', result: { type: 'commits', entries: [{ sha: 'old' }] } })
  expect(await first).toBeUndefined()
  expect(next?.reviewed.head).toBe('new')
})

test('a stale failure is ignored, active errors and non-repositories remain distinct', async () => {
  const reader = createGitPanelReader()
  const client = {
    async request() {
      throw new Error('offline')
    },
  } as unknown as WakuClient
  const old = reader.read(client, '/repo', null, false)
  reader.invalidate()
  expect(await old).toBeUndefined()
  await expect(reader.read(client, '/repo', null, false)).rejects.toThrow('offline')
  const missing = {
    async request() {
      return { type: 'workspace', result: { type: 'gitPanel', snapshot: null } }
    },
  } as unknown as WakuClient
  expect(await reader.read(missing, '/repo', null, false)).toBeNull()
})

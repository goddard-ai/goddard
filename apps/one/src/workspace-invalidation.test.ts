import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { invalidateTaskWorkspace, subscribeWorkspaceInvalidation } from './workspace-invalidation'

test('workspace invalidation reaches only the matching connection and task', () => {
  const first = {} as WakuClient
  const second = {} as WakuClient
  const calls: string[] = []
  const unsubscribe = subscribeWorkspaceInvalidation(first, 'task-a', () => calls.push('a'))
  subscribeWorkspaceInvalidation(first, 'task-b', () => calls.push('b'))
  subscribeWorkspaceInvalidation(second, 'task-a', () => calls.push('other client'))
  invalidateTaskWorkspace(first, 'task-a')
  expect(calls).toEqual(['a'])
  unsubscribe()
  invalidateTaskWorkspace(first, 'task-a')
  invalidateTaskWorkspace(second, 'task-a')
  expect(calls).toEqual(['a', 'other client'])
})

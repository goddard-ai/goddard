import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { invalidateCheckout, invalidateTaskWorkspace, subscribeWorkspaceInvalidation } from './workspace-invalidation'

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

test('checkout changes reach shared views once and leave runtime events task-scoped', () => {
  const client = {} as WakuClient
  const calls: string[] = []
  const shared = () => calls.push('shared')
  const off = subscribeWorkspaceInvalidation(client, 'a', shared, '/repo')
  const other = subscribeWorkspaceInvalidation(client, 'b', shared, '/repo')
  subscribeWorkspaceInvalidation(client, 'b', () => calls.push('b'), '/repo')
  invalidateTaskWorkspace(client, 'a')
  expect(calls).toEqual(['shared'])
  calls.length = 0
  invalidateCheckout(client, '/repo', 'a')
  expect(calls).toEqual(['shared', 'b'])
  off()
  off()
  calls.length = 0
  invalidateCheckout(client, '/repo')
  expect(calls).toEqual(['shared', 'b'])
  other()
  calls.length = 0
  invalidateCheckout(client, '/repo')
  expect(calls).toEqual(['b'])
})

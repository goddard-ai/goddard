import { expect, test } from 'bun:test'
import type { AgentSession, WakuClient } from '@waku/client'
import { rushCheckout } from './rush-checkout'
import { prepareRushReview } from './rush-review'

function fixture(remote: boolean) {
  const task = {
    id: 'rush',
    project_id: 'p',
    history_generation: 4,
    workspace: { kind: 'worktree', path: '/work', baseBranch: 'main' },
  } as AgentSession
  const client = { connected: true } as WakuClient
  const key = remote ? JSON.stringify(['east', task.id]) : task.id
  const target = { key, task, client, identity: client, enabled: true }
  const catalog = { sessions: [task], projects: [{ id: 'p', path: '/repo' }] }
  const checkout = rushCheckout(
    task,
    remote ? { hostId: 'east' } : { daemon: 'local' },
    () => catalog,
  )
  const request = {
    id: 'review',
    client,
    cwd: '/work',
    path: 'src/file with spaces.ts',
    source: { lastTurn: { session_id: task.id, turn_id: 'older', turn_count: 3 } },
  }
  return { target, task, client, checkout, catalog, request, key }
}

test('Rush opens the chosen historical turn and file only on its own local or remote task', () => {
  for (const remote of [false, true]) {
    const { target, checkout, client, task, request, key } = fixture(remote)
    for (const path of [request.path, undefined]) {
      const click = { ...request, path }
      const pending = prepareRushReview(target, checkout, click)!
      expect(pending.resolve(key, client, task, '/work')).toBe(click)
      expect(pending.resolve('covered', client, task, '/work')).toBeNull()
      expect(pending.resolve(key, client, { ...task, id: 'covered' }, '/work')).toBeNull()
    }
  }
})

test('Rush rejects replaced hosts, stale history, and moved checkouts before review', () => {
  const { target, checkout, client, task, request, key, catalog } = fixture(true)
  const other = { connected: true } as WakuClient
  expect(prepareRushReview(target, checkout, { ...request, client: other })).toBeNull()
  expect(prepareRushReview(target, checkout, { ...request, cwd: '/other' })).toBeNull()
  const pending = prepareRushReview(target, checkout, request)!
  expect(pending.resolve(key, other, task, '/work')).toBeNull()
  expect(pending.resolve(key, client, { ...task, history_generation: 5 }, '/work')).toBeNull()
  expect(pending.resolve(key, client, task, '/other')).toBeNull()
  catalog.projects[0]!.path = '/new'
  expect(pending.resolve(key, client, task, '/work')).toBeNull()
  expect(prepareRushReview(target, checkout, request)).toBeNull()
})

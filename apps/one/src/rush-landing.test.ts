import { expect, test } from 'bun:test'
import type { AgentSession, WakuClient } from '@waku/client'
import { rushCheckout } from './rush-checkout'
import { rushLanding } from './rush-landing'

function fixture() {
  const task = {
    id: 'rush',
    project_id: 'p',
    status: 'idle',
    detail_loaded: false,
    workspace: { kind: 'worktree', path: '/rush', branch: 'feature', baseBranch: 'main' },
  } as unknown as AgentSession
  const calls: unknown[] = []
  const state = { active: true, owner: true, latest: task }
  const client = {
    connected: true,
    subscribeConnectionState: () => () => {},
    async request(command: { type: string }, id?: string) {
      calls.push([command, id])
      if (command.type === 'loadTaskState') return { type: 'taskState', sessions: [state.latest] }
      return {
        type: 'workspace',
        result: {
          type: 'land',
          outcome: { conflict: { base: 'main', in_progress: 'rebase', files: ['a.ts'] } },
        },
      }
    },
  } as unknown as WakuClient
  const target = { task, client, identity: client, enabled: true, key: 'rush' }
  const catalog = () => ({ projects: [{ id: 'p', path: '/repo' }], sessions: [task] })
  const checkout = rushCheckout(task, { daemon: 'local' }, catalog)
  const valid = () => state.active
  return { target, catalog, checkout, valid, state, calls }
}

test('remote Rush requires a ready transport owner and rechecks it before dispatch', () => {
  const { target, catalog, valid, state } = fixture()
  const checkout = rushCheckout(target.task, { hostId: 'east' }, catalog)
  const remote = { scope: 'transport', ready: true, current: () => state.owner }
  expect(rushLanding(target, checkout, valid, { ...remote, scope: null })).toBeNull()
  expect(rushLanding(target, checkout, valid, { ...remote, ready: false })).toBeNull()
  const visit = rushLanding(target, checkout, valid, remote)!
  expect(visit.current()).toBe(true)
  state.owner = false
  expect(visit.current()).toBe(false)
  state.owner = true
  state.active = false
  expect(visit.current()).toBe(false)
})

test('Rush lands the linked checkout and reopens its conflict without submitting twice', async () => {
  const { target, checkout, valid, calls } = fixture()
  const original = Object.getOwnPropertyDescriptor(globalThis, 'localStorage')
  const rows = new Map<string, string>()
  const storage = {
    getItem: (key: string) => rows.get(key) ?? null,
    setItem: (key: string, value: string) => rows.set(key, value),
    removeItem: (key: string) => rows.delete(key),
  }
  Object.defineProperty(globalThis, 'localStorage', { value: storage, configurable: true })
  try {
    const visit = rushLanding(target, checkout, valid, null)!
    let reviews = 0
    const notices: string[] = []
    const git = () =>
      visit.commands(
        (message) => notices.push(message),
        () => {},
        () => {
          reviews++
        },
        undefined,
        undefined,
        'en',
      )
    await git()!.land!.run()
    expect(notices).toEqual([])
    expect(reviews).toBe(1)
    expect(calls).toEqual([
      [{ type: 'loadTaskState' }, undefined],
      [
        {
          type: 'workspace',
          operation: { type: 'land', cwd: '/rush', base: 'main', strategy: 'rebase' },
        },
        'rush',
      ],
    ])
    await git()!.land!.run()
    expect(reviews).toBe(2)
    expect(calls).toHaveLength(2)
  } finally {
    if (original) Object.defineProperty(globalThis, 'localStorage', original)
    else Reflect.deleteProperty(globalThis, 'localStorage')
  }
})

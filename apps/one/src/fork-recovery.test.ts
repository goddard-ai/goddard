import { afterEach, beforeEach, expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { createForkRecovery } from './fork-recovery'
import { forkResponse } from './response-fork'

const original = Object.getOwnPropertyDescriptor(globalThis, 'localStorage')
let records: Map<string, string>
beforeEach(() => {
  records = new Map()
  Object.defineProperty(globalThis, 'localStorage', {
    configurable: true,
    value: {
      getItem: (key: string) => records.get(key) ?? null,
      setItem: (key: string, value: string) => records.set(key, value),
      removeItem: (key: string) => records.delete(key),
    },
  })
})
afterEach(() => {
  if (original) Object.defineProperty(globalThis, 'localStorage', original)
  else Reflect.deleteProperty(globalThis, 'localStorage')
})

test('lost fork replies retain a scoped marker until the user checks', async () => {
  const recovery = createForkRecovery('host-a', 'task', false)
  const source = {
    id: 'task', project_id: 'project', status: 'idle', provider: 'codex',
    provider_cursor: { provider: 'codex', threadId: 'thread' },
    turns: [{ id: 'turn', turn_count: 1, status: 'completed', provider_turn_started: true }],
  }
  const client = {
    subscribeConnectionState: (listener: (state: string) => void) => {
      listener('connected')
      return () => {}
    },
    request: async (command: { type: string }) => {
      if (command.type === 'hydrateSession') return { type: 'session', session: source }
      expect(recovery.read()).not.toBeNull()
      throw new Error('reply lost')
    },
  } as unknown as WakuClient
  await expect(forkResponse(
    client, 'task', { turnId: 'turn', turnCount: 1, historyGeneration: 0 },
    () => true, '/repo', () => recovery.begin(),
  )).rejects.toThrow('reply lost')
  const restarted = createForkRecovery('host-a', 'task', false)
  const marker = restarted.read()!
  expect(() => restarted.begin()).toThrow('previous fork')
  expect(createForkRecovery('host-b', 'task', false).read()).toBeNull()
  expect(() => restarted.clear(crypto.randomUUID())).toThrow('changed')
  expect(restarted.read()).toBe(marker)
  restarted.clear(marker)
  expect(restarted.read()).toBeNull()
})

test('storage failure prevents dispatch instead of leaving an untracked fork', async () => {
  Object.defineProperty(globalThis, 'localStorage', {
    configurable: true,
    value: {
      getItem: () => null,
      setItem: () => { throw new Error('storage unavailable') },
    },
  })
  const recovery = createForkRecovery('host', 'task', false)
  const calls: string[] = []
  const client = {
    subscribeConnectionState: (listener: (state: string) => void) => {
      listener('connected')
      return () => {}
    },
    request: async (command: { type: string }) => {
      calls.push(command.type)
      return {
        type: 'session',
        session: {
          id: 'task', status: 'idle', provider: 'codex',
          provider_cursor: { provider: 'codex', threadId: 'thread' },
          turns: [{ id: 'turn', turn_count: 1, status: 'completed', provider_turn_started: true }],
        },
      }
    },
  } as unknown as WakuClient
  await expect(forkResponse(
    client, 'task', { turnId: 'turn', turnCount: 1, historyGeneration: 0 },
    () => true, '/repo', () => recovery.begin(),
  )).rejects.toThrow('storage unavailable')
  expect(calls).toEqual(['hydrateSession'])
})

test('private recovery stays in memory and never writes a marker', () => {
  const recovery = createForkRecovery('private-host', 'private-task', true)
  const marker = recovery.begin()
  expect(createForkRecovery('private-host', 'private-task', true).read()).toBe(marker)
  expect(records.size).toBe(0)
  recovery.clear(marker)
})

test('privacy changes preserve an uncertain fork and remove its persistent marker', () => {
  const ordinary = createForkRecovery('host', 'task', false)
  const marker = ordinary.begin()
  expect(records.size).toBe(1)
  const privateTask = createForkRecovery('host', 'task', true)
  privateTask.activate()
  expect(privateTask.read()).toBe(marker)
  expect(records.size).toBe(0)
  // A response started before the privacy change still clears under the new policy.
  ordinary.clear(marker)
  expect(records.size).toBe(0)
  expect(privateTask.read()).toBeNull()
})

test('an uncertain private fork remains fenced if the task becomes non-private', () => {
  const privateTask = createForkRecovery('host', 'task', true)
  const marker = privateTask.begin()
  const ordinary = createForkRecovery('host', 'task', false)
  ordinary.activate()
  expect(ordinary.read()).toBe(marker)
  expect(records.size).toBe(1)
  privateTask.clear(marker)
  expect(ordinary.read()).toBeNull()
  expect(records.size).toBe(0)
})

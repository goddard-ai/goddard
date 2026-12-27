import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { invalidateCheckout, invalidateTaskWorkspace } from './workspace-invalidation'
import { watchLandedStatus, type LandedStatus } from './landed-status'
import { pushLandedBase } from './landed-push-action'

function fixture() {
  const listeners = new Set<(state: 'connected' | 'disconnected') => void>()
  const reads: Array<{
    base: string
    cwd: string
    resolve: (ahead: number | null, upstream?: string | null) => void
    reject: () => void
  }> = []
  let connected = true
  const client = {
    get connected() {
      return connected
    },
    subscribeConnectionState(listener: (state: 'connected' | 'disconnected') => void) {
      listeners.add(listener)
      listener(connected ? 'connected' : 'disconnected')
      return () => listeners.delete(listener)
    },
    request({ operation }: { operation: { type: string; cwd: string; base: string } }) {
      const { base, cwd } = operation
      if (operation.type === 'pushBase')
        return Promise.resolve({
          type: 'workspace',
          result: { type: 'pushBase', outcome: { pushed: { base, upstream: 'origin/' + base } } },
        })
      return new Promise((resolve, reject) =>
        reads.push({
          base,
          cwd,
          reject,
          resolve: (ahead, upstream = 'origin/' + base) =>
            resolve({
              type: 'workspace',
              result: { type: 'basePushState', state: { upstream, ahead } },
            }),
        }),
      )
    },
  } as unknown as WakuClient
  return {
    client,
    listeners,
    reads,
    connect(value: boolean) {
      connected = value
      for (const listener of listeners) listener(value ? 'connected' : 'disconnected')
    },
  }
}

test('visible cards share a read, keep the fallback through refresh, then release subscriptions', async () => {
  const { client, reads, listeners } = fixture()
  const states: LandedStatus[] = []
  const stop = watchLandedStatus(client, 'task', '/work', 'main', (s) => states.push(s))
  const other = watchLandedStatus(client, 'task', '/work', 'main', () => {})
  await Bun.sleep(0)
  expect(reads).toHaveLength(1)
  expect(listeners.size).toBe(1)
  reads[0]!.resolve(2)
  await Bun.sleep(0)
  invalidateCheckout(client, '/work')
  invalidateTaskWorkspace(client, 'task')
  await Bun.sleep(0)
  expect(reads).toHaveLength(2)
  expect(states.at(-1)?.ahead).toBe(2)
  reads[1]!.reject()
  await Bun.sleep(0)
  expect(states.at(-1)).toBeNull()
  other()
  stop()
  invalidateCheckout(client, '/work')
  await Bun.sleep(0)
  expect(reads).toHaveLength(2)
  expect(listeners.size).toBe(0)
})

test('late reads from a disconnected daemon cannot restore the archive action', async () => {
  const { client, reads, connect } = fixture()
  const states: LandedStatus[] = []
  const stop = watchLandedStatus(client, 'task', '/work', 'main', (s) => states.push(s))
  await Bun.sleep(0)
  connect(false)
  connect(true)
  await Bun.sleep(0)
  reads[1]!.resolve(null)
  await Bun.sleep(0)
  reads[0]!.resolve(0)
  await Bun.sleep(0)
  expect(states.at(-1)).toEqual({ name: 'origin/main', ahead: null })
  connect(false)
  expect(states.at(-1)).toBeNull()
  stop()
})

test('a confirmed push refreshes only receipts for that daemon, checkout and base', async () => {
  const { client, reads } = fixture()
  const states: LandedStatus[] = []
  const stop = watchLandedStatus(client, 'task', '/work', 'main', (s) => states.push(s))
  const sibling = watchLandedStatus(client, 'other', '/work', 'release', () => {})
  await Bun.sleep(0)
  reads[0]!.resolve(1)
  reads[1]!.resolve(0, null)
  await Bun.sleep(0)
  const push = pushLandedBase(client, '/work', 'main', 'origin/main', () => true)
  reads[2]!.resolve(1)
  expect(await push).toBeTrue()
  expect(states.at(-1)?.pushing).toBeTrue()
  await Bun.sleep(0)
  expect(reads.map((r) => r.base)).toEqual(['main', 'release', 'main', 'main'])
  reads[3]!.resolve(0)
  await Bun.sleep(0)
  expect(states.at(-1)?.ahead).toBe(0)
  stop()
  sibling()
})

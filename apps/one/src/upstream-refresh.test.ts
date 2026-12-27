import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { invalidateCheckout, subscribeWorkspaceInvalidation } from './workspace-invalidation'
import { watchLandedStatus } from './landed-status'
import { refreshUpstream } from './upstream-refresh'

function fixture() {
  const subscriptions = new Set<(state: 'connected' | 'disconnected') => void>()
  const calls: string[] = []
  const pending: { finish: (success: boolean) => void; fail: () => void }[] = []
  let ahead = 1
  const client = {
    connected: true,
    subscribeConnectionState(listener: (state: 'connected' | 'disconnected') => void) {
      subscriptions.add(listener)
      listener('connected')
      return () => subscriptions.delete(listener)
    },
    request({ operation }: { operation: { type: string; cwd: string; base: string } }) {
      calls.push(operation.type + ' ' + operation.cwd + ' ' + operation.base)
      if (operation.type === 'basePushState')
        return Promise.resolve({
          type: 'workspace',
          result: { type: 'basePushState', state: { ahead, upstream: 'origin/main' } },
        })
      return new Promise((resolve, reject) =>
        pending.push({
          finish(value) {
            if (value) ahead = 0
            resolve({ type: 'workspace', result: { type: 'bool', value } })
          },
          fail: reject,
        }),
      )
    },
  } as unknown as WakuClient
  return { client, calls, pending, subscriptions }
}

test('one fetch per daemon, checkout and branch even across remounts and slow failures', async () => {
  const a = fixture()
  const b = fixture()
  const refresh = (at: number) => refreshUpstream(a.client, '/repo', 'main', at)
  const first = refresh(0)
  expect(refresh(61_000)).toBe(first)
  a.pending[0]!.fail()
  await first
  expect(refresh(59_999)).toBeUndefined()
  const next = refresh(60_000)
  const sibling = refreshUpstream(a.client, '/other', 'main', 60_000)
  const other = refreshUpstream(a.client, '/repo', 'feature', 60_000)
  const remote = refreshUpstream(b.client, '/repo', 'main', 60_000)
  expect(a.calls).toEqual([
    'fetchUpstream /repo main',
    'fetchUpstream /repo main',
    'fetchUpstream /other main',
    'fetchUpstream /repo feature',
  ])
  expect(b.pending).toHaveLength(1)
  for (const fetch of [...a.pending.slice(1), ...b.pending]) fetch.finish(false)
  await Promise.all([next, sibling, other, remote])
  expect(a.subscriptions.size).toBe(0)
})

test('only successful fetches on the original connection invalidate matching checkouts', async () => {
  const { client, subscriptions, pending } = fixture()
  const calls: string[] = []
  const stops = ['/repo', '/repo/nested', '/repository'].map((cwd) =>
    subscribeWorkspaceInvalidation(client, cwd, () => calls.push(cwd), cwd),
  )
  for (const base of ['failed', 'absent', 'stale', 'current']) {
    const refresh = refreshUpstream(client, '/repo', base)
    if (base === 'stale')
      for (const fn of subscriptions) {
        fn('disconnected')
        fn('connected')
      }
    if (base === 'failed') pending.at(-1)!.fail()
    else pending.at(-1)!.finish(base !== 'absent')
    await refresh
    if (base !== 'current') expect(calls).toEqual([])
  }
  expect(calls).toEqual(['/repo', '/repo/nested'])
  stops.forEach((stop) => stop())
})

test('landed receipts honor automatic fetch and re-read after success without a fetch loop', async () => {
  const { client, pending, calls } = fixture()
  const values: Array<number | null> = []
  const stop = watchLandedStatus(
    client,
    'task',
    '/repo',
    'main',
    (s) => values.push(s?.ahead ?? null),
    false,
  )
  await Bun.sleep(0)
  expect(pending).toHaveLength(0)
  const other = watchLandedStatus(client, 'task', '/repo', 'main', () => {}, true)
  expect(values.at(-1)).toBe(1)
  pending[0]!.finish(true)
  await Bun.sleep(0)
  expect(values.at(-1)).toBe(0)
  expect(calls).toEqual([
    'basePushState /repo main',
    'fetchUpstream /repo main',
    'basePushState /repo main',
  ])
  other()
  invalidateCheckout(client, '/repo')
  await Bun.sleep(0)
  expect(pending).toHaveLength(1)
  stop()
})

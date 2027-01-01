import { expect, test } from 'bun:test'
import type { ResponsePayload, WakuClient } from '@waku/client'
import { subscribe } from 'onyxia/valtio'
import { createDesktopDaemonState } from './desktop-daemon-state'

function catalog(status: 'working' | 'idle') {
  return {
    type: 'taskState',
    projects: [],
    sessions: [{ id: 'task', status }],
  } as Extract<ResponsePayload, { type: 'taskState' }>
}

test('successive daemon updates reach subscribers without waiting for a frame', async () => {
  const store = createDesktopDaemonState(null)
  const client = {} as WakuClient
  const received: unknown[] = []
  const stop = subscribe(store.state, () => {
    if (store.state.catalogCurrent) received.push(store.state.taskState)
  })
  store.setConnectedClient(client)
  store.setStatus('connected', null)
  for (const status of ['working', 'idle', 'working', 'idle'] as const) {
    const next = catalog(status)
    store.publishCatalog(client, next)
    await Promise.resolve()
    expect(received.at(-1)).toBe(next)
  }
  stop()
  expect(received).toHaveLength(4)
  expect(store.state.connectedClient).toBe(client)
})

test('cached tasks stay visible but cannot drive observers until the reconnect refresh', () => {
  const store = createDesktopDaemonState(null)
  const first = {} as WakuClient
  const second = {} as WakuClient
  const original = catalog('working')
  store.setConnectedClient(first)
  store.publishCatalog(first, original)
  store.setConnectedClient(null)
  expect(store.state.taskState).toBe(original)
  expect(store.state.catalogCurrent).toBe(false)
  expect(store.publishCatalog(first, catalog('idle'))).toBe(false)
  store.setConnectedClient(first)
  expect(store.state.catalogCurrent).toBe(false)
  store.setConnectedClient(second)
  store.setTaskState(current => current && { ...current, sessions: [] })
  store.setTaskState(current => {
    expect(current?.sessions).toHaveLength(0)
    return current
  })
  expect(original.sessions).toHaveLength(1)
  expect(store.state.catalogCurrent).toBe(false)
  expect(store.publishCatalog(first, catalog('working'))).toBe(false)
  const fresh = catalog('idle')
  expect(store.publishCatalog(second, fresh)).toBe(true)
  expect(store.state.taskState).toBe(fresh)
  expect(store.state.catalogCurrent).toBe(true)
  store.setTaskState(null)
  expect(store.state.catalogCurrent).toBe(false)
})

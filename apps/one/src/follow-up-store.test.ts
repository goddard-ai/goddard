import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { createFollowUpStore } from './follow-up-store'

test('rewind exclusivity waits for an in-flight follow-up refresh and blocks mutations', async () => {
  let finish!: (response: unknown) => void
  const response = new Promise((resolve) => {
    finish = resolve
  })
  const client = { request: () => response } as unknown as WakuClient
  const store = createFollowUpStore(
    () => {},
    async () => {},
    async () => {},
  )
  store.setClient(client)
  const refresh = store.refresh('task')
  expect(store.beginExclusive('task')).toBe(false)
  finish({ type: 'session', session: { id: 'task', messages: [], turns: [], queued_messages: [] } })
  await refresh
  expect(store.beginExclusive('task')).toBe(true)
  await expect(store.remove('task', 'queued')).rejects.toThrow('being rewound')
  store.setClient(null)
  store.endExclusive('task')
})

test('a fork holds the queue until completion and reports the active operation', async () => {
  const store = createFollowUpStore(() => {}, async () => {}, async () => {})
  const client = {} as WakuClient
  store.setClient(client)
  expect(store.beginExclusive('task', 'fork')).toBe(true)
  expect(store.beginExclusive('task')).toBe(false)
  expect(store.allowsComposerSend('task', client)).toBe(false)
  await expect(store.remove('task', 'queued')).rejects.toThrow('being forked')
  store.setClient(null)
  store.endExclusive('task')
  store.setClient(client)
  expect(store.allowsComposerSend('task', client)).toBe(true)
})

test('editing holds the local queue until the draft and removal finish', async () => {
  let release!: () => void
  const waiting = new Promise<void>((resolve) => {
    release = resolve
  })
  const calls: string[] = []
  const client = {
    request: async (command: { type: string }) => {
      calls.push(command.type)
      if (command.type === 'setDesktopQueuedPrompt') return { type: 'ack' }
      if (command.type === 'hydrateSession')
        return {
          type: 'session',
          session: { id: 'task', messages: [], turns: [], queued_messages: [] },
        }
      throw new Error('Unexpected queue request')
    },
  } as unknown as WakuClient
  const store = createFollowUpStore(() => {}, async () => {}, async () => {})
  store.setClient(client)
  const editing = store.edit('task', 'queued', async (remove) => {
    await waiting
    await remove()
  })
  await store.refresh('task')
  expect(calls).toEqual([])
  await expect(store.remove('task', 'queued')).rejects.toThrow('being edited')
  store.setClient(null)
  store.setClient(client)
  await store.refresh('task')
  expect(calls).toEqual([])
  expect(store.beginExclusive('task')).toBe(false)
  await expect(store.remove('task', 'queued')).rejects.toThrow('being edited')
  release()
  await expect(editing).rejects.toThrow('connection changed')
  expect(calls.filter((type) => type === 'setDesktopQueuedPrompt')).toHaveLength(0)
})

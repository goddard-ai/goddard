import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { snapshot } from 'onyxia/valtio'
import { createTranscriptStore } from './transcript-store'

test('late task and disconnected responses cannot replace the active transcript', async () => {
  const pending: Array<(response: unknown) => void> = []
  const client = {
    transcriptWindowsAvailable: false,
    request: () => new Promise((resolve) => pending.push(resolve)),
  } as unknown as WakuClient
  const store = createTranscriptStore()
  const first = store.open(client, 'first')
  const second = store.open(client, 'second')
  pending[1]!({ type: 'session', session: { id: 'second' } })
  await second
  pending[0]!({ type: 'session', session: { id: 'first' } })
  await first
  expect(snapshot(store).taskId).toBe('second')
  expect(snapshot(store).data?.kind).toBe('legacy')

  const third = store.open(client, 'third')
  store.clear()
  pending[2]!({ type: 'session', session: { id: 'third' } })
  await third
  expect(snapshot(store).taskId).toBeNull()
  expect(snapshot(store).data).toBeNull()
})

test('loads UTF-8 message ranges and rejects a changed payload', async () => {
  const requests: any[] = []
  let stale = false
  const client = {
    transcriptWindowsAvailable: true,
    request: async (command: any) => {
      requests.push(command)
      if (command.type === 'readTranscriptWindow') return { type: 'transcriptWindow', window: {
        sessionId: 'task', entries: [{ data: { kind: 'message', message: { id: 'm', content: 'é' }, payloads: [{ field: 'content', revision: 2, bytes: 5, available: true }] } }],
      } }
      return { type: 'transcriptPayload', payload: { entryId: 'm', field: 'content', revision: 2, offset: 2, totalBytes: 5, content: 'abc', complete: true, stale } }
    },
  } as unknown as WakuClient
  const store = createTranscriptStore()
  await store.open(client, 'task')
  stale = true
  await store.moreMessage(client, 'm')
  expect(snapshot(store).error).toContain('message changed')
  stale = false
  await store.moreMessage(client, 'm')
  const data = snapshot(store).data
  expect(data?.kind === 'window' && data.window.entries[0]?.data.kind === 'message' && data.window.entries[0].data.message.content).toBe('éabc')
  expect(requests[1].request.offset).toBe(2)
})

test('loads activity output on demand and discards a late response after task switch', async () => {
  let resolvePayload!: (value: unknown) => void
  const requests: any[] = []
  const client = {
    transcriptWindowsAvailable: true,
    request: (command: any) => {
      requests.push(command)
      if (command.type === 'readTranscriptWindow') return Promise.resolve({ type: 'transcriptWindow', window: {
        sessionId: command.request.sessionId, entries: [{ data: { kind: 'activity', activity: { id: 'a', output: null }, payloads: [{ field: 'output', revision: 3, bytes: 3, available: true }] } }],
      } })
      return new Promise((resolve) => { resolvePayload = resolve })
    },
  } as unknown as WakuClient
  const store = createTranscriptStore()
  await store.open(client, 'first')
  const pending = store.moreActivity(client, 'a', 'output')
  expect(requests[1].request).toMatchObject({ sessionId: 'first', entryId: 'a', field: 'output', offset: 0, expectedRevision: 3 })
  await store.open(client, 'second')
  resolvePayload({ type: 'transcriptPayload', payload: { entryId: 'a', field: 'output', revision: 3, offset: 0, totalBytes: 3, content: 'abc', complete: true } })
  await pending
  const data = snapshot(store).data
  expect(data?.kind === 'window' && data.window.entries[0]?.data.kind === 'activity' && data.window.entries[0].data.activity.output).toBeNull()
  const next = store.moreActivity(client, 'a', 'output')
  resolvePayload({ type: 'transcriptPayload', payload: { entryId: 'a', field: 'output', revision: 3, offset: 0, totalBytes: 3, content: 'abc', complete: true } })
  await next
  const loaded = snapshot(store).data
  expect(loaded?.kind === 'window' && loaded.window.entries[0]?.data.kind === 'activity' && loaded.window.entries[0].data.activity.output).toBe('abc')
})

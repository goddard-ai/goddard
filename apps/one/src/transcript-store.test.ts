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

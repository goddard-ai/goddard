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

import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { createTranscriptStore } from './transcript-store'
import { createRecentTranscripts, recentLimit } from './recent-transcripts'

function result(sessionId: string, revision: number) {
  return {
    type: 'transcriptWindow',
    window: { sessionId, revision, entries: [{ seq: revision }], queuedMessages: [] },
  }
}

function fixture() {
  const requests: Array<{ sessionId: string; knownRevision?: number }> = []
  let revision = 0
  const client = {
    connected: true,
    transcriptWindowsAvailable: true,
    async request({ request }: { request: (typeof requests)[number] }) {
      requests.push(request)
      return result(request.sessionId, ++revision)
    },
  } as unknown as WakuClient
  return { client, requests }
}

test('recent transcript limits default to three, allow zero and cap imported counts', () => {
  expect(recentLimit(undefined)).toBe(3)
  expect(recentLimit(0)).toBe(0)
  expect(recentLimit(200)).toBe(100)
  expect(recentLimit(-1)).toBe(3)
  expect(recentLimit(1.5)).toBe(3)
})

test('the current task counts toward one shared local and remote budget with client isolation', async () => {
  const recent = createRecentTranscripts(2)
  const local = fixture()
  const remote = fixture()
  const a = createTranscriptStore()
  const b = createTranscriptStore()
  a.retain(recent)
  b.retain(recent)
  await a.open(local.client, 'same')
  a.clear()
  await b.open(remote.client, 'same')
  expect(remote.requests[0]?.knownRevision).toBeUndefined()
  b.clear()
  await a.open(local.client, 'same')
  expect(local.requests.at(-1)?.knownRevision).toBe(1)
  a.clear()
  await a.open(local.client, 'third')
  a.clear()
  await b.open(remote.client, 'same')
  expect(remote.requests.at(-1)?.knownRevision).toBeUndefined()
  b.clear()
  await a.open(local.client, 'third')
  expect(local.requests.at(-1)?.knownRevision).toBe(3)
})

test('shrinking to zero releases background pages immediately without losing an active retry', async () => {
  const recent = createRecentTranscripts()
  const store = createTranscriptStore()
  const { client, requests } = fixture()
  store.retain(recent)
  await store.open(client, 'a')
  await store.open(client, 'b')
  recent.resize(0)
  store.retain(recent)
  await store.retry(client)
  expect(requests.at(-1)?.knownRevision).toBe(2)
  store.clear()
  await store.open(client, 'b')
  expect(requests.at(-1)?.knownRevision).toBeUndefined()
  store.clear()
  recent.resize(3)
  await store.open(client, 'a')
  expect(requests.at(-1)?.knownRevision).toBeUndefined()
})

test('only changed inactive tasks refresh, and returning during refresh supersedes the old request', async () => {
  const recent = createRecentTranscripts()
  const store = createTranscriptStore()
  const { client, requests } = fixture()
  store.retain(recent)
  const task = { id: 'a', status: 'working' as const, updated_at: 12 }
  await store.open(client, task.id)
  recent.observe(client, [task])
  expect(requests).toHaveLength(1)
  store.clear()
  const first = recent.observe(client, [task])
  recent.observe(client, [task])
  await first
  expect(requests).toHaveLength(2)
  expect(requests.at(-1)?.knownRevision).toBe(1)
  recent.observe(client, [{ ...task, updated_at: 13 }])
  await store.open(client, task.id)
  expect(requests.at(-1)?.knownRevision).toBe(2)
  store.clear()
  await store.open(client, task.id)
  expect(requests.at(-1)?.knownRevision).toBe(4)
  store.clear()
  const last = recent.observe(client, [task])
  recent.resize(0)
  recent.resize(3)
  await last
  await store.open(client, task.id)
  expect(requests.at(-1)?.knownRevision).toBeUndefined()
})

test('a missing or archived task loses its cached window without affecting another host', async () => {
  const recent = createRecentTranscripts()
  const store = createTranscriptStore()
  store.retain(recent)
  const a = fixture()
  const b = fixture()
  await store.open(a.client, 'same')
  await store.open(b.client, 'same')
  store.clear()
  await recent.observe(a.client, [])
  await store.open(a.client, 'same')
  expect(a.requests.at(-1)?.knownRevision).toBeUndefined()
  await store.open(b.client, 'same')
  expect(b.requests.at(-1)?.knownRevision).toBe(1)
  store.clear()
  await recent.observe(b.client, [{ id: 'same', status: 'idle', updated_at: 12, archived_at: 13 }])
  await store.open(b.client, 'same')
  expect(b.requests.at(-1)?.knownRevision).toBeUndefined()
})

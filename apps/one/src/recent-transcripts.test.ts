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

async function runningVisit() {
  const recent = createRecentTranscripts(2, 0)
  const store = createTranscriptStore()
  store.retain(recent)
  const views: boolean[] = []
  const revisions: Array<number | undefined> = []
  let emit: (() => void) | undefined
  let close: ((state: string) => void) | undefined
  let resolveRead!: () => void
  const refreshed = new Promise<void>((resolve) => {
    resolveRead = resolve
  })
  const client = {
    connected: true,
    runtimeEventsEnabled: true,
    taskViewsAvailable: true,
    transcriptWindowsAvailable: true,
    subscribeConnectionState(fn: (state: string) => void) {
      close = fn
      fn('connected')
      return () => {
        close = undefined
      }
    },
    subscribe(_id: string, _runtime: string, fn: (event: unknown) => void) {
      emit = () => fn({ sessionId: 'a', event: { kind: 'textDelta' } })
      return () => {
        emit = undefined
      }
    },
    async request(command: any) {
      if (command.type === 'attachSession') return { type: 'sessionRuntime', runtimeId: 'runtime' }
      if (command.type === 'setTaskView') {
        views.push(command.detail)
        return { type: 'ack' }
      }
      if (command.type !== 'readTranscriptWindow') throw new Error('Unexpected command')
      revisions.push(command.request.knownRevision)
      if (revisions.length === 3) resolveRead()
      return result('a', revisions.length)
    },
  } as unknown as WakuClient
  const task = { id: 'a', status: 'working' as const, updated_at: 1 }
  await store.open(client, 'a')
  store.clear()
  await recent.observe(client, [task])
  return {
    recent,
    store,
    client,
    task,
    views,
    revisions,
    refreshed,
    emit: () => emit!(),
    disconnect: () => close!('disconnected'),
    subscribed: () => !!emit || !!close,
  }
}

test('running visits coalesce background deltas without catalog changes and stop on eviction', async () => {
  const { recent, store, client, task, views, revisions, refreshed, emit, subscribed } = await runningVisit()
  expect(views).toEqual([true])
  for (let i = 0; i < 30; i++) emit()
  await refreshed
  await new Promise((resolve) => setTimeout(resolve, 0))
  expect(revisions).toEqual([undefined, 1, 2])
  emit()
  await store.open(client, 'a')
  expect(revisions.at(-1)).toBe(3)
  expect(views).toEqual([true, false])
  expect(subscribed()).toBe(false)
  store.clear()
  await recent.observe(client, [task])
  emit()
  recent.resize(0)
  await new Promise((resolve) => setTimeout(resolve, 0))
  expect(revisions).toHaveLength(5)
  expect(views).toEqual([true, false, true, false])
  expect(subscribed()).toBe(false)
})

test('settlement releases the live view, reads the final window and cancels the queued refresh', async () => {
  const { recent, store, client, task, views, revisions, emit, subscribed } = await runningVisit()
  emit()
  await recent.observe(client, [{ ...task, status: 'idle' }])
  await new Promise((resolve) => setTimeout(resolve, 0))
  expect(subscribed()).toBe(false)
  expect(views).toEqual([true, false])
  expect(revisions).toEqual([undefined, 1, 2])
  await store.open(client, task.id)
  expect(revisions.at(-1)).toBe(3)
})

test('disconnect cancels pending updates and drops the previous connection’s cached data', async () => {
  const { store, client, task, revisions, emit, disconnect, subscribed } = await runningVisit()
  emit()
  disconnect()
  await new Promise((resolve) => setTimeout(resolve, 0))
  expect(subscribed()).toBe(false)
  expect(revisions).toEqual([undefined, 1])
  await store.open(client, task.id)
  expect(revisions.at(-1)).toBeUndefined()
})

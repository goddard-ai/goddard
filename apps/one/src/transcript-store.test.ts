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
      if (command.type === 'readTranscriptWindow')
        return {
          type: 'transcriptWindow',
          window: {
            sessionId: 'task',
            entries: [
              {
                data: {
                  kind: 'message',
                  message: { id: 'm', content: 'é' },
                  payloads: [{ field: 'content', revision: 2, bytes: 5, available: true }],
                },
              },
            ],
          },
        }
      return {
        type: 'transcriptPayload',
        payload: {
          entryId: 'm',
          field: 'content',
          revision: 2,
          offset: 2,
          totalBytes: 5,
          content: 'abc',
          complete: true,
          stale,
        },
      }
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
  expect(
    data?.kind === 'window' &&
      data.window.entries[0]?.data.kind === 'message' &&
      data.window.entries[0].data.message.content,
  ).toBe('éabc')
  expect(requests[1].request.offset).toBe(2)
})

test('loads activity output on demand and discards a late response after task switch', async () => {
  let resolvePayload!: (value: unknown) => void
  const requests: any[] = []
  const client = {
    transcriptWindowsAvailable: true,
    request: (command: any) => {
      requests.push(command)
      if (command.type === 'readTranscriptWindow')
        return Promise.resolve({
          type: 'transcriptWindow',
          window: {
            sessionId: command.request.sessionId,
            entries: [
              {
                data: {
                  kind: 'activity',
                  activity: { id: 'a', output: null },
                  payloads: [{ field: 'output', revision: 3, bytes: 3, available: true }],
                },
              },
            ],
          },
        })
      return new Promise((resolve) => {
        resolvePayload = resolve
      })
    },
  } as unknown as WakuClient
  const store = createTranscriptStore()
  await store.open(client, 'first')
  const pending = store.moreActivity(client, 'a', 'output')
  expect(requests[1].request).toMatchObject({
    sessionId: 'first',
    entryId: 'a',
    field: 'output',
    offset: 0,
    expectedRevision: 3,
  })
  await store.open(client, 'second')
  resolvePayload({
    type: 'transcriptPayload',
    payload: {
      entryId: 'a',
      field: 'output',
      revision: 3,
      offset: 0,
      totalBytes: 3,
      content: 'abc',
      complete: true,
    },
  })
  await pending
  const data = snapshot(store).data
  expect(
    data?.kind === 'window' &&
      data.window.entries[0]?.data.kind === 'activity' &&
      data.window.entries[0].data.activity.output,
  ).toBeNull()
  const next = store.moreActivity(client, 'a', 'output')
  resolvePayload({
    type: 'transcriptPayload',
    payload: {
      entryId: 'a',
      field: 'output',
      revision: 3,
      offset: 0,
      totalBytes: 3,
      content: 'abc',
      complete: true,
    },
  })
  await next
  const loaded = snapshot(store).data
  expect(
    loaded?.kind === 'window' &&
      loaded.window.entries[0]?.data.kind === 'activity' &&
      loaded.window.entries[0].data.activity.output,
  ).toBe('abc')
})

test('keeps a loaded payload when an earlier page completes concurrently', async () => {
  let resolvePage!: (value: unknown) => void
  let resolvePayload!: (value: unknown) => void
  const client = {
    transcriptWindowsAvailable: true,
    request: (command: any) => {
      if (command.type === 'readTranscriptPayload')
        return new Promise((resolve) => {
          resolvePayload = resolve
        })
      if (command.request.target.kind === 'before')
        return new Promise((resolve) => {
          resolvePage = resolve
        })
      return Promise.resolve({
        type: 'transcriptWindow',
        window: {
          sessionId: 'task',
          revision: 1,
          hasMoreBefore: true,
          previous: { seq: 10, entryId: 'a' },
          entries: [
            {
              seq: 10,
              data: {
                kind: 'activity',
                activity: { id: 'a', output: null },
                payloads: [{ field: 'output', revision: 3, bytes: 3, available: true }],
              },
            },
          ],
        },
      })
    },
  } as unknown as WakuClient
  const store = createTranscriptStore()
  await store.open(client, 'task')
  const page = store.earlier(client)
  const payload = store.moreActivity(client, 'a', 'output')
  resolvePayload({
    type: 'transcriptPayload',
    payload: {
      entryId: 'a',
      field: 'output',
      revision: 3,
      offset: 0,
      totalBytes: 3,
      content: 'abc',
      complete: true,
    },
  })
  await payload
  resolvePage({
    type: 'transcriptWindow',
    window: {
      sessionId: 'task',
      revision: 1,
      hasMoreBefore: false,
      previous: null,
      messageBase: 0,
      entries: [{ seq: 9, data: { kind: 'message', message: { id: 'm' } } }],
    },
  })
  await page
  const data = snapshot(store).data
  expect(
    data?.kind === 'window' &&
      data.window.entries[1]?.data.kind === 'activity' &&
      data.window.entries[1].data.activity.output,
  ).toBe('abc')
})

test('applies a payload after an earlier page has been prepended', async () => {
  let resolvePage!: (value: unknown) => void
  let resolvePayload!: (value: unknown) => void
  const client = {
    transcriptWindowsAvailable: true,
    request: (command: any) => {
      if (command.type === 'readTranscriptPayload')
        return new Promise((resolve) => {
          resolvePayload = resolve
        })
      if (command.request.target.kind === 'before')
        return new Promise((resolve) => {
          resolvePage = resolve
        })
      return Promise.resolve({
        type: 'transcriptWindow',
        window: {
          sessionId: 'task',
          revision: 1,
          hasMoreBefore: true,
          previous: { seq: 10, entryId: 'a' },
          entries: [
            {
              seq: 10,
              data: {
                kind: 'activity',
                activity: { id: 'a', output: null },
                payloads: [{ field: 'output', revision: 3, bytes: 3, available: true }],
              },
            },
          ],
        },
      })
    },
  } as unknown as WakuClient
  const store = createTranscriptStore()
  await store.open(client, 'task')
  const page = store.earlier(client)
  const payload = store.moreActivity(client, 'a', 'output')
  resolvePage({
    type: 'transcriptWindow',
    window: {
      sessionId: 'task',
      revision: 1,
      hasMoreBefore: false,
      previous: null,
      messageBase: 0,
      entries: [{ seq: 9, data: { kind: 'message', message: { id: 'm' } } }],
    },
  })
  await page
  resolvePayload({
    type: 'transcriptPayload',
    payload: {
      entryId: 'a',
      field: 'output',
      revision: 3,
      offset: 0,
      totalBytes: 3,
      content: 'abc',
      complete: true,
    },
  })
  await payload
  const data = snapshot(store).data
  expect(
    data?.kind === 'window' &&
      data.window.entries[1]?.data.kind === 'activity' &&
      data.window.entries[1].data.activity.output,
  ).toBe('abc')
})

test('restores cached pages while validating the revision and isolates clients', async () => {
  let resolveRefresh!: (value: unknown) => void
  const commands: any[] = []
  const client = {
    transcriptWindowsAvailable: true,
    request: (command: any) => {
      commands.push(command)
      if (commands.length === 1)
        return Promise.resolve({
          type: 'transcriptWindow',
          window: {
            sessionId: 'task',
            revision: 3,
            entries: [{ seq: 1 }],
            queuedMessages: [],
            hasMoreBefore: false,
          },
        })
      return new Promise((resolve) => {
        resolveRefresh = resolve
      })
    },
  } as unknown as WakuClient
  const store = createTranscriptStore()
  await store.open(client, 'task')
  store.clear()
  const reopening = store.open(client, 'task')
  expect(snapshot(store).loading).toBe(true)
  const cached = snapshot(store).data
  expect(cached?.kind === 'window' && cached.window.entries.length).toBe(1)
  expect(commands[1].request.knownRevision).toBe(3)
  resolveRefresh({
    type: 'transcriptWindow',
    window: { sessionId: 'task', revision: 3, unchanged: true, entries: [], queuedMessages: [] },
  })
  await reopening
  const restored = snapshot(store).data
  expect(restored?.kind === 'window' && restored.window.entries.length).toBe(1)
  store.clear()
  const anotherClient = {
    transcriptWindowsAvailable: true,
    request: () => new Promise(() => {}),
  } as unknown as WakuClient
  void store.open(anotherClient, 'task')
  expect(snapshot(store).data).toBeNull()
  store.clear()
})

test('retries a failed task load and preserves a current window on unchanged retry', async () => {
  let calls = 0
  const client = {
    transcriptWindowsAvailable: true,
    request: async (command: any) => {
      calls++
      if (calls === 1) throw new Error('temporary failure')
      if (calls === 2)
        return {
          type: 'transcriptWindow',
          window: {
            sessionId: 'task',
            revision: 4,
            entries: [{ seq: 1 }],
            queuedMessages: [],
            hasMoreBefore: false,
          },
        }
      expect(command.request.knownRevision).toBe(4)
      return {
        type: 'transcriptWindow',
        window: {
          sessionId: 'task',
          revision: 4,
          unchanged: true,
          entries: [],
          queuedMessages: [],
        },
      }
    },
  } as unknown as WakuClient
  const store = createTranscriptStore()
  await store.open(client, 'task')
  expect(snapshot(store).error).toBe('temporary failure')
  await store.retry(client)
  expect(snapshot(store).error).toBeNull()
  await store.retry(client)
  const data = snapshot(store).data
  expect(data?.kind === 'window' && data.window.entries.length).toBe(1)
})

test('restore falls back only for a confirmed missing entry and never overrides a newer search', async () => {
  const pending: Array<(result: unknown) => void> = []
  const client = {
    transcriptWindowsAvailable: true,
    request: () => new Promise((resolve) => pending.push(resolve)),
  } as unknown as WakuClient
  const store = createTranscriptStore()
  const missing = {
    type: 'transcriptWindow',
    window: { sessionId: 'task', entries: [], invalidCursor: true },
  }
  let resets = 0
  const reset = () => {
    resets++
  }
  const restore = store.open(client, 'task', 'old', reset)
  pending.shift()!({ ...missing, window: { ...missing.window, sessionId: 'other' } })
  await restore
  expect(resets).toBe(0)
  expect(store.error).toBeTruthy()
  const retry = store.retry(client)
  pending.shift()!(missing)
  await retry
  expect(resets).toBe(1)
  expect(store.targetMessage).toBeNull()
  expect(store.error).toBeNull()
  const late = store.open(client, 'task', 'old', reset)
  const search = store.open(client, 'task', 'requested')
  pending.shift()!(missing)
  pending.shift()!(missing)
  await Promise.all([late, search])
  expect(resets).toBe(1)
  expect(store.targetMessage).toBe('requested')
  expect(store.error).toContain('no longer available')
})

test('parked transcripts only fetch around entries that are outside the latest window', async () => {
  const reads: string[] = []
  const client = {
    transcriptWindowsAvailable: true,
    request: async (command: { request: { target: { kind: string; entryId?: string } } }) => {
      const { target } = command.request
      reads.push(target.kind)
      return {
        type: 'transcriptWindow',
        window: {
          sessionId: 'task',
          hasMoreBefore: true,
          entries: [{ data: { kind: 'message', message: { id: target.entryId ?? 'recent' } } }],
        },
      }
    },
  } as unknown as WakuClient
  const store = createTranscriptStore()
  const open = (entryId: string) => store.openParked(client, 'task',
    { kind: 'row', key: '', entryId, viewOffset: -12 },
    (id) => reads.push(`land:${id}`), () => reads.push('missing'),
  )
  await open('recent')
  expect(reads).toEqual(['latest'])
  expect(store.targetMessage).toBeNull()
  await open('older')
  expect(reads).toEqual(['latest', 'latest', 'land:older', 'around'])
  expect(store.targetMessage).toBe('older')
})

test('clearing a parked visit before its latest response prevents an older-window fetch', async () => {
  let complete!: (response: unknown) => void
  let reads = 0
  const client = {
    transcriptWindowsAvailable: true,
    request: () => {
      reads++
      return new Promise((resolve) => { complete = resolve })
    },
  } as unknown as WakuClient
  const store = createTranscriptStore()
  const opening = store.openParked(client, 'task', { kind: 'row', key: 'message-old', viewOffset: 0 },
    () => { throw new Error('Stale parked visit was applied.') }, () => {},
  )
  store.clear()
  complete({ type: 'transcriptWindow', window: {
    sessionId: 'task', hasMoreBefore: true,
    entries: [{ data: { kind: 'message', message: { id: 'recent' } } }],
  } })
  await opening
  expect(reads).toBe(1)
  expect(store.taskId).toBeNull()
})

test('search extends UTF-8 previews through the selected occurrence and leaves the rest for paging', async () => {
  const store = createTranscriptStore()
  const reads: number[] = []
  const client = {
    transcriptWindowsAvailable: true,
    request: async ({ type, request }: any) => {
      if (type === 'readTranscriptWindow')
        return {
          type: 'transcriptWindow',
          window: {
            sessionId: 'task',
            entries: [
              {
                data: {
                  kind: 'message',
                  message: { id: 'm', content: 'é' },
                  payloads: [{ field: 'content', revision: 2, bytes: 11, available: true }],
                },
              },
            ],
          },
        }
      reads.push(request.offset)
      return {
        type: 'transcriptPayload',
        payload: {
          entryId: 'm',
          field: 'content',
          revision: 2,
          totalBytes: 11,
          offset: request.offset,
          complete: request.offset === 7,
          content: request.offset === 2 ? 'a' : request.offset === 3 ? '😀' : 'tail',
        },
      }
    },
  } as unknown as WakuClient
  await store.open(client, 'task', { entryId: 'm', field: 'content', offset: 3, len: 4 })
  const data = store.data
  if (data?.kind !== 'window') throw new Error('Missing result window')
  const entry = data.window.entries[0]!.data
  if (entry.kind !== 'message') throw new Error('Missing message')
  expect(entry.message.content).toBe('éa😀')
  expect(reads).toEqual([2, 3])
  await store.moreMessage(client, 'm')
  expect(entry.message.content).toBe('éa😀tail')
  expect(reads).toEqual([2, 3, 7])
})

test('search stops reading a superseded activity and retries stale output at the same match', async () => {
  const store = createTranscriptStore()
  let reads = 0
  let release!: () => void
  const started = Promise.withResolvers<void>()
  const client = {
    transcriptWindowsAvailable: true,
    request: async ({ type, request }: any) => {
      if (type === 'readTranscriptWindow')
        return {
          type: 'transcriptWindow',
          window: {
            sessionId: request.sessionId,
            entries: [
              {
                data: {
                  kind: 'activity',
                  activity: { id: 'a', output: null },
                  payloads: [{ field: 'output', revision: 2, bytes: 6, available: true }],
                },
              },
            ],
          },
        }
      const call = ++reads
      if (call === 1) {
        started.resolve()
        await new Promise<void>((resolve) => {
          release = resolve
        })
      }
      return {
        type: 'transcriptPayload',
        payload: {
          entryId: 'a',
          field: 'output',
          revision: 2,
          totalBytes: 6,
          offset: request.offset,
          complete: request.offset === 3,
          stale: call === 2,
          content: request.offset === 0 ? 'abc' : 'def',
        },
      }
    },
  } as unknown as WakuClient
  const match = { entryId: 'a', field: 'output', offset: 4, len: 2 } as const
  const pending = store.open(client, 'task', match)
  await started.promise
  await store.open(client, 'other')
  release()
  await pending
  expect(reads).toBe(1)
  expect(store.taskId).toBe('other')
  await store.open(client, 'task', match)
  expect(store.error).toContain('activity changed')
  await store.retry(client)
  const data = store.data
  const entry = data?.kind === 'window' && data.window.entries[0]?.data
  expect(entry && entry.kind === 'activity' && entry.activity.output).toBe('abcdef')
  expect(store.error).toBeNull()
})

test('a display match extends only the visible payload, never the raw prompt', async () => {
  const client = {
    transcriptWindowsAvailable: true,
    request: async (command: any) => {
      if (command.type === 'readTranscriptWindow') return {
        type: 'transcriptWindow',
        window: { sessionId: 'task', entries: [{ data: {
          kind: 'message',
          message: { id: 'm', content: 'raw prompt', display_content: 'é' },
          payloads: [{ field: 'displayContent', revision: 2, bytes: 5, available: true }],
        } }] },
      }
      expect(command.request).toMatchObject({ field: 'displayContent', offset: 2 })
      return { type: 'transcriptPayload', payload: {
        entryId: 'm', field: 'displayContent', revision: 2, offset: 2,
        totalBytes: 5, content: 'hit', complete: true,
      } }
    },
  } as unknown as WakuClient
  const store = createTranscriptStore()
  await store.open(client, 'task', { entryId: 'm', field: 'displayContent', offset: 2, len: 3 })
  const data = snapshot(store).data
  expect(store.error).toBeNull()
  expect(data?.kind === 'window' && data.window.entries[0]?.data).toMatchObject({
    message: { content: 'raw prompt', display_content: 'éhit' },
  })
})

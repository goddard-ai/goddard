import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { readEarlierTranscript, readSavedTranscript } from './transcript-data'
import type { TranscriptWindow } from '@waku/client'

test('uses bounded history when supported and rejects a response for another task', async () => {
  const commands: unknown[] = []
  const client = {
    transcriptWindowsAvailable: true,
    request: async (command: unknown) => {
      commands.push(command)
      return { type: 'transcriptWindow', window: { sessionId: 'other' } }
    },
  } as unknown as WakuClient
  await expect(readSavedTranscript(client, 'task')).rejects.toThrow('invalid transcript window')
  expect(commands).toEqual([{
    type: 'readTranscriptWindow',
    request: { sessionId: 'task', target: { kind: 'latest' }, maxEntries: 64, maxBytes: 262144 },
  }])
})

test('prepends a page and refuses a stale cursor or changed revision', async () => {
  const current = {
    sessionId: 'task', revision: 4, entries: [{ seq: 10 }],
    previous: { seq: 10, entryId: 'ten' }, hasMoreBefore: true, messageBase: 5,
  } as TranscriptWindow
  let page = {
    sessionId: 'task', revision: 4, entries: [{ seq: 9 }],
    previous: null, hasMoreBefore: false, messageBase: 4,
  }
  const client = { request: async () => ({ type: 'transcriptWindow', window: page }) } as unknown as WakuClient
  const merged = await readEarlierTranscript(client, current)
  expect(merged.entries.map((entry) => entry.seq)).toEqual([9, 10])
  expect(merged.messageBase).toBe(4)
  page = { ...page, revision: 5 }
  await expect(readEarlierTranscript(client, current)).rejects.toThrow('transcript changed')
})

test('hydrates saved history on an older daemon and rejects a missing task', async () => {
  const commands: unknown[] = []
  const client = {
    transcriptWindowsAvailable: false,
    request: async (command: unknown) => {
      commands.push(command)
      return { type: 'session', session: null }
    },
  } as unknown as WakuClient
  await expect(readSavedTranscript(client, 'task')).rejects.toThrow('could not load')
  expect(commands).toEqual([{ type: 'hydrateSession', sessionId: 'task' }])
})

test('does not mistake a byte-limited empty window for complete history', async () => {
  const current = {
    sessionId: 'task', revision: 4, entries: [{ seq: 10 }],
    previous: { seq: 10, entryId: 'ten' }, hasMoreBefore: true,
  } as TranscriptWindow
  const client = {
    transcriptWindowsAvailable: true,
    request: async () => ({ type: 'transcriptWindow', window: {
      sessionId: 'task', revision: 4, entryCount: 11, entries: [], hasMoreBefore: false,
    } }),
  } as unknown as WakuClient
  await expect(readSavedTranscript(client, 'task')).rejects.toThrow('history size limit')
  await expect(readEarlierTranscript(client, current)).rejects.toThrow('history size limit')
})

test('retries an empty bounded page once at the daemon limit', async () => {
  const sizes: number[] = []
  const current = {
    sessionId: 'task', revision: 4, entries: [{ seq: 10 }],
    previous: { seq: 10, entryId: 'ten' }, hasMoreBefore: true,
  } as TranscriptWindow
  const client = {
    transcriptWindowsAvailable: true,
    request: async (command: any) => {
      sizes.push(command.request.maxBytes)
      const before = command.request.target.kind === 'before'
      return { type: 'transcriptWindow', window: {
        sessionId: 'task', revision: 4, entryCount: 11,
        entries: command.request.maxBytes === 256 * 1024 ? [] : [{ seq: before ? 9 : 10 }],
        hasMoreBefore: false, previous: null,
      } }
    },
  } as unknown as WakuClient
  const latest = await readSavedTranscript(client, 'task')
  expect(latest.kind === 'window' && latest.window.entries[0]?.seq).toBe(10)
  const earlier = await readEarlierTranscript(client, current)
  expect(earlier.entries.map((entry) => entry.seq)).toEqual([9, 10])
  expect(sizes).toEqual([256 * 1024, 512 * 1024, 256 * 1024, 512 * 1024])
})

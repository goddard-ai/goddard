import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { readSavedTranscript } from './transcript-data'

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

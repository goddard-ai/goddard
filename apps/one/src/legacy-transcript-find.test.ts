import { expect, test } from 'bun:test'
import type { AgentSession } from '@waku/client'
import { findLegacyTranscript } from './legacy-transcript-find'

function session(): AgentSession {
  return {
    messages: [
      { id: 'first', content: 'Find FIND', hidden: false },
      { id: 'hidden', content: 'find', hidden: true },
      { id: 'last', content: 'find again' },
    ],
    transcript_blocks: [
      {
        after_message: 1,
        content: {
          kind: 'activities',
          data: [{ id: 'tool', output: `${'x'.repeat(64 * 1024 - 2)}find and FIND` }],
        },
      },
    ],
  } as unknown as AgentSession
}

test('legacy search follows transcript order, including tool output across chunks', async () => {
  const result = await findLegacyTranscript(session(), 'FiNd', () => true)
  expect(result).toEqual({
    matches: [
      { entryId: 'first' },
      { entryId: 'first' },
      { entryId: 'tool' },
      { entryId: 'tool' },
      { entryId: 'last' },
    ],
    complete: true,
  })
})

test('legacy search cancels and reports capped results accurately', async () => {
  const long = session()
  long.messages[0]!.content = 'x'.repeat(600 * 1024)
  let active = false
  expect(await findLegacyTranscript(long, 'find', () => active)).toBeNull()
  active = true
  long.messages[0]!.content = 'find '.repeat(501)
  const result = await findLegacyTranscript(long, 'find', () => active)
  expect(result?.matches).toHaveLength(500)
  expect(result?.complete).toBe(false)
})

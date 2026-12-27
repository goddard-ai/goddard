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
  expect(result?.matches.map(({ entryId }) => entryId)).toEqual([
    'first',
    'first',
    'tool',
    'tool',
    'last',
  ])
  expect(result?.matches.map(({ offset }) => offset)).toEqual([0, 5, 65534, 65543, 0])
  expect(result?.complete).toBe(true)
})

test('legacy search cancels and reports capped results accurately', async () => {
  const long = session()
  long.messages[0]!.content = 'x'.repeat(600 * 1024)
  let active = false
  expect(await findLegacyTranscript(long, 'find', () => active)).toBeNull()
  active = true
  long.messages[0]!.content = 'find '.repeat(20_001)
  const result = await findLegacyTranscript(long, 'find', () => active)
  expect(result?.matches).toHaveLength(20_000)
  expect(result?.complete).toBe(false)
})

test('legacy byte offsets remain correct when a chunk boundary splits an emoji', async () => {
  const current = session()
  current.messages[0]!.content = `${'x'.repeat(65535)}🌱find`
  const result = await findLegacyTranscript(current, 'find', () => true)
  expect(result?.matches.find((match) => match.entryId === 'first')?.offset).toBe(65539)
})

test('legacy search uses display text in place of the raw message', async () => {
  const current = session()
  current.messages[0]!.display_content = 'é shown'
  const shown = await findLegacyTranscript(current, 'shown', () => true)
  expect(shown?.matches[0]).toMatchObject({ entryId: 'first', field: 'displayContent', offset: 3 })
  const raw = await findLegacyTranscript(current, 'find', () => true)
  expect(raw?.matches.some((match) => match.entryId === 'first')).toBe(false)
})

import { expect, test } from 'bun:test'
import type { LiveTranscript } from './live-transcript'
import { findLiveTranscript, mergeLiveTranscriptMatches } from './live-transcript-find'

function liveFixture(): LiveTranscript {
  return {
    session: {
      id: 'task',
      turns: [{ id: 'turn', turn_count: 1 }],
      messages: [
        { id: 'old', role: 'user', content: 'saved find', streaming: false },
        {
          id: 'reply',
          turn_id: 'turn',
          role: 'assistant',
          content: 'α FIND fresh find',
          streaming: true,
        },
        { id: 'new', turn_id: 'turn', role: 'assistant', content: 'new FIND', streaming: false },
        { id: 'hidden', turn_id: 'turn', role: 'user', content: 'find', hidden: true },
      ],
      transcript_blocks: [
        {
          after_message: 1,
          turn_id: 'turn',
          content: {
            kind: 'activities',
            data: [{ id: 'tool', output: 'tool find', complete: false }],
          },
        },
      ],
    },
    window: { entries: [] },
    entrySequences: new Map([
      ['old', 10],
      ['tool', 11],
      ['reply', 12],
    ]),
    payloads: new Map(),
  } as unknown as LiveTranscript
}

test('live search finds current messages and tool output in order with UTF-8 offsets', async () => {
  const live = liveFixture()
  const found = await findLiveTranscript(live, 'find', () => true)
  expect(found?.matches.map(({ entryId, offset }) => [entryId, offset])).toEqual([
    ['tool', 5],
    ['reply', 3],
    ['reply', 14],
    ['new', 4],
  ])
  expect(found?.matches[0]?.live).toEqual({ rowKey: 'live-block-0', activityId: 'tool' })
  const merged = mergeLiveTranscriptMatches(
    [
      { entryId: 'old', field: 'content', seq: 10, offset: 6, len: 4 },
      { entryId: 'reply', field: 'content', seq: 12, offset: 3, len: 4 },
    ],
    found,
  )
  expect(merged.map(({ entryId, offset }) => [entryId, offset])).toEqual([
    ['old', 6],
    ['tool', 5],
    ['reply', 3],
    ['reply', 14],
    ['new', 4],
  ])
  expect(merged[2]?.live).toBeDefined()
})

test('partial live payload replaces only its known prefix and leaves saved suffix matches', async () => {
  const live = liveFixture()
  live.session.messages[1]!.content = 'find'
  live.payloads.set('reply', [{ field: 'content', bytes: 30, revision: 1, available: true }])
  const found = await findLiveTranscript(live, 'find', () => true)
  const merged = mergeLiveTranscriptMatches(
    [
      { entryId: 'reply', field: 'content', seq: 12, offset: 0, len: 4 },
      { entryId: 'reply', field: 'content', seq: 12, offset: 18, len: 4 },
    ],
    found,
  )
  expect(merged.filter((match) => match.entryId === 'reply').map((match) => match.offset)).toEqual([
    0, 18,
  ])
})

test('a complete live field removes stale saved matches instead of duplicating them', async () => {
  const live = liveFixture()
  live.session.messages[1]!.content = 'no longer here'
  const found = await findLiveTranscript(live, 'find', () => true)
  const merged = mergeLiveTranscriptMatches(
    [{ entryId: 'reply', field: 'content', seq: 12, offset: 3, len: 4 }],
    found,
  )
  expect(merged.some((match) => match.entryId === 'reply')).toBe(false)
})

test('chunk boundaries preserve Unicode byte offsets and cancelled scans return nothing', async () => {
  const live = liveFixture()
  live.session.messages[1]!.content = `${'x'.repeat(65535)}🌱FiNd`
  const found = await findLiveTranscript(live, 'find', () => true)
  expect(found?.matches.find((match) => match.entryId === 'reply')?.offset).toBe(65539)
  expect(await findLiveTranscript(live, 'find', () => false)).toBeNull()
  live.session.messages[1]!.content = `${'x'.repeat(600 * 1024)}find`
  let active = true
  const pending = findLiveTranscript(live, 'find', () => active)
  active = false
  expect(await pending).toBeNull()
})

test('dense live replies support the desktop limit and yield before exhausting it', async () => {
  const live = liveFixture()
  live.session.messages[1]!.content = 'z'.repeat(20_001)
  const result = await findLiveTranscript(live, 'z', () => true)
  expect(result?.matches).toHaveLength(20_000)
  expect(result?.matches.at(-1)?.offset).toBe(19_999)
  expect(result?.complete).toBe(false)
  let active = true
  queueMicrotask(() => { active = false })
  expect(await findLiveTranscript(live, 'z', () => active)).toBeNull()
})

test('a live display override supersedes both raw content and raw matches', async () => {
  const live = liveFixture()
  live.session.messages[1]!.display_content = '🎯shown'
  const found = await findLiveTranscript(live, 'shown', () => true)
  const merged = mergeLiveTranscriptMatches(
    [{ entryId: 'reply', field: 'content', seq: 12, offset: 3, len: 5 }], found,
  )
  expect(merged).toHaveLength(1)
  expect(merged[0]).toMatchObject({ entryId: 'reply', field: 'displayContent', offset: 4 })
})

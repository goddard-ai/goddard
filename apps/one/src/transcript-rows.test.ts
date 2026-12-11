import { expect, test } from 'bun:test'
import type { SavedTranscript } from './transcript-data'
import { transcriptRows } from './transcript-rows'

test('preserves legacy activity anchors and hides internal prompts', () => {
  const data = {
    kind: 'legacy',
    session: {
      messages: [{ id: 'a' }, { id: 'hidden', hidden: true }, { id: 'b' }],
      transcript_blocks: [
        { after_message: 1, content: { kind: 'activities', data: [{ id: 'tool' }] } },
      ],
    },
  } as unknown as SavedTranscript
  expect(transcriptRows(data).map((row) => row.key)).toEqual(['message-a', 'block-0', 'message-b'])
})

test('groups windowed activities by block and keeps their identity across page boundaries', () => {
  const entry = (id: string, blockIndex: number) => ({
    blockIndex,
    data: { kind: 'activity', activity: { id }, payloads: [] },
  })
  const make = (entries: unknown[]) =>
    ({ kind: 'window', window: { entries } }) as unknown as SavedTranscript
  const tail = transcriptRows(make([entry('b', 4)]))
  const merged = transcriptRows(make([entry('a', 4), entry('b', 4), entry('c', 5)]))
  expect(tail[0]?.key).toBe('block-4')
  expect(merged.map((row) => row.key)).toEqual(['block-4', 'block-5'])
  expect(
    merged[0]?.kind === 'activity-group' && merged[0].items.map((item) => item.activity.id),
  ).toEqual(['a', 'b'])
})

test('marks a bounded message as partial', () => {
  const data = {
    kind: 'window',
    window: {
      entries: [
        {
          data: {
            kind: 'message',
            message: { id: 'a', content: '1234567890' },
            payloads: [{ field: 'content', bytes: 20 }],
          },
        },
      ],
    },
  } as unknown as SavedTranscript
  expect(transcriptRows(data)[0]).toMatchObject({ kind: 'message', partial: true })
})

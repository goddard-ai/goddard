import { expect, test } from 'bun:test'
import type { SavedTranscript } from './transcript-data'
import { transcriptRows } from './transcript-rows'

test('preserves legacy activity anchors and hides internal prompts', () => {
  const data = { kind: 'legacy', session: {
    messages: [{ id: 'a' }, { id: 'hidden', hidden: true }, { id: 'b' }],
    transcript_blocks: [{ after_message: 1, content: { kind: 'activities', data: [{ id: 'tool' }] } }],
  } } as unknown as SavedTranscript
  expect(transcriptRows(data).map((row) => row.key)).toEqual(['message-a', 'activity-tool', 'message-b'])
})

test('marks a bounded message as partial', () => {
  const data = { kind: 'window', window: { entries: [{ data: {
    kind: 'message', message: { id: 'a', content: '1234567890' }, payloads: [{ field: 'content', bytes: 20 }],
  } }] } } as unknown as SavedTranscript
  expect(transcriptRows(data)[0]).toMatchObject({ kind: 'message', partial: true })
})

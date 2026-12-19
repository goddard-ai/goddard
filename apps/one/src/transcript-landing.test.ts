import { expect, test } from 'bun:test'
import type { SavedTranscript } from './transcript-data'
import { transcriptLanding } from './transcript-landing'

test('search reveals the containing activity block in windowed and legacy transcripts', () => {
  const windowed = {
    kind: 'window',
    window: {
      entries: [
        { blockIndex: 0, data: { kind: 'activity', activity: { id: 'tool' } } },
        { data: { kind: 'activity', activity: { id: 'single' } } },
        { data: { kind: 'message', message: { id: 'reply' } } },
      ],
    },
  } as unknown as SavedTranscript
  const legacy = {
    kind: 'legacy',
    session: {
      transcript_blocks: [
        { content: { kind: 'message' } },
        { content: { kind: 'activities', data: [{ id: 'tool' }] } },
      ],
    },
  } as unknown as SavedTranscript
  expect(transcriptLanding(windowed, 'tool')).toEqual({
    landingRowKey: 'block-0',
    landingActivityId: 'tool',
  })
  expect(transcriptLanding(legacy, 'tool').landingRowKey).toBe('block-1')
  expect(transcriptLanding(windowed, 'single').landingRowKey).toBe('activity-single')
  for (const data of [legacy, windowed]) {
    expect(transcriptLanding(data, 'reply').landingRowKey).toBe('message-reply')
    expect(transcriptLanding(data).landingRowKey).toBeUndefined()
  }
})

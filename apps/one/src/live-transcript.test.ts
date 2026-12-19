import { expect, test } from 'bun:test'
import type { AgentSession, SequencedEvent, TranscriptWindow } from '@waku/client'
import { applyLiveTranscriptEvent, type LiveTranscript } from './live-transcript'

test('does not append live text to a truncated prior assistant message after an activity', () => {
  const session = {
    id: 'task',
    status: 'working',
    provider: 'codex',
    messages: [
      { id: 'reply', turn_id: 'turn', role: 'assistant', content: 'partial', streaming: false },
    ],
    turns: [{ id: 'turn', status: 'running' }],
    transcript_blocks: [
      { after_message: 1, turn_id: 'turn', content: { kind: 'activities', data: [] } },
    ],
  } as unknown as AgentSession
  const live: LiveTranscript = {
    session,
    window: {} as TranscriptWindow,
    entrySequences: new Map(),
    payloads: new Map([['reply', [{ field: 'content', bytes: 20, revision: 1, available: true }]]]),
  }
  const event = {
    sessionId: 'task',
    runtimeId: 'runtime',
    epoch: 'epoch',
    sequence: 1,
    event: { kind: 'textDelta', payload: ' continues' },
  } as SequencedEvent
  expect(() => applyLiveTranscriptEvent(live, event)).toThrow('Load the complete streaming message')
  const fresh = {
    ...event,
    event: { kind: 'textDelta', payload: 'Another sentence' },
  } as SequencedEvent
  expect(applyLiveTranscriptEvent(live, fresh).transcript.session.messages.at(-1)?.content).toBe(
    'Another sentence',
  )
  live.payloads.get('reply')![0]!.bytes = 7
  expect(applyLiveTranscriptEvent(live, event).transcript.session.messages[0]?.content).toBe(
    'partial continues',
  )
})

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

test('sandbox launch progress clears on readiness and cannot leak into another runtime', () => {
  const session = {
    id: 'task',
    provider: 'codex',
    status: 'connecting',
    turns: [],
    messages: [],
    transcript_blocks: [],
  } as unknown as AgentSession
  let live: LiveTranscript = {
    session,
    window: {} as TranscriptWindow,
    entrySequences: new Map(),
    payloads: new Map(),
  }
  let sequence = 0
  function apply(payload: unknown, kind = 'sandboxSetup', epoch = 'original') {
    live = applyLiveTranscriptEvent(live, {
      sessionId: 'task',
      runtimeId: 'runtime',
      epoch,
      sequence: ++sequence,
      event: { kind, payload },
    } as SequencedEvent).transcript
    return live.sandboxSetup
  }
  expect(apply({ state: 'downloadingImage' })).toBe(
    'Setting up the sandbox — downloading the VM image',
  )
  expect(apply({ state: 'buildingToolchain', toolchain: 'node@lts' })).toBe(
    'Setting up the sandbox — installing node@lts',
  )
  expect(apply({ state: 'bootingVm' })).toBe('Setting up the sandbox — booting the VM')
  expect(apply({ state: 'needsAuth' })).toBe('Sign in to Codex in the sandbox')
  expect(apply(null, 'connected')).toBe('Sign in to Codex in the sandbox')
  expect(apply({ state: 'ready' })).toBeUndefined()
  apply({ state: 'bootingVm' })
  expect(apply(null, 'connected', 'replacement')).toBeUndefined()
})

import { expect, test } from 'bun:test'
import type { AgentTurn } from '@waku/client'
import { foldLabel, turnFolds, visibleTranscript } from './transcript-folds'
import { transcriptRows } from './transcript-rows'
import { assistantCopies } from './message-copy'
import type { SavedTranscript } from './transcript-data'

const settled = {
  id: 't',
  status: 'completed',
  started_at: 1,
  provider_started_at: 11,
  completed_at: 81,
} as AgentTurn
const message = (id: string, role = 'assistant') => ({
  turnId: 't',
  data: { kind: 'message', message: { role, id, turn_id: 't', content: id }, payloads: [] },
})
const activity = (id: string, blockIndex: number, tool_name?: string) => ({
  turnId: 't',
  blockIndex,
  data: { kind: 'activity', activity: { id, tool_name }, payloads: [] },
})
const windowData = (entries: unknown[]) =>
  ({ kind: 'window', window: { entries, turns: [settled] } }) as unknown as SavedTranscript
const rows = transcriptRows(
  windowData([
    message('prompt', 'user'),
    message('progress'),
    activity('check', 3),
    message('steer', 'user'),
    message('note', 'system'),
    activity('test', 4),
    message('first'),
    message('second'),
  ]),
)

test('folds interim assistant work in place without swallowing steers, notices or answer parts', () => {
  const folds = turnFolds(rows, [settled])
  expect(visibleTranscript(rows, folds, new Set()).map((row) => row.key)).toEqual([
    'message-prompt',
    'fold-t',
    'message-steer',
    'message-note',
    'message-first',
    'message-second',
  ])
  expect(folds.owners.get('block-4')).toBe('t')
  expect(folds.owners.get('message-progress')).toBe('t')
  expect(folds.anchors.get('message-progress')?.entryId).toBe('progress')
  const restored = visibleTranscript(rows, folds, new Set(['t']))
  expect(restored.filter((row) => row.kind !== 'turn-fold')).toEqual(rows)
  expect(restored[1]?.key).toBe('fold-t')
})

test('ongoing and partial turns remain visible until the answer boundary is known', () => {
  expect(turnFolds(rows, [{ ...settled, status: 'running' }]).anchors.size).toBe(0)
  expect(turnFolds(rows, [settled], 't').anchors.size).toBe(0)
  expect(turnFolds(rows.slice(-2), [settled]).anchors.size).toBe(0)
  expect(turnFolds(rows, []).anchors.size).toBe(0)
})

test('a turn with no answer still has a disclosure, preserving memory and summon cards', () => {
  const work = transcriptRows(
    windowData([
      activity('memory', 1, 'memory_record'),
      activity('tool', 2),
      activity('employee', 3, 'boss_summon'),
    ]),
  )
  const folds = turnFolds(work, [settled])
  expect(visibleTranscript(work, folds, new Set()).map((row) => row.key)).toEqual([
    'block-1',
    'fold-t',
    'block-3',
  ])
  expect(folds.anchors.get('block-2')?.entryId).toBe('tool')
})

test('provider compaction never splits an answer or joins an ordinary activity summary', () => {
  const compact = activity('compact', 1)
  Object.assign(compact.data.activity, { title_i18n: { key: 'activity.compacted' } })
  const data = windowData([message('first'), compact, message('second')])
  expect(transcriptRows(data).map((row) => row.key)).toEqual(['message-first', 'message-second'])
  expect(assistantCopies(data).get('second')).toBe('first\n\nsecond')
  const mixed = transcriptRows(windowData([compact, activity('check', 1)]))
  expect(mixed[0]?.kind === 'activity-group' && mixed[0].items.map((i) => i.activity.id)).toEqual([
    'check',
  ])
})

test('legacy reasoning and tools share one disclosure before the answer', () => {
  const data = {
    kind: 'legacy',
    session: {
      messages: [message('reply').data.message],
      turns: [settled],
      transcript_blocks: [
        {
          after_message: 0,
          turn_id: 't',
          content: { kind: 'reasoning', data: { content: 'thinking' } },
        },
        { after_message: 0, turn_id: 't', content: { kind: 'activities', data: [{ id: 'tool' }] } },
      ],
    },
  } as unknown as SavedTranscript
  const legacy = transcriptRows(data)
  expect(
    visibleTranscript(legacy, turnFolds(legacy, [settled]), new Set()).map((row) => row.key),
  ).toEqual(['fold-t', 'message-reply'])
})

test('divider timing starts at provider execution and attributes interruptions', () => {
  expect(foldLabel(settled)).toBe('Worked for 1 minute 10 seconds')
  const interrupted = { ...settled, status: 'interrupted', completed_at: 9 } as AgentTurn
  expect(foldLabel(interrupted)).toBe('You stopped after 1 second')
  expect(foldLabel({ ...interrupted, interruption: 'you' })).toBe('You stopped after 1 second')
  expect(foldLabel({ ...interrupted, interruption: 'daemon' })).toBe('Interrupted after 1 second')
  expect(foldLabel({ ...interrupted, interruption: 'provider' })).toBe('Interrupted after 1 second')
})

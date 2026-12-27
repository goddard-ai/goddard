import { expect, test } from 'bun:test'
import type { AgentTurn, Message, QueuedMessage } from '@waku/client'
import type { DisplayRow } from './transcript-folds'
import { transcriptTail, workingLabel, workingRow } from './transcript-tail'

const turn = {
  id: 't',
  status: 'running',
  started_at: 10,
  provider_turn_started: false,
} as AgentTurn
const started = { ...turn, provider_turn_started: true, provider_started_at: 100 }
const active = workingRow('task', 'working', started)!
const message = (id: string): DisplayRow => ({
  kind: 'message',
  key: 'message-' + id,
  message: { id, role: 'user', content: id } as Message,
  partial: false,
})
const queue = (id: string) => ({ id, content: id }) as QueuedMessage

test('connection and submission alone never advance the provider clock', () => {
  for (const status of ['connecting', 'working', 'waiting'] as const) {
    expect(workingLabel(workingRow('task', status, turn)!, 200)).toBe('Sending prompt…')
  }
  expect(workingLabel(active, 80)).toBe('Working for 0s')
  expect(workingLabel(active, 161)).toBe('Working for 1m 1s')
  expect(workingLabel(active, 3762)).toBe('Working for 1h 1m')
  expect(
    workingLabel(workingRow('task', 'waiting', { ...turn, provider_turn_started: true })!, 65),
  ).toBe('Working for 55s')
  expect(workingLabel(workingRow('task', 'background', started)!, 200)).toBe(
    'Waiting for background tasks',
  )
})

test('a working row requires both a busy session and a running turn', () => {
  expect(workingRow('task', 'failed', started)).toBeNull()
  expect(workingRow('task', 'idle', started)).toBeNull()
  expect(workingRow('task', 'working')).toBeNull()
  expect(workingRow('task', 'working', { ...started, status: 'completed' })).toBeNull()
  expect(workingRow('task', 'waiting', { ...started, status: 'interrupted' })).toBeNull()
})

test('parked steer previews trail work, preserve order, and reuse accepted rows', () => {
  const rows = [message('prompt'), message('first'), message('answer'), message('second')]
  const queued = [queue('first'), queue('second'), queue('ordinary')]
  const previews = [
    queue('first'),
    queue('second'),
    queue('optimistic'),
    queue('optimistic'),
    { ...queue('hidden'), hidden: true },
  ]
  const result = transcriptTail(rows, queued, previews, active, false)
  expect(result.map((row) => row.key)).toEqual([
    'message-prompt',
    'message-answer',
    'working-t',
    'message-first',
    'message-second',
    'message-optimistic',
  ])
  expect(result[3]).toBe(rows[1])
  expect(transcriptTail(rows, [], [queue('first')], active, false)).toEqual([...rows, active])
  expect(transcriptTail(rows, queued, previews, active, true)).toBe(rows)
  expect(transcriptTail(rows, queued, [], null, false).map((row) => row.key)).toEqual([
    'message-prompt',
    'message-answer',
    'message-first',
    'message-second',
  ])
})

test('optimistic steers retain chip text and attachments without acquiring a turn', () => {
  const preview = {
    ...queue('first'),
    display_content: 'preview',
    atoms: [],
    attachments: [],
    created_at: 34,
  }
  expect(transcriptTail([], [], [preview], null, false)[0]).toMatchObject({
    kind: 'message',
    partial: false,
    message: { ...preview, turn_id: null, role: 'user', streaming: false },
  })
})

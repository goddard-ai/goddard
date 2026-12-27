import { expect, test } from 'bun:test'
import type { SavedTranscript } from './transcript-data'
import {
  groupOpen,
  hasActivityDetail,
  itemOpen,
  setDisclosure,
  transcriptRows,
} from './transcript-rows'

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

function activityTail(
  activity: object,
  options: { answer?: boolean; settled?: boolean; prior?: boolean } = {},
) {
  const rows = transcriptRows({
    kind: 'legacy',
    session: {
      status: 'working',
      turns: [{ id: 'current', status: options.settled ? 'completed' : 'running' }],
      messages: options.answer ? [{ id: 'answer' }] : [],
      transcript_blocks: [
        {
          turn_id: options.prior ? 'prior' : 'current',
          after_message: 0,
          content: { kind: 'activities', data: [{ id: 'tool', ...activity }] },
        },
      ],
    },
  } as unknown as SavedTranscript)
  const group = rows[0]
  if (group?.kind !== 'activity-group') throw new Error('missing group')
  return group
}

test('completed tools keep their group live until answer text or turn settlement', () => {
  const tool = { complete: true }
  const group = activityTail(tool)
  const empty = new Set<string>()
  expect(groupOpen(empty, group)).toBe(true)
  expect(groupOpen(empty, activityTail(tool, { prior: true }))).toBe(false)
  expect(groupOpen(empty, activityTail(tool, { settled: true }))).toBe(false)
  const answered = activityTail(tool, { answer: true })
  expect(groupOpen(empty, answered)).toBe(false)
  const closed = setDisclosure(empty, group.key, false)
  expect(groupOpen(closed, group)).toBe(false)
  expect(groupOpen(setDisclosure(closed, group.key, true), answered)).toBe(true)
})

test('only active reasoning opens by default and a manual collapse survives deltas', () => {
  const group = activityTail({ reasoning: { content: 'thinking' }, complete: false })
  const empty = new Set<string>()
  expect(itemOpen(empty, group, group.items[0]!)).toBe(true)
  expect(itemOpen(setDisclosure(empty, 'item-tool', false), group, group.items[0]!)).toBe(false)
  const finished = activityTail({ reasoning: { content: 'done' }, complete: true })
  expect(itemOpen(empty, finished, finished.items[0]!)).toBe(false)
})

test('a saved window must reach the active tail, even if a page ends on a running turn', () => {
  const window = {
    entries: [
      {
        turnId: 'a',
        afterMessage: 8,
        data: { kind: 'activity', activity: { id: 'tool' }, payloads: [] },
      },
    ],
    turns: [{ id: 'a', status: 'running' }],
    messageCount: 8,
    hasMoreAfter: true,
  }
  const tail = () => transcriptRows({ kind: 'window', window } as unknown as SavedTranscript)[0]
  expect(tail()).not.toHaveProperty('live')
  window.hasMoreAfter = false
  expect(tail()).toHaveProperty('live', true)
  window.messageCount++
  expect(tail()).not.toHaveProperty('live')
})

test('image generation opens saved results including lazy image payloads', () => {
  const group = activityTail({ tool_name: 'image_gen' }, { settled: true })
  const empty = new Set<string>()
  const item = group.items[0]!
  expect(groupOpen(empty, group)).toBe(true)
  expect(itemOpen(empty, group, item)).toBe(false)
  item.payloads = [{ field: 'imageUrls', available: true, bytes: 64 }] as typeof item.payloads
  expect(itemOpen(empty, group, item)).toBe(true)
  item.payloads = []
  item.activity.image_urls = ['image']
  expect(itemOpen(empty, group, item)).toBe(true)
})

test('skip empty disclosure controls but keep loadable output accessible', () => {
  const item = activityTail({ complete: true }).items[0]!
  expect(hasActivityDetail(item, 0)).toBe(false)
  expect(hasActivityDetail(item, 1)).toBe(true)
  item.payloads = [{ field: 'output', available: true, bytes: 4 }] as typeof item.payloads
  expect(hasActivityDetail(item, 0)).toBe(true)
  item.activity.output = 'done'
  expect(hasActivityDetail(item, 0)).toBe(false)
})

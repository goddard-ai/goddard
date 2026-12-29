import { expect, test } from 'bun:test'
import type { QueuedMessage, TranscriptWindow } from '@waku/client'
import { transcriptQueue } from './transcript-queue'
import { queueCardRows } from './follow-up-card'
import { transcriptTail } from './transcript-tail'
import { newTask } from './new-task'

const steer: QueuedMessage = { id: 'queued', content: 'do next', created_at: 7, durable: true }
const employee = { ...steer, id: 'employee' }
const hidden = { ...steer, id: 'hidden', hidden: true }

test('a Rush steer appears once, moving between the visible tail and the queue card when paging', () => {
  for (const hasMoreAfter of [true, false]) {
    const data = {
      kind: 'window' as const,
      window: { entries: [], sessionId: 'rush', hasMoreAfter } as unknown as TranscriptWindow,
    }
    const { previews, visibleIds } = transcriptQueue(
      data,
      [steer, hidden],
      [employee],
      hasMoreAfter,
    )
    const tail = transcriptTail([], [], previews, null, hasMoreAfter)
    const cards = queueCardRows('rush', [steer], null, data, false, visibleIds)
    expect(tail.map((row) => row.key)).toEqual(
      hasMoreAfter ? [] : ['message-queued', 'message-employee'],
    )
    expect(cards.map((row) => row.message.id)).toEqual(hasMoreAfter ? ['queued'] : [])
    expect(visibleIds.has('hidden')).toBe(false)
  }
})

test('queue visibility follows loaded messages without losing a prompt while the transcript loads', () => {
  const loading = transcriptQueue(null, [steer], undefined, false)
  expect(loading.visibleIds.size).toBe(0)
  const task = newTask('project')
  const legacy = {
    kind: 'legacy' as const,
    session: {
      ...task,
      messages: [{ ...steer, turn_id: null, role: 'user' as const, streaming: false }],
    },
  }
  const { visibleIds } = transcriptQueue(legacy, [], [employee], true)
  expect([...visibleIds]).toEqual([steer.id])
  const saved = {
    kind: 'window' as const,
    window: {
      entries: [{ data: { kind: 'message', message: steer } }],
      hasMoreAfter: true,
    } as unknown as TranscriptWindow,
  }
  expect([...transcriptQueue(saved, [], undefined, true).visibleIds]).toEqual([steer.id])
})

import { expect, test } from 'bun:test'
import type { QueuedMessage, SequencedEvent, TranscriptWindow } from '@waku/client'
import { applyLiveTranscriptEvent, type LiveTranscript } from './live-transcript'
import { newTask, prepareNewTask } from './new-task'
import { liveTranscriptRows } from './transcript-rows'

const queued: QueuedMessage = {
  id: 'steer',
  content: 'Read the file',
  display_content: 'Read this',
  attachments: [{ name: 'a', mention: 'a', path: '/test/a', is_dir: false, is_image: false }],
  atoms: [{ label: 'Paste', payload: 'the file' }],
  created_at: 10,
}
const accepted = { submissionId: queued.id, message: 'Read the file @a' }

function fixture() {
  const { task, turnId } = prepareNewTask(newTask('project'), 'Go')
  task.status = 'working'
  task.last_reply_at = 10
  task.work_activity = { at: 11, landed: true }
  let live: LiveTranscript = {
    session: task,
    window: { entries: [] } as unknown as TranscriptWindow,
    entrySequences: new Map(),
    payloads: new Map(),
  }
  let sequence = 0
  function emit(kind: string, payload: unknown, queue?: QueuedMessage[]) {
    const result = applyLiveTranscriptEvent(
      live,
      {
        sessionId: task.id,
        runtimeId: 'runtime',
        epoch: 'epoch',
        sequence: ++sequence,
        event: { kind, payload },
      } as SequencedEvent,
      (taskId, id) => (taskId === task.id ? queue?.find((item) => item.id === id) : undefined),
    )
    live = result.transcript
    return live
  }
  return { task, turnId, emit }
}

test('a local steer added since the snapshot closes the streaming segment and retains presentation', () => {
  const { emit, turnId } = fixture()
  emit('textDelta', 'Before')
  const before = emit('activity', { id: 'call', kind: 'tool', title: 'Search', complete: false })
  const { session } = emit('steerAccepted', accepted, [queued])
  expect(session.messages.at(-1)).toMatchObject({
    ...queued,
    content: accepted.message,
    turn_id: turnId,
    role: 'user',
  })
  expect(session.messages[1]?.streaming).toBe(false)
  expect(session.transcript_blocks[0]?.content.data).toMatchObject([{ complete: true }])
  expect(before.session.transcript_blocks[0]?.content.data).toMatchObject([{ complete: false }])
  expect(session.last_reply_at).toBeGreaterThan(10)
  expect(session.work_activity?.landed).toBe(false)
  emit('steerAccepted', accepted)
  const after = emit('textDelta', 'after')
  expect(after.session.messages.map((m) => m.content)).toEqual([
    'Go',
    'Before',
    accepted.message,
    'after',
  ])
  expect(after.session.messages.at(-1)?.turn_id).toBe(turnId)
})

test('acceptance upgrades a parked preview once, leaving other queued work and conflicts intact', () => {
  const { task, turnId, emit } = fixture()
  task.queued_messages = [queued, { ...queued, id: 'other' }]
  task.messages.push({ ...queued, role: 'user', turn_id: null, streaming: false })
  task.work_activity = { at: 11, landed: false, land_conflict: 'resolving' }
  emit('turnParked', null)
  const { session } = emit('steerAccepted', accepted)
  expect(session.status).toBe('background')
  expect(session.messages).toHaveLength(2)
  expect(session.messages[1]).toMatchObject({
    id: queued.id,
    turn_id: turnId,
    content: accepted.message,
  })
  expect(session.queued_messages?.map((m) => m.id)).toEqual(['other'])
  expect(session.work_activity).toEqual(task.work_activity)
})

test('hidden agent reports keep their wake identity without showing provider text', () => {
  const { emit } = fixture()
  const report = {
    message: 'private',
    hidden: true,
    sentByTask: 'employee',
    reportTrigger: {
      eventId: 'report',
      employee: 'employee',
      employeeName: 'E',
      jobTitle: 'J',
      kind: 'finished',
      boundary: 'steer',
    },
  }
  emit('steerAccepted', report)
  const live = emit('steerAccepted', report)
  expect(live.session.messages).toHaveLength(2)
  expect(live.session.messages.at(-1)).toMatchObject({
    hidden: true,
    sent_by_task: 'employee',
    report_trigger: report.reportTrigger,
  })
  expect(live.session.last_reply_at).toBe(10)
  expect(liveTranscriptRows(live).filter((row) => row.kind === 'message')).toHaveLength(1)
})

test('rejection and a late acceptance after Stop leave the follow-up queued', () => {
  const { task, emit } = fixture()
  task.queued_messages = [queued]
  expect(emit('steerRejected', accepted).session.messages).toHaveLength(1)
  const stopped = emit('turnCancelled', null)
  const late = emit('steerAccepted', accepted)
  expect(late.session.messages).toEqual(stopped.session.messages)
  expect(late.session.queued_messages).toEqual([queued])
})

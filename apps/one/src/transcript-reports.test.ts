import { firstLiveTurnRow, transcriptPositionEntryId } from './transcript-position'
import { expect, test } from 'bun:test'
import {
  reduceRuntimeEvent,
  type ReportTrigger,
  type Message,
  type SequencedEvent,
} from '@waku/client'
import { newTask } from './new-task'
import type { SavedTranscript } from './transcript-data'
import { reportLabel, reportSummary } from './transcript-reports'
import { transcriptRows } from './transcript-rows'

function report(
  eventId: string,
  kind: ReportTrigger['kind'] = 'finished',
  boundary: ReportTrigger['boundary'] = 'steer',
): ReportTrigger {
  return {
    eventId,
    employee: eventId,
    employeeName: 'Sam',
    jobTitle: 'Inspect changes',
    kind,
    boundary,
  }
}

function hidden(id: string, trigger?: ReportTrigger): Message {
  return {
    id,
    turn_id: 'turn',
    role: 'user',
    content: 'private context',
    hidden: true,
    report_trigger: trigger,
    created_at: 1,
    streaming: false,
  }
}

test('opening reports absorb later completions and deduplicate retries without exposing hidden bodies', () => {
  const messages = [
    hidden('a', report('A', 'finished', 'opening')),
    hidden('b', report('B', 'failed', 'opening')),
    { ...hidden('reply'), role: 'assistant', hidden: false, content: 'OK' },
    hidden('c', report('C')),
    hidden('again', report('C')),
    hidden('d', report('D', 'blocker')),
  ]
  for (const source of [
    { kind: 'legacy', session: { messages, transcript_blocks: [] } },
    {
      kind: 'window',
      window: { entries: messages.map((message) => ({ data: { kind: 'message', message } })) },
    },
  ]) {
    const rows = transcriptRows(source as unknown as SavedTranscript)
    expect(rows.map((r) => r.key)).toEqual(['message-a', 'message-reply', 'message-d'])
    expect(rows[0]?.kind === 'report' && rows[0].reports.map((r) => r.eventId)).toEqual([
      'A',
      'B',
      'C',
    ])
    expect(JSON.stringify(rows)).not.toContain('private context')
  }
})

test('hidden context joins adjacent steer reports and activity splits them', () => {
  const messages = [
    hidden('a', report('A')),
    hidden('internal'),
    hidden('b', report('B')),
    hidden('c', report('C')),
  ]
  const rows = transcriptRows({
    kind: 'legacy',
    session: {
      messages,
      transcript_blocks: [
        {
          after_message: 3,
          turn_id: 'turn',
          content: { kind: 'activities', data: [{ id: 'tool' }] },
        },
      ],
    },
  } as unknown as SavedTranscript)
  expect(rows.map((r) => r.key)).toEqual(['message-a', 'block-0', 'message-c'])
  expect(rows[0]?.kind === 'report' && rows[0].reports.length).toBe(2)
})

test('live opening prompts retain event-time report metadata', () => {
  const task = newTask('project')
  const trigger = report('opening', 'planFinalized', 'opening')
  const { session } = reduceRuntimeEvent(task, {
    sessionId: task.id,
    runtimeId: 'runtime',
    epoch: 'epoch',
    sequence: 1,
    event: {
      kind: 'promptSubmitted',
      payload: {
        turnId: 'turn',
        messageId: 'message',
        message: 'private context',
        hidden: true,
        reportTrigger: trigger,
      },
    },
  } as SequencedEvent)
  expect(session.messages[0]?.report_trigger).toEqual(trigger)
  expect(transcriptRows({ kind: 'legacy', session })).toMatchObject([
    { kind: 'report', reports: [trigger] },
  ])
})

test('summaries distinguish people, repeated updates, failures and blockers', () => {
  expect(reportSummary('en', [report('a'), report('b')])).toBe('2 employees finished')
  expect(
    reportSummary('en', [report('a'), report('b', 'failed'), report('c', 'finishedWithBlocker')]),
  ).toBe('3 employee updates · 1 failed · 1 blocker')
  expect(reportSummary('en', [report('a'), { ...report('b'), employee: 'a' }])).toBe(
    '2 employee updates',
  )
  expect(reportLabel('en', report('a', 'interrupted'), true)).toBe(
    'Sam was interrupted during this turn',
  )
  expect(reportLabel('en', { ...report('a', 'planFinalized'), employeeName: '' }, false)).toBe(
    'Plan finalized its design',
  )
})

test('an unknown outcome stays hidden and a marker restores through its prompt ID', () => {
  const messages = [
    hidden('unknown', { ...report('future'), kind: 'future' as ReportTrigger['kind'] }),
    hidden('message-id', report('event-id')),
  ]
  const rows = transcriptRows({
    kind: 'legacy',
    session: { messages, transcript_blocks: [] },
  } as unknown as SavedTranscript)
  expect(rows).toHaveLength(1)
  expect(firstLiveTurnRow(rows, 'turn')).toBe(0)
  expect(rows[0]).toMatchObject({ kind: 'report', entryId: 'message-id' })
  expect(transcriptPositionEntryId({ kind: 'row', key: rows[0]!.key, viewOffset: 0 })).toBe(
    'message-id',
  )
})

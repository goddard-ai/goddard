import { expect, test } from 'bun:test'
import type {
  Command,
  CounselRecommendation,
  CounselState,
  WakuClient,
  TranscriptWindow,
  Message,
} from '@waku/client'
import { counselDraftEdit, createAdvice, spliceAdvice } from './counsel'
import type { PresentedRow } from './transcript-tail'

const card: CounselRecommendation = {
  id: 'a',
  revision: 5,
  title: 'Investigate',
  reason: 'A failure',
  instruction: 'Read\n  the exact text.',
  sources: [],
  status: 'proposed',
  createdAt: 0,
  updatedAt: 1,
  bossSessionId: null,
  completionEvidence: null,
  anchor: 'hidden',
  deliveryError: null,
  approvedRevision: null,
}
function view(revision: number, item = card): CounselState {
  return {
    revision,
    sessionId: 'home',
    identity: null,
    recommendations: [item],
    recommendationTurns: [],
    reviewedActivity: null,
  }
}
function fixture() {
  const calls: Command[] = []
  const reply = Promise.withResolvers<CounselState>()
  let refreshes = 0
  const client = {
    connected: true,
    async request(command: Command) {
      calls.push(command)
      return { type: 'boss', result: { type: 'counsel', state: await reply.promise } }
    },
  } as unknown as WakuClient
  const advice = createAdvice(client, () => refreshes++)
  advice.apply(view(10))
  return { advice, calls, reply, refreshes: () => refreshes }
}

test('approval requires the expanded instruction and only submits one revision-bound decision', async () => {
  const { advice, calls, reply, refreshes } = fixture()
  await advice.decide('home', card, 'approve')
  advice.toggle('home', card)
  await advice.decide('home', { ...card, instruction: 'different' }, 'approve')
  await advice.decide('other', card, 'approve')
  const pending = advice.decide('home', card, 'approve')
  await advice.decide('home', card, 'approve')
  expect(calls).toEqual([
    {
      type: 'boss',
      operation: {
        type: 'counsel',
        action: { type: 'decide', id: 'a', expectedRevision: 5, decision: 'approve' },
      },
    },
  ])
  advice.apply(view(12, { ...card, revision: 7, status: 'sent' }))
  reply.resolve(view(11, { ...card, revision: 6, status: 'approved' }))
  await pending
  expect(advice.state.current?.revision).toBe(12)
  expect(advice.state.pending).toBeNull()
  expect(refreshes()).toBe(1)
})
test('replacement invalidates review and a late decision cannot restore a closed chat', async () => {
  const { advice, calls, reply } = fixture()
  advice.toggle('home', card)
  const updated = { ...card, revision: 6, instruction: 'new' }
  advice.apply(view(11, updated))
  await advice.decide('home', card, 'approve')
  await advice.decide('home', updated, 'approve')
  expect(calls).toHaveLength(0)
  const pending = advice.decide('home', updated, 'later')
  advice.apply(null)
  reply.resolve(view(12))
  await pending
  expect(calls).toHaveLength(1)
  expect(advice.state.current).toBeNull()
})
test('failed dismissal surfaces the daemon error without replay', async () => {
  const { advice, calls, reply } = fixture()
  const pending = advice.decide('home', card, 'dismiss')
  reply.reject(new Error('stale revision'))
  await pending
  expect(advice.state.error).toEqual({ id: 'a', message: 'stale revision' })
  expect(advice.state.pending).toBeNull()
  expect(calls).toHaveLength(1)
})
test('cards stay beside visible anchors or folded owners and respect page boundaries', () => {
  const rows: PresentedRow[] = [
    { kind: 'message', key: 'm', message: { id: 'm', turn_id: 't' } as Message, partial: false },
    { kind: 'reasoning', key: 'r', turnId: 't', content: '...' },
  ]
  const session = { messages: [{ id: 'hidden', turn_id: 't', hidden: true } as Message] }
  const records = [
    card,
    { ...card, id: 'b', anchor: 'm' },
    { ...card, id: 'c' },
    { ...card, id: 'legacy', anchor: null },
    { ...card, id: 'other', anchor: 'absent' },
  ]
  const page = {
    hasMoreBefore: true,
    hasMoreAfter: true,
    entries: [],
  } as unknown as TranscriptWindow
  const keys = (window?: TranscriptWindow) =>
    spliceAdvice(rows, records, session, window).map((r) => r.key)
  expect(keys(page)).toEqual(['m', 'counsel-b', 'r', 'counsel-a', 'counsel-c'])
  expect(keys({ ...page, hasMoreAfter: false })).toEqual([...keys(page), 'counsel-legacy'])
  expect(keys()).toEqual([...keys(page), 'counsel-legacy', 'counsel-other'])
})

test('revision and retry prompts leave space for input without duplicating or trimming drafts', () => {
  expect(counselDraftEdit('', 'Edit')).toEqual({ value: 'Edit\n\n', cursor: 6 })
  expect(counselDraftEdit('  existing', 'Edit')).toEqual({ value: 'Edit\n\n  existing', cursor: 6 })
  expect(counselDraftEdit('Edit\n\n  existing', 'Edit')).toBeUndefined()
})

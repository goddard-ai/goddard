import { expect, test } from 'bun:test'
import type { ComposerDraft, ComposerDraftAnnotation, WakuClient } from '@waku/client'
import { prepareAnnotationSubmission } from './annotation-submission'
import { bossAnnotationHistory } from './boss-annotation-history'
import { createComposerDraftStore } from './composer-draft-store'

const id = '00000000-0000-0000-0000-000000000007'
const message = {
  id: '00000000-0000-0000-0000-000000000009',
  role: 'assistant' as const,
  turn_id: 'turn',
  created_at: 123,
}
const span = {
  row: 'message-' + message.id,
  index: 0,
  start: 0,
  end: 5,
  text: 'hello',
  block_break: false,
}
const pin: ComposerDraftAnnotation = {
  id: 1,
  message_id: message.id,
  spans: [span],
  comment: 'check',
}
const source = { id, messages: [message], turns: [{ id: 'turn', turn_count: 9 }] }
const retarget = bossAnnotationHistory(id, 'Avery', source)

test('rotation preserves quote text and cites the original assistant turn even after a second rotation', () => {
  const draft = retarget({ text: 'follow up', annotations: [pin] })
  const moved = draft.annotations![0]!
  expect(moved.history).toEqual({ session_id: id, turn: 9, author: 'Avery', created_at: 123 })
  expect(moved.spans).toEqual([{ ...span, row: 'boss-history-message-' + id + ':' + message.id }])
  expect(pin.history).toBeUndefined()
  expect(bossAnnotationHistory('next', 'Other', { ...source, id: 'next' })(draft)).toBe(draft)
  const submission = prepareAnnotationSubmission([moved], draft.text!)
  expect(submission.providerPrefix).toContain('goddard-agent read ' + id + ' --turn 9')
  expect(submission.bubble).toBe('> hello\n\ncheck\n\nfollow up')
})

test('only a matching assistant message can claim a passage, including in a partial window', () => {
  const file = { ...pin, file: { path: 'file', start: 1, end: 3, start_line: 1, end_line: 1 } }
  const draft = { annotations: [file, pin] }
  expect(bossAnnotationHistory(id, 'Boss', { ...source, id: 'other' })(draft)).toBe(draft)
  expect(
    bossAnnotationHistory(id, 'Boss', { ...source, messages: [{ ...message, role: 'user' }] })(
      draft,
    ),
  ).toBe(draft)
  const moved = bossAnnotationHistory(id, undefined, {
    kind: 'window',
    window: {
      sessionId: id,
      entries: [{ data: { kind: 'message', message } }],
      turns: [],
    },
  })(draft)
  expect(moved.annotations![0]).toBe(file)
  expect(moved.annotations![1]!.history).toEqual({
    session_id: id,
    turn: null,
    author: null,
    created_at: 123,
  })
})

for (const slot of [id, 'next']) {
  test(
    'rotation persists provenance from the ' +
      (slot === id ? 'retired' : 'already moved') +
      ' slot',
    async () => {
      const writes: unknown[] = []
      const client = {
        request: async (command: { type: string }) => {
          if (command.type === 'getSettings')
            return { type: 'settings', settings: { composer_drafts_experiment_enabled: true } }
          if (command.type === 'loadComposerDrafts')
            return {
              type: 'composerDrafts',
              drafts: { sessions: { [slot]: { annotations: [pin], text: 'keep' } } },
            }
          writes.push(command)
          return { type: 'ack' }
        },
      } as unknown as WakuClient
      const store = createComposerDraftStore(client)
      await store.load()
      store.rotateBossDraft(id, 'next', retarget)
      await store.save({ id: 'next' })
      const expected: ComposerDraft = retarget({ annotations: [pin], text: 'keep' })
      expect(store.drafts.next!.draft).toEqual(expected)
      expect(writes).toEqual([
        {
          type: 'applyComposerDraftChanges',
          changes: [{ target: { type: 'session', sessionId: 'next' }, draft: expected }],
        },
      ])
    },
  )
}

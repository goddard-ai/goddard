import { expect, test } from 'bun:test'
import type { QueuedMessage } from '@waku/client'
import { canEditQueuedFollowUp, queuedFollowUpEditText } from './queued-follow-up-edit'

test('queued inline chips return their payloads to the composer', () => {
  const message = {
    content: 'review full pasted text',
    display_content: 'review \uFFF9Pasted text\uFFFA',
    atoms: [{ label: 'Pasted text', payload: 'full pasted text', session_id: null }],
    attachments: [],
  } as unknown as QueuedMessage
  expect(canEditQueuedFollowUp(message)).toBe(true)
  expect(queuedFollowUpEditText(message)).toBe('review full pasted text')
})

test('legacy attachments without original display text remain protected', () => {
  const message = {
    content: 'review @file',
    display_content: null,
    attachments: [
      { path: '/work/file', mention: 'file', name: 'file', is_dir: false, is_image: false },
    ],
  } as unknown as QueuedMessage
  expect(canEditQueuedFollowUp(message)).toBe(false)
  expect(() => queuedFollowUpEditText(message)).toThrow('cannot be safely restored')
})

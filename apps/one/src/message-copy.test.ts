import { expect, test } from 'bun:test'
import type { Message } from '@waku/client'
import { canCopyMessage } from './message-copy'

test('only offers copy when the complete plain message is available', () => {
  const message = { role: 'user', turn_id: 'turn', streaming: false } as Message
  expect(canCopyMessage(message, false)).toBe(true)
  expect(canCopyMessage(message, true)).toBe(false)
  expect(canCopyMessage({ ...message, atoms: [{}] } as Message, false)).toBe(false)
  expect(canCopyMessage({ ...message, role: 'assistant' }, false)).toBe(false)
  expect(canCopyMessage({ ...message, role: 'assistant', turn_id: null }, false)).toBe(true)
  expect(canCopyMessage({ ...message, role: 'assistant', turn_id: null, streaming: true }, false)).toBe(false)
})

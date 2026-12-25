import { expect, test } from 'bun:test'
import { markedPaste } from './composer-paste-submit'

test('marked paste accepts a standalone suffix and prefers the longest phrase', () => {
  expect(markedPaste('Review this.\nSend now.\r\n', 'now, send now')).toBe('Review this.')
  expect(markedPaste('Review this. bo', 'bo')).toBe('Review this.')
  expect(markedPaste('Bo.', 'bo')).toBe('')
  expect(markedPaste('This is a combo', 'bo')).toBeNull()
  expect(markedPaste('bo\nKeep editing', 'bo')).toBeNull()
  expect(markedPaste('Review this. bo', ', , ')).toBeNull()
})

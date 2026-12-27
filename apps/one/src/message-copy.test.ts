import { expect, test } from 'bun:test'
import type { Message } from '@waku/client'
import { assistantCopies, canCopyMessage, messageCode } from './message-copy'
import type { SavedTranscript } from './transcript-data'

test('only offers copy when the complete message is available', () => {
  const message = { role: 'user', turn_id: 'turn', streaming: false } as Message
  expect(canCopyMessage(message, false)).toBe(true)
  expect(canCopyMessage(message, true)).toBe(false)
  expect(canCopyMessage({ ...message, atoms: [{}] } as Message, false)).toBe(true)
  expect(canCopyMessage({ ...message, role: 'assistant' }, false)).toBe(false)
  expect(canCopyMessage({ ...message, role: 'assistant', turn_id: null }, false)).toBe(true)
  expect(
    canCopyMessage({ ...message, role: 'assistant', turn_id: null, streaming: true }, false),
  ).toBe(false)
})

test('copies the complete settled answer, excluding earlier work, and rejects incomplete windows', () => {
  const msg = (id: string, content: string, role = 'assistant', bytes = content.length) => ({
    turnId: 't',
    data: {
      kind: 'message',
      message: { id, role, turn_id: 't', content, streaming: false },
      payloads: [{ field: 'content', bytes }],
    },
  })
  const activity = { turnId: 't', data: { kind: 'activity', activity: { id: 'tool' } } }
  const entries = [
    msg('prompt', 'question', 'user'),
    msg('work', 'thinking'),
    activity,
    msg('a', 'first'),
    msg('b', 'second'),
  ]
  const make = (list: unknown[], before: boolean, after = false) =>
    ({
      kind: 'window',
      window: {
        entries: list,
        turns: [{ id: 't', status: 'completed' }],
        hasMoreBefore: before,
        hasMoreAfter: after,
      },
    }) as unknown as SavedTranscript
  expect(assistantCopies(make(entries, true)).get('b')).toBe('first\n\nsecond')
  expect(assistantCopies(make([msg('a', 'first'), msg('b', 'second')], true)).size).toBe(0)
  expect(assistantCopies(make(entries, false, true)).size).toBe(0)
  expect(
    assistantCopies(make([...entries.slice(0, -1), msg('b', 'short', 'assistant', 100)], false))
      .size,
  ).toBe(0)
})

test('Copy Code collects all backtick fences without language tags or surrounding prose', () => {
  expect(messageCode('a `word` and ~~~text\nb\n~~~')).toBe('')
  expect(messageCode('before ```ts\n  x()  \n``` text ```\n \n```\n```sh\nls\n')).toBe('  x()\n\nls')
  expect(messageCode('```inline```')).toBe('inline')
})

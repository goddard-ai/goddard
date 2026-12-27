import { expect, test } from 'bun:test'
import type { Message, TranscriptWindow } from '@waku/client'
import type { PresentedRow } from './transcript-tail'
import {
  activeTick,
  railLayout,
  railTurns,
  tickWidth,
  snippet,
  promptPreview,
  revealTick,
  tickDestination,
  previewTop,
} from './transcript-rail-model'

function message(
  id: string,
  role: Message['role'] = 'user',
  content = id,
  extra: Partial<Message> = {},
): Message {
  return { id, role, content, ...extra } as Message
}
function rows(messages: Message[]): PresentedRow[] {
  return messages
    .filter((m) => !m.hidden)
    .map((message) => ({ kind: 'message', key: 'message-' + message.id, message, partial: false }))
}

test('the rail fits only beside the full-width content and caps its height at 80 percent', () => {
  expect(railLayout(871, 400, 4, true)).toBeNull()
  expect(railLayout(872, 400, 1, true)).toBeNull()
  expect(railLayout(872, 400, 2, false)).toBeNull()
  expect(railLayout(872, 400, 2, true)).toEqual({ height: 24, top: 188, max: 0 })
  expect(railLayout(1200, 500, 100, true)).toEqual({ height: 400, top: 50, max: 800 })
  expect([0, 1, 2, 3, 4].map((i) => tickWidth(i, 1))).toEqual([21.76, 32, 21.76, 14.08, 8])
  expect(tickWidth(0, undefined)).toBe(8)
  expect(previewTop(0, 10, 0, 500)).toBe(12)
  expect(previewTop(99, 50, 800, 500)).toBe(362)
  expect(previewTop(10, 50, 60, 500)).toBe(53)
})

test('arrow and endpoint keys reveal one tick at a time without wrapping or moving visible targets', () => {
  expect(tickDestination('ArrowUp', 0, 100)).toBe(0)
  expect(tickDestination('ArrowDown', 99, 100)).toBe(99)
  expect(tickDestination('Home', 71, 100)).toBe(0)
  expect(tickDestination('End', 4, 100)).toBe(99)
  expect(tickDestination('Enter', 4, 100)).toBeNull()
  expect(revealTick(1, 24, 60)).toBe(12)
  expect(revealTick(4, 24, 60)).toBe(24)
  expect(revealTick(99, 24, 60)).toBe(1140)
})

test('previews respect hidden prompt boundaries, display text, attachment names and running turns', () => {
  const messages = [
    message('a', 'user', 'raw', { display_content: 'short   label' }),
    message('note', 'assistant'),
    message('answer', 'assistant', 'last answer'),
    message('hidden', 'user', 'continue', { hidden: true }),
    message('ignored', 'assistant'),
    message('b', 'user', '', { attachments: [{ name: 'log.txt' }] as Message['attachments'] }),
    message('c', 'user', 'working', { turn_id: 'active' }),
    message('partial', 'assistant'),
  ]
  const model = railTurns(
    [...rows(messages), ...rows([message('queued')])],
    messages,
    undefined,
    new Set(['active']),
  )
  expect(model.turns.map((turn) => turn.id)).toEqual(['a', 'b', 'c'])
  expect(model.turns.map(promptPreview)).toEqual(['short label', 'log.txt', 'working'])
  expect(model.turns.map((turn) => turn.response)).toEqual(['last answer', undefined, undefined])
  expect(activeTick(model, 2, false)).toBe(0)
  expect(activeTick(model, 4, false)).toBe(1)
  expect(activeTick(model, 0, true)).toBe(2)
  expect(snippet('  one\n   two    ', 10)).toBe('one two')
  expect(snippet('a\u0301bc', 1)).toBe('a\u0301…')
})

test('a partial reply keeps its earlier prompt active and the complete index supplies off-page targets', () => {
  const messages = [message('reply', 'assistant'), message('current'), message('live')]
  const page = {
    messageBase: 5,
    hasMoreBefore: true,
    hasMoreAfter: true,
    navigation: [0, 4, 6, 9].map((messageIndex) => ({
      messageId: 'id' + messageIndex,
      messageIndex,
      prompt: 'label ' + messageIndex,
    })),
    entries: messages.map((message) => ({ data: { kind: 'message', message } })),
  } as TranscriptWindow
  const model = railTurns(rows(messages), undefined, page, new Set())
  expect(model.turns.map((turn) => [turn.id, turn.row])).toEqual([
    ['id0', undefined],
    ['id4', undefined],
    ['current', 1],
    ['live', 2],
    ['id9', undefined],
  ])
  expect(activeTick(model, 0, false)).toBe(1)
  expect(activeTick(model, 1, false)).toBe(2)
  expect(activeTick(model, 2, false)).toBe(3)
  expect(
    railTurns(rows(messages), messages, { ...page, hasMoreAfter: false }, new Set()).turns.at(-1)
      ?.id,
  ).toBe('live')
  expect(
    railTurns(rows(messages), messages, { ...page, navigation: null }, new Set()).turns,
  ).toEqual([])
})

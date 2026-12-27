import { expect, test } from 'bun:test'
import type { Message, TranscriptWindow } from '@waku/client'
import type { TranscriptRow } from './transcript-rows'
import { turnDestination } from './transcript-turn-navigation'
import { taskNavigationMatcher, taskNavigationProfile } from './task-navigation-shortcuts'

function message(id: string, role: Message['role'] = 'user', hidden = false): TranscriptRow {
  return {
    kind: 'message',
    key: 'message-' + id,
    partial: false,
    message: { id, role, hidden, turn_id: 'same' } as Message,
  }
}
const previous = 'previous-turn'
const next = 'next-turn'
const tail = { kind: 'tail' }
const source = [
  message('a'),
  message('reply', 'assistant'),
  message('b'),
  message('notice', 'system'),
  message('c'),
]
test('previous lands on a partially scrolled prompt first, then steps to its predecessor', () => {
  expect(turnDestination(previous, source, source, undefined, 2, 8)).toEqual({
    kind: 'row',
    index: 2,
  })
  expect(turnDestination(previous, source, source, undefined, 2, 0)).toEqual({
    kind: 'row',
    index: 0,
  })
  expect(turnDestination(previous, source, source, undefined, 3, 0)).toEqual({
    kind: 'row',
    index: 2,
  })
  expect(turnDestination(previous, source, source, undefined, 0, 0)).toEqual({
    kind: 'row',
    index: 0,
  })
  expect(turnDestination(next, source, source, undefined, 2, 9)).toEqual({ kind: 'row', index: 4 })
  expect(turnDestination(next, source, source, undefined, 4, 0)).toEqual(tail)
})

test('folded rows use display indices and hidden prompts and preview-only steers are skipped', () => {
  const hidden = message('private', 'user', true)
  const rows = [source[0]!, hidden, source[4]!, message('preview')]
  expect(turnDestination(next, rows, [...source, hidden], undefined, 0, 0)).toEqual({
    kind: 'row',
    index: 2,
  })
  expect(turnDestination(next, rows, source, undefined, 2, 0)).toEqual(tail)
  expect(turnDestination(previous, [], [], undefined, 0, 0)).toBeNull()
  expect(turnDestination(next, [], [], undefined, 0, 0)).toEqual(tail)
})

function page(): TranscriptWindow {
  return {
    messageBase: 10,
    hasMoreBefore: true,
    hasMoreAfter: true,
    entries: [
      { data: { kind: 'activity' } },
      { data: { kind: 'message' } },
      { data: { kind: 'message' } },
    ],
    navigation: [2, 7, 11, 12, 18].map((messageIndex) => ({
      messageIndex,
      messageId: 'id' + messageIndex,
      prompt: '',
    })),
  } as TranscriptWindow
}

test('navigation crosses partial replies by absolute message index and requests only the adjacent prompt', () => {
  const rows = [message('reply', 'assistant'), message('id11')]
  expect(turnDestination(previous, rows, rows, page(), 0, 0)).toEqual({
    kind: 'around',
    messageId: 'id7',
  })
  expect(turnDestination(previous, rows, rows, page(), 1, 0)).toEqual({
    kind: 'around',
    messageId: 'id7',
  })
  expect(turnDestination(next, rows, rows, page(), 0, 0)).toEqual({ kind: 'row', index: 1 })
  expect(turnDestination(next, rows, rows, page(), 1, 0)).toEqual({
    kind: 'around',
    messageId: 'id12',
  })
  const missing = { ...page(), navigation: undefined }
  expect(turnDestination(previous, rows, rows, missing, 1, 2)).toBeNull()
  expect(turnDestination(next, rows, rows, missing, 0, 0)).toEqual(tail)
})

test('live prompts beyond the last index are reachable and stale future entries cannot replace the tail', () => {
  const latest = { ...page(), hasMoreAfter: false }
  const rows = [message('id11'), message('new')]
  expect(turnDestination(next, rows, rows, latest, 0, 0)).toEqual({ kind: 'row', index: 1 })
  expect(turnDestination(next, rows, rows, latest, 1, 0)).toEqual(tail)
})

test('turn keys follow the non-terminal workspace catalog and support saved replacements', () => {
  const up = { metaKey: true, ctrlKey: false, shiftKey: false, altKey: true, key: 'ArrowUp' }
  const down = { ...up, key: 'ArrowDown' }
  const { match } = taskNavigationMatcher(taskNavigationProfile())
  expect(match(up, 'workspace')).toBe(previous)
  expect(match(down, 'workspace')).toBe(next)
  expect(match(down, 'switcher')).toBeNull()
  expect(match(up, 'sidebar')).toBeNull()
  const data = new TextEncoder().encode(
    JSON.stringify({
      overrides: [
        {
          command_id: 'workspace.previous_turn',
          operation: 'replace',
          context: 'Workspace && !Terminal',
          sequence: [['ctrl', 'z']],
        },
        { command_id: 'workspace.next_turn', operation: 'unbind' },
      ],
    }),
  ).buffer as ArrayBuffer
  const custom = taskNavigationMatcher(taskNavigationProfile(data))
  expect(custom.match(up, 'workspace')).toBeNull()
  expect(custom.match(down, 'workspace')).toBeNull()
  expect(
    custom.match({ ...up, key: 'z', ctrlKey: true, metaKey: false, altKey: false }, 'workspace'),
  ).toBe(previous)
})

test('terminal input bypasses turn and pin prefixes while retaining other workspace bindings', () => {
  const data = new TextEncoder().encode(
    JSON.stringify({
      overrides: [
        {
          command_id: 'workspace.previous_turn',
          operation: 'replace',
          sequence: [['ctrl', 'j'], ['u']],
        },
        {
          command_id: 'workspace.pin_task',
          operation: 'replace',
          sequence: [['ctrl', 'p'], ['p']],
        },
      ],
    }),
  ).buffer as ArrayBuffer
  const { match } = taskNavigationMatcher(taskNavigationProfile(data))
  const input = { metaKey: false, ctrlKey: true, shiftKey: false, altKey: false, key: 'j' }
  expect(match(input, 'terminal')).toBeNull()
  expect(match({ ...input, key: 'p' }, 'terminal')).toBeNull()
  expect(match(input, 'workspace')).toBe('prefix')
  expect(match({ ...input, ctrlKey: false, key: 'u' }, 'terminal')).toBeNull()
  expect(match({ ...input, key: 'Tab' }, 'terminal')).toBe('forward')
  expect(
    match(
      { ...input, key: 'ArrowDown', ctrlKey: false, altKey: true, metaKey: true, repeat: true },
      'workspace',
    ),
  ).toBe(next)
})

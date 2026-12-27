import { measuredViewportTop } from './list-viewport'
import { expect, test } from 'bun:test'
import type { Message, TranscriptWindow } from '@waku/client'
import { capturePosition } from './transcript-position'
import type { TranscriptRow } from './transcript-rows'
import {
  firstTranscriptMatch,
  transcriptFindStart,
  turnDestination,
} from './transcript-turn-navigation'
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
const tail = { kind: 'tail' } as const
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

test('Find starts at the first occurrence at or below the visible row and wraps', () => {
  const hits = ['a', 'reply', 'reply', 'notice'].map((entryId) => ({ entryId }))
  const start = (first: number) => firstTranscriptMatch(hits, source, source, new Map(), first)
  expect(start(0)).toBe(0)
  expect(start(1)).toBe(1)
  expect(start(2)).toBe(3)
  expect(start(3)).toBe(3)
  expect(start(4)).toBe(0)
  expect(start(99)).toBe(0)
})

test('Find maps hidden matches to their turn fold and respects expanded row positions', () => {
  const fold = { key: 'fold-turn', kind: 'turn-fold', turn: { id: 'turn' } } as const
  const collapsed = [
    source[0]!,
    fold,
    ...source.slice(2),
  ] as import('./transcript-tail').PresentedRow[]
  const expanded = [...collapsed.slice(0, 2), ...source.slice(1)]
  const hits = ['a', 'reply', 'c'].map((entryId) => ({ entryId }))
  const owners = new Map([['message-reply', 'turn']])
  expect(firstTranscriptMatch(hits, collapsed, source, owners, 1)).toBe(1)
  expect(firstTranscriptMatch(hits, collapsed, source, owners, 2)).toBe(2)
  expect(firstTranscriptMatch(hits, expanded, source, owners, 2)).toBe(1)
})

test('Find includes grouped tool rows and ignores a stale viewport from another task', () => {
  const group = {
    kind: 'activity-group',
    key: 'block-3',
    items: [{ activity: { id: 'tool-1' } }, { activity: { id: 'tool-2' } }],
  } as TranscriptRow
  const rows = [source[0]!, group, source[4]!]
  const hits = ['a', 'tool-2', 'c'].map((entryId) => ({ entryId }))
  const handle = {
    current: {
      owner: 'ssh:host:task',
      move() {},
      findStart: () => firstTranscriptMatch(hits, rows, rows, new Map(), 1),
    },
  }
  expect(transcriptFindStart({ owner: 'ssh:host:task', handle }, hits)).toBe(1)
  expect(transcriptFindStart({ owner: 'task', handle }, hits)).toBe(0)
  expect(transcriptFindStart(undefined, hits)).toBe(0)
})

test('Find, turn shortcuts and saved offsets start at the viewport inside a preloaded range', () => {
  const keys = source.map(row => row.key)
  const frames = new Map(keys.map((key, i) => [key, { y: i * 100, height: 100 }]))
  const range = { first: 0, end: keys.length }
  const first = measuredViewportTop(keys, frames, range, 212, 0)!
  expect(first).toBe(2)
  expect(capturePosition(keys, first, frames.get(keys[first]!)?.y, 212, false, 7)).toEqual({
    kind: 'row', key: 'message-b', viewOffset: -12, revision: 7,
  })
  expect(firstTranscriptMatch([{ entryId: 'a' }, { entryId: 'b' }], source, source, new Map(), first)).toBe(1)
  expect(turnDestination(previous, source, source, undefined, first, 12)).toEqual({ kind: 'row', index: 2 })
  expect(turnDestination(next, source, source, undefined, first, 12)).toEqual({ kind: 'row', index: 4 })
  expect(measuredViewportTop(keys, frames, range, 200, 1)).toBe(2)
  expect(measuredViewportTop(keys, frames, range, 199.5, 2)).toBe(1)
})

test('viewport anchors wait for matching measurements after a jump or prepend', () => {
  const keys = ['header-row', 'empty', 'reply', 'next']
  const frames = new Map([
    ['header-row', { y: 40, height: 60 }],
    ['empty', { y: 100, height: 0 }],
    ['next', { y: 520, height: 50 }],
  ])
  const range = { first: 0, end: 4 }
  expect(measuredViewportTop(keys, frames, range, 5)).toBe(0)
  expect(measuredViewportTop(keys, frames, range, 100)).toBeUndefined()
  expect(measuredViewportTop(keys, frames, { first: 0, end: 3 }, 525, 3)).toBeUndefined()
  frames.set('reply', { y: 100, height: 420 })
  expect(measuredViewportTop(keys, frames, range, 519)).toBe(2)
  expect(measuredViewportTop(['older', ...keys], frames, { first: 2, end: 5 }, 519, 2)).toBe(3)
})

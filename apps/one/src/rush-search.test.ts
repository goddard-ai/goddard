import { expect, test } from 'bun:test'
import type { SavedTranscript } from './transcript-data'
import type { WakuClient } from '@waku/client'
import {
  createRushSearch,
  rushOpeningPrompt,
  rushShortcuts,
  type RushLiveMatch,
} from './rush-search'
import { transcriptLanding } from './transcript-landing'

test('Rush scopes Find and Escape to the open search before dismissal', () => {
  const { match: rushSearchKey } = rushShortcuts()
  const key = {
    key: 'f',
    metaKey: true,
    ctrlKey: false,
    altKey: false,
    shiftKey: false,
    isComposing: false,
    defaultPrevented: false,
  }
  expect(rushSearchKey(key, false)).toBe('find')
  expect(rushSearchKey({ ...key, key: 'F' }, true)).toBe('find')
  for (const patch of [
    { ctrlKey: true },
    { altKey: true },
    { shiftKey: true },
    { isComposing: true },
    { defaultPrevented: true },
    { metaKey: false },
  ]) {
    expect(rushSearchKey({ ...key, ...patch }, false)).toBeUndefined()
  }
  const escape = { ...key, key: 'Escape', metaKey: false }
  expect(rushSearchKey(escape, true)).toBe('close-search')
  expect(rushSearchKey(escape, false)).toBe('dismiss')
  expect(rushSearchKey({ ...escape, isComposing: true }, true)).toBeUndefined()
  expect(rushSearchKey({ ...escape, defaultPrevented: true }, false)).toBeUndefined()
})

function fixture() {
  const requests: Array<{ sessionId: string; target: { kind: string; entryId: string } }> = []
  const pending: Array<(value: unknown) => void> = []
  const client = {
    transcriptWindowsAvailable: true,
    request(command: any) {
      requests.push(command.request)
      return new Promise((resolve) => pending.push(resolve))
    },
  } as unknown as WakuClient
  const search = createRushSearch(client, 'rushed')
  const live: Array<RushLiveMatch | null> = []
  function reveal(entryId: string, taskId?: string, current = true) {
    search.reveal(
      { entryId, live: taskId ? { rowKey: 'message-' + entryId } : undefined },
      taskId,
      () => current,
      (value) => live.push(value),
    )
  }
  async function finish(index: number) {
    const id = requests[index].target.entryId
    pending[index]({
      type: 'transcriptWindow',
      window: {
        sessionId: 'rushed',
        entries: [{ blockIndex: 3, data: { kind: 'activity', activity: { id }, payloads: [] } }],
      },
    })
    await new Promise<void>((resolve) => setTimeout(resolve, 0))
  }
  return { reveal, finish, requests, live, history: search.history }
}

test('Rush scopes historical reads to the overlay and ignores a superseded match', async () => {
  const { reveal, finish, requests, history } = fixture()
  reveal('first')
  reveal('second')
  expect(requests[1]).toMatchObject({
    sessionId: 'rushed',
    target: { kind: 'around', entryId: 'second' },
  })
  await finish(1)
  await finish(0)
  expect(history.targetMessage).toBe('second')
  expect(transcriptLanding(history.data, 'second')).toEqual({
    landingActivityId: 'second',
    landingRowKey: 'block-3',
  })
})

test('a live reveal invalidates pending history without accepting a different task or closed visit', async () => {
  const { reveal, finish, history, live, requests } = fixture()
  reveal('past')
  reveal('other', 'covered')
  expect(history.targetMessage).toBe('past')
  reveal('new', 'rushed')
  await finish(0)
  expect(history.data).toBeNull()
  expect(history.targetMessage).toBeNull()
  expect(live.at(-1)?.rowKey).toBe('message-new')
  reveal('old', undefined, false)
  reveal('newer', 'rushed', false)
  expect(requests).toHaveLength(1)
  expect(live).toHaveLength(2)
})

test('Rush starts at the newest visible prompt even when live messages outpace the index', () => {
  const messages = [
    { role: 'user', id: 'first' },
    { role: 'user', id: 'steer' },
    { role: 'user', id: 'private', hidden: true },
    { role: 'assistant', id: 'reply' },
  ]
  const legacy = { kind: 'legacy', session: { messages } } as SavedTranscript
  const page = {
    kind: 'window',
    window: {
      entries: messages.map((message) => ({ data: { kind: 'message', message } })),
      messageBase: 10,
      hasMoreBefore: true,
      navigation: [{ messageIndex: 9, messageId: 'earlier' }],
    },
  } as SavedTranscript
  for (const data of [legacy, page])
    expect(rushOpeningPrompt(data)).toEqual({ id: 'steer', around: false })
})

test('Rush requests only a preceding indexed prompt for a reply longer than the tail page', () => {
  const window = {
    entries: [{ data: { kind: 'message', message: { role: 'assistant', id: 'reply' } } }],
    hasMoreBefore: true,
    messageBase: 8,
    navigation: [
      { messageIndex: 1, messageId: 'old' },
      { messageIndex: 7, messageId: 'latest' },
      { messageIndex: 12, messageId: 'stale' },
    ],
  }
  const open = (page: unknown) =>
    rushOpeningPrompt({ kind: 'window', window: page } as SavedTranscript)
  expect(open(window)).toEqual({ id: 'latest', around: true })
  expect(open({ ...window, navigation: undefined })).toBeUndefined()
  expect(open({ ...window, hasMoreBefore: false })).toBeUndefined()
})

test('Rush routes turn and match shortcuts without enabling workspace switching or mutations', () => {
  const { match } = rushShortcuts()
  const up = {
    key: 'ArrowUp',
    metaKey: true,
    altKey: true,
    ctrlKey: false,
    shiftKey: false,
    isComposing: false,
    defaultPrevented: false,
  }
  expect(match(up, false)).toBe('previous-turn')
  expect(match({ ...up, key: 'ArrowDown', repeat: true }, true)).toBe('next-turn')
  const next = { ...up, key: 'g', altKey: false }
  expect(match(next, true)).toBe('find-next')
  expect(match({ ...next, shiftKey: true }, true)).toBe('find-previous')
  expect(match({ ...next, key: 'd' }, false)).toBeUndefined()
  expect(match({ ...next, key: 'Tab', metaKey: false, ctrlKey: true }, false)).toBeUndefined()
  expect(match({ ...up, isComposing: true }, true)).toBeUndefined()
  expect(match({ ...next, defaultPrevented: true }, true)).toBeUndefined()
})

test('Rush respects saved replacements, unbindings and cancelled prefixes', () => {
  const bytes = new TextEncoder().encode(
    JSON.stringify({
      overrides: [
        {
          command_id: 'workspace.next_turn',
          operation: 'replace',
          context: 'Workspace && !Terminal',
          sequence: [
            ['ctrl', 'k'],
            ['ctrl', 'n'],
          ],
        },
        { command_id: 'find.next', operation: 'unbind' },
        {
          command_id: 'find.open',
          operation: 'replace',
          context: 'Workspace',
          sequence: [['ctrl', 'f']],
        },
      ],
    }),
  ).buffer
  const { match, reset } = rushShortcuts(bytes)
  const key = {
    key: 'k',
    metaKey: false,
    ctrlKey: true,
    shiftKey: false,
    altKey: false,
    defaultPrevented: false,
    isComposing: false,
  }
  expect(match({ ...key, key: 'g', metaKey: true, ctrlKey: false }, true)).toBeUndefined()
  expect(match({ ...key, key: 'f' }, false)).toBe('find')
  expect(match(key, false)).toBe('prefix')
  reset()
  expect(match({ ...key, key: 'n' }, false)).toBeUndefined()
  expect(match(key, false)).toBe('prefix')
  expect(match({ ...key, key: 'n' }, false)).toBe('next-turn')
})
